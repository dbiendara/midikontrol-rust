use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

use crate::config::VirtualSinkConfig;

use super::cmd::{
    cmd_run, get_default_sink, get_sink_id_map, get_sink_inputs, list_short_modules, pactl_run,
    unload_module,
};
use super::parse::{
    ModuleInfo, SinkInputInfo, args_has_token, escape_proplist_value, extract_arg_value,
};
use super::upmix::{
    detect_upmix_from_loopbacks, is_surround_51_sink, is_upmix_active, resolve_effective_sink,
    resolve_fixed_output_sinks_live, set_upmix_active,
};

static LOOPBACK_LOCK: Mutex<()> = Mutex::new(());

const PROP_VIRTUAL_MARKER: &str = "midikontrol.virtual=true";
pub(super) const PROP_LOOPBACK_PREFIX: &str = "midikontrol.loopback=";

fn lock_loopbacks() -> MutexGuard<'static, ()> {
    LOOPBACK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn get_non_virtual_default_sink(virtual_sinks: &[VirtualSinkConfig]) -> Option<String> {
    get_default_sink().filter(|s| !virtual_sinks.iter().any(|vs| vs.name == *s))
}

/// Check if any non-corked application stream is actively playing through a virtual sink.
#[must_use]
pub fn is_virtual_sink_emitting_audio(
    inputs: &[SinkInputInfo],
    sink_ids: &HashMap<String, u32>,
    sink_name: &str,
) -> bool {
    let Some(&sink_id) = sink_ids.get(sink_name) else {
        return false;
    };
    inputs.iter().any(|input| {
        !input.corked && !input.is_midikontrol_loopback() && input.sink == Some(sink_id)
    })
}

#[must_use]
pub(super) fn loopback_matches_virtual_sink(args: &str, sink_name: &str) -> bool {
    args_has_token(args, PROP_LOOPBACK_PREFIX, sink_name)
}

#[must_use]
fn loaded_loopbacks_match_sinks(matching: &[&ModuleInfo], desired_sinks: &[&str]) -> bool {
    if matching.len() != desired_sinks.len() {
        return false;
    }
    let mut remaining: Vec<&str> = desired_sinks.to_vec();
    for m in matching {
        let Some(loaded_sink) = extract_arg_value(&m.args, "sink") else {
            return false;
        };
        let Some(pos) = remaining
            .iter()
            .position(|want| want.eq_ignore_ascii_case(loaded_sink))
        else {
            return false;
        };
        remaining.swap_remove(pos);
    }
    remaining.is_empty()
}

fn load_virtual_sink_loopbacks(
    vs: &VirtualSinkConfig,
    current_default: Option<&str>,
    sink_ids: &HashMap<String, u32>,
) {
    let source_arg = format!("source={}.monitor", vs.name);
    let escaped_label = escape_proplist_value(&vs.label);
    let upmix_active = is_upmix_active();

    if vs.is_dynamic() {
        let props_arg = format!(
            "sink_input_properties=application.name=\"MidiKontrol\" media.name=\"MidiKontrol: {escaped_label}\" {PROP_LOOPBACK_PREFIX}{} midikontrol.routing=dynamic",
            vs.name
        );
        let mut args = vec![
            "load-module".to_string(),
            "module-loopback".to_string(),
            source_arg,
            "latency_msec=20".to_string(),
            "source_dont_move=true".to_string(),
            "sink_dont_move=false".to_string(),
            props_arg,
        ];
        if let Some(def_sink) = current_default {
            let effective = resolve_effective_sink(def_sink, upmix_active);
            args.push(format!("sink={effective}"));
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        pactl_run(&arg_refs);
    } else {
        for output_sink in resolve_fixed_output_sinks_live(&vs.outputs, upmix_active, sink_ids) {
            let sink_arg = format!("sink={output_sink}");
            let escaped_out = escape_proplist_value(output_sink);
            let props_arg = format!(
                "sink_input_properties=application.name=\"MidiKontrol\" media.name=\"MidiKontrol: {escaped_label} -> {escaped_out}\" {PROP_LOOPBACK_PREFIX}{} midikontrol.routing=fixed",
                vs.name
            );
            pactl_run(&[
                "load-module",
                "module-loopback",
                &source_arg,
                &sink_arg,
                "latency_msec=20",
                "source_dont_move=true",
                "sink_dont_move=true",
                &props_arg,
            ]);
        }
    }
}

/// Update loopback routes for a single virtual sink without disturbing any other virtual sinks.
pub fn update_virtual_sink_routing(
    vs: &VirtualSinkConfig,
    all_virtual_sinks: &[VirtualSinkConfig],
) {
    let _guard = lock_loopbacks();
    let modules = list_short_modules();

    for module in &modules {
        if module.name == "module-loopback" && loopback_matches_virtual_sink(&module.args, &vs.name)
        {
            unload_module(module.id);
        }
    }

    let current_default = get_non_virtual_default_sink(all_virtual_sinks);
    let sink_ids = get_sink_id_map();
    load_virtual_sink_loopbacks(vs, current_default.as_deref(), &sink_ids);
}

/// Synchronize PipeWire/PulseAudio virtual sinks and their loopback routes with `virtual_sinks`.
///
/// - Existing virtual sinks that are still configured are kept alive so bound apps stay connected.
/// - Orphaned `midikontrol` virtual sinks that were removed from `config.json` are unloaded.
/// - Loopback routes are refreshed so dynamic (default sink) and fixed (A1/A2) outputs match config.
pub fn sync_virtual_sinks(virtual_sinks: &[VirtualSinkConfig]) {
    let _guard = lock_loopbacks();
    let modules = list_short_modules();
    let sink_ids = get_sink_id_map();
    let sink_inputs = get_sink_inputs();

    let configured_by_name: HashMap<&str, &VirtualSinkConfig> = virtual_sinks
        .iter()
        .map(|vs| (vs.name.as_str(), vs))
        .collect();
    let mut existing_null_sinks: HashSet<String> = HashSet::new();

    if detect_upmix_from_loopbacks(&modules, &sink_inputs, &sink_ids) {
        set_upmix_active(true);
    }

    // 1. Unload existing MidiKontrol loopbacks (we recreate them cleanly below), orphaned null sinks,
    //    and any null sinks whose channel_map (stereo <-> 5.1) changed.
    for module in &modules {
        if module.name == "module-loopback" && module.args.contains(PROP_LOOPBACK_PREFIX) {
            unload_module(module.id);
        } else if module.name == "module-null-sink"
            && let Some(sink_name) = extract_arg_value(&module.args, "sink_name")
        {
            if let Some(vs) = configured_by_name.get(sink_name) {
                let current_map = extract_arg_value(&module.args, "channel_map");
                if current_map == Some(vs.channels.channel_map()) {
                    existing_null_sinks.insert(sink_name.to_string());
                } else {
                    println!(
                        "Kanal-Layout geändert für '{}' ({}) → erstelle neu...",
                        vs.label, vs.name
                    );
                    unload_module(module.id);
                }
            } else if module.args.contains(PROP_VIRTUAL_MARKER) {
                unload_module(module.id);
            }
        }
    }

    // Determine a safe non-virtual default sink for dynamic loopbacks.
    let current_default = get_non_virtual_default_sink(virtual_sinks);

    // 2. Create missing virtual sinks and attach their loopback routes.
    for vs in virtual_sinks {
        if !existing_null_sinks.contains(&vs.name) {
            let escaped_label = escape_proplist_value(&vs.label);
            let sink_name_arg = format!("sink_name={}", vs.name);
            let channel_map_arg = format!("channel_map={}", vs.channels.channel_map());
            let props_arg = format!(
                "sink_properties=device.description=\"{escaped_label}\" {PROP_VIRTUAL_MARKER}"
            );
            println!("Erstelle virtuellen Sink '{}' ({})...", vs.label, vs.name);
            pactl_run(&[
                "load-module",
                "module-null-sink",
                &sink_name_arg,
                &channel_map_arg,
                &props_arg,
            ]);
        }

        load_virtual_sink_loopbacks(vs, current_default.as_deref(), &sink_ids);
    }
}

/// Rebind all dynamic MidiKontrol loopbacks to the current system default sink,
/// and redirect virtual-sink loopbacks targeting 5.1 to/from `Stereo_to_5.1` when 5.1 Upmix toggles.
///
/// Prefers moving existing single `module-loopback` sink-inputs via `pactl move-sink-input`
/// so PipeWire keeps the audio node and ringbuffer alive without a hard cut/click.
/// Falls back to unloading/reloading `module-loopback` only if moving is not applicable or fails.
pub fn reroute_dynamic_loopbacks_to_default(virtual_sinks: &[VirtualSinkConfig]) {
    let _guard = lock_loopbacks();
    let default_sink = get_non_virtual_default_sink(virtual_sinks);

    let modules = list_short_modules();
    let sink_ids = get_sink_id_map();
    let sink_inputs = get_sink_inputs();

    let upmix_active = is_upmix_active();

    for vs in virtual_sinks {
        if vs.is_dynamic() {
            let Some(ref def_sink) = default_sink else {
                continue;
            };
            let effective_default = resolve_effective_sink(def_sink, upmix_active);
            let matching =
                find_loopbacks_for_routing(&modules, &vs.name, "midikontrol.routing=dynamic");

            reroute_matching_loopbacks(
                vs,
                &matching,
                &[effective_default],
                Some(def_sink.as_str()),
                &sink_ids,
                &sink_inputs,
            );
        } else if vs.outputs.iter().any(|o| is_surround_51_sink(o)) {
            let desired_sinks =
                resolve_fixed_output_sinks_live(&vs.outputs, upmix_active, &sink_ids);
            let matching =
                find_loopbacks_for_routing(&modules, &vs.name, "midikontrol.routing=fixed");

            reroute_matching_loopbacks(
                vs,
                &matching,
                &desired_sinks,
                default_sink.as_deref(),
                &sink_ids,
                &sink_inputs,
            );
        }
    }
}

fn find_loopbacks_for_routing<'a>(
    modules: &'a [ModuleInfo],
    sink_name: &str,
    routing_prop: &str,
) -> Vec<&'a ModuleInfo> {
    modules
        .iter()
        .filter(|m| {
            m.name == "module-loopback"
                && loopback_matches_virtual_sink(&m.args, sink_name)
                && m.args.contains(routing_prop)
        })
        .collect()
}

/// Move or reload `matching` loopback modules for `vs` so they target `desired_sinks`.
fn reroute_matching_loopbacks(
    vs: &VirtualSinkConfig,
    matching: &[&ModuleInfo],
    desired_sinks: &[&str],
    default_sink: Option<&str>,
    sink_ids: &HashMap<String, u32>,
    sink_inputs: &[SinkInputInfo],
) {
    let mut live_mismatch_move_failed = false;

    if desired_sinks.len() == 1
        && matching.len() == 1
        && let Some(si) = sink_inputs
            .iter()
            .find(|si| si.owner_module == Some(matching[0].id))
    {
        let target_sink = desired_sinks[0];
        let target_sink_id = sink_ids.get(target_sink).copied();
        if target_sink_id.is_some() && si.sink == target_sink_id {
            return;
        }
        let si_id = si.id.to_string();
        if cmd_run("pactl", &["move-sink-input", &si_id, target_sink]) {
            return;
        }
        live_mismatch_move_failed = true;
    }

    if !live_mismatch_move_failed && loaded_loopbacks_match_sinks(matching, desired_sinks) {
        return;
    }

    for m in matching {
        unload_module(m.id);
    }
    load_virtual_sink_loopbacks(vs, default_sink, sink_ids);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::parse::parse_sink_inputs;
    use crate::audio::upmix::{SURROUND_51_SINK_NAME, UPMIX_SINK_NAME};

    #[test]
    fn test_virtual_sink_emitting_audio() {
        let inputs = parse_sink_inputs(
            "\
Sink Input #42
\tDriver: PipeWire
\tSink: 55
\tCorked: no
\tMute: yes
\tProperties:
\t\tapplication.name = \"Spotify\"

Sink Input #99
\tDriver: PipeWire
\tSink: 56
\tCorked: yes
\tMute: no
\tProperties:
\t\tapplication.name = \"Vivaldi\"

Sink Input #101
\tDriver: PipeWire
\tSink: 1
\tCorked: no
\tMute: no
\tProperties:
\t\tapplication.name = \"MidiKontrol\"
\t\tmidikontrol.loopback = \"mk_musik\"
\t\tmidikontrol.routing = \"dynamic\"
",
        );
        let mut sink_ids = HashMap::new();
        sink_ids.insert("mk_musik".to_string(), 55);
        sink_ids.insert("mk_browser".to_string(), 56);
        sink_ids.insert("alsa_output.pci".to_string(), 1);

        assert!(is_virtual_sink_emitting_audio(
            &inputs, &sink_ids, "mk_musik"
        ));
        assert!(!is_virtual_sink_emitting_audio(
            &inputs,
            &sink_ids,
            "mk_browser"
        ));
        assert!(!is_virtual_sink_emitting_audio(
            &inputs,
            &sink_ids,
            "unknown_sink"
        ));
        // Loopback itself should not trigger activity
        assert!(!is_virtual_sink_emitting_audio(
            &inputs,
            &sink_ids,
            "alsa_output.pci"
        ));
    }

    #[test]
    fn test_loaded_loopbacks_match_sinks() {
        let m1 = ModuleInfo {
            id: 1,
            name: "module-loopback".to_string(),
            args: format!(
                "source=mk_musik.monitor sink={SURROUND_51_SINK_NAME} midikontrol.loopback=mk_musik midikontrol.routing=fixed"
            ),
        };
        let m2 = ModuleInfo {
            id: 2,
            name: "module-loopback".to_string(),
            args: "source=mk_musik.monitor sink=alsa_output.usb.analog-stereo midikontrol.loopback=mk_musik midikontrol.routing=fixed"
                .to_string(),
        };
        let m_upmix = ModuleInfo {
            id: 3,
            name: "module-loopback".to_string(),
            args: format!(
                "source=mk_musik.monitor sink={UPMIX_SINK_NAME} midikontrol.loopback=mk_musik midikontrol.routing=fixed"
            ),
        };
        let m_no_sink = ModuleInfo {
            id: 4,
            name: "module-loopback".to_string(),
            args:
                "source=mk_musik.monitor midikontrol.loopback=mk_musik midikontrol.routing=dynamic"
                    .to_string(),
        };

        assert!(loaded_loopbacks_match_sinks(
            &[&m1],
            &[SURROUND_51_SINK_NAME]
        ));
        assert!(!loaded_loopbacks_match_sinks(&[&m1], &[UPMIX_SINK_NAME]));
        assert!(loaded_loopbacks_match_sinks(
            &[&m_upmix],
            &[UPMIX_SINK_NAME]
        ));
        assert!(loaded_loopbacks_match_sinks(
            &[&m1, &m2],
            &["alsa_output.usb.analog-stereo", SURROUND_51_SINK_NAME]
        ));
        assert!(!loaded_loopbacks_match_sinks(
            &[&m1, &m2],
            &["alsa_output.usb.analog-stereo", UPMIX_SINK_NAME]
        ));
        assert!(!loaded_loopbacks_match_sinks(
            &[&m_no_sink],
            &[UPMIX_SINK_NAME]
        ));
        assert!(!loaded_loopbacks_match_sinks(
            &[&m1],
            &[SURROUND_51_SINK_NAME, UPMIX_SINK_NAME]
        ));
    }

    #[test]
    fn test_find_loopbacks_for_routing() {
        let modules = vec![
            ModuleInfo {
                id: 1,
                name: "module-loopback".to_string(),
                args: "source=mk_musik.monitor midikontrol.loopback=mk_musik midikontrol.routing=dynamic".to_string(),
            },
            ModuleInfo {
                id: 2,
                name: "module-loopback".to_string(),
                args: "source=mk_musik.monitor midikontrol.loopback=mk_musik midikontrol.routing=fixed".to_string(),
            },
            ModuleInfo {
                id: 3,
                name: "module-null-sink".to_string(),
                args: "sink_name=mk_musik midikontrol.loopback=mk_musik midikontrol.routing=dynamic".to_string(),
            },
        ];

        let dyn_mods =
            find_loopbacks_for_routing(&modules, "mk_musik", "midikontrol.routing=dynamic");
        assert_eq!(dyn_mods.len(), 1);
        assert_eq!(dyn_mods[0].id, 1);

        let fixed_mods =
            find_loopbacks_for_routing(&modules, "mk_musik", "midikontrol.routing=fixed");
        assert_eq!(fixed_mods.len(), 1);
        assert_eq!(fixed_mods[0].id, 2);
    }
}
