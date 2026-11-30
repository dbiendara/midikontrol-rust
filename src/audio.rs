use std::collections::{HashMap, HashSet};
use std::process::Command;

use crate::config::VirtualSinkConfig;

const PROP_VIRTUAL_MARKER: &str = "midikontrol.virtual=true";
const PROP_LOOPBACK_PREFIX: &str = "midikontrol.loopback=";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkInputInfo {
    pub id: u32,
    pub sink: Option<u32>,
    pub owner_module: Option<u32>,
    pub corked: bool,
    pub text: String,
}

impl SinkInputInfo {
    #[must_use]
    pub fn is_midikontrol_loopback(&self) -> bool {
        self.text.contains("midikontrol.loopback")
            || self.text.contains("application.name = \"midikontrol\"")
    }

    #[cfg(test)]
    #[must_use]
    pub fn is_dynamic_loopback(&self) -> bool {
        self.is_midikontrol_loopback()
            && (self.text.contains("midikontrol.routing = \"dynamic\"")
                || self.text.contains("midikontrol.routing=dynamic"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleInfo {
    pub id: u32,
    pub name: String,
    pub args: String,
}

fn pactl_output(args: &[&str]) -> Option<String> {
    let out = Command::new("pactl").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn pactl_run(args: &[&str]) {
    let _ = Command::new("pactl").args(args).status();
}

fn escape_proplist_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Extract the value of a `key=value` token from a PulseAudio/PipeWire module argument string.
#[must_use]
fn extract_arg_value<'a>(args: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}=");
    for token in args.split_whitespace() {
        if let Some(val) = token.strip_prefix(&prefix) {
            return Some(val.trim_matches('"'));
        }
    }
    None
}

/// Parse `pactl list short modules` output into structured entries.
#[must_use]
pub fn parse_short_modules(output: &str) -> Vec<ModuleInfo> {
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let id = parts.next()?.trim().parse::<u32>().ok()?;
            let name = parts.next()?.trim().to_string();
            let args = parts.next().unwrap_or("").trim().to_string();
            Some(ModuleInfo { id, name, args })
        })
        .collect()
}

/// Parse `pactl list short sinks` into a map of `sink_name -> sink_id`.
#[must_use]
pub fn parse_short_sinks(output: &str) -> HashMap<String, u32> {
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let id = parts.next()?.parse::<u32>().ok()?;
            let name = parts.next()?.to_string();
            Some((name, id))
        })
        .collect()
}

#[must_use]
pub fn get_sink_id_map() -> HashMap<String, u32> {
    pactl_output(&["list", "short", "sinks"])
        .map(|out| parse_short_sinks(&out))
        .unwrap_or_default()
}

#[must_use]
pub fn get_default_sink() -> Option<String> {
    pactl_output(&["get-default-sink"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Parse `pactl list sink-inputs` output into structured entries.
#[must_use]
pub fn parse_sink_inputs(output: &str) -> Vec<SinkInputInfo> {
    let mut result = Vec::new();
    let mut current_id: Option<u32> = None;
    let mut current_sink: Option<u32> = None;
    let mut current_owner_module: Option<u32> = None;
    let mut current_corked = false;
    let mut current_text = String::new();

    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(id_str) = trimmed.strip_prefix("Sink Input #") {
            if let Some(id) = current_id {
                result.push(SinkInputInfo {
                    id,
                    sink: current_sink,
                    owner_module: current_owner_module,
                    corked: current_corked,
                    text: current_text.to_lowercase(),
                });
            }
            current_id = id_str.parse().ok();
            current_sink = None;
            current_owner_module = None;
            current_corked = false;
            current_text.clear();
        } else if current_id.is_some() {
            if let Some(sink_str) = trimmed.strip_prefix("Sink:") {
                current_sink = sink_str.trim().parse().ok();
            } else if let Some(mod_str) = trimmed.strip_prefix("Owner Module:") {
                current_owner_module = mod_str.trim().parse().ok();
            } else if trimmed.starts_with("Corked:") {
                current_corked = trimmed.contains("yes");
            }
            current_text.push_str(line);
            current_text.push('\n');
        }
    }

    if let Some(id) = current_id {
        result.push(SinkInputInfo {
            id,
            sink: current_sink,
            owner_module: current_owner_module,
            corked: current_corked,
            text: current_text.to_lowercase(),
        });
    }

    result
}

/// Fetch and parse all current sink inputs from `pactl`.
#[must_use]
pub fn get_sink_inputs() -> Vec<SinkInputInfo> {
    pactl_output(&["list", "sink-inputs"])
        .map(|out| parse_sink_inputs(&out))
        .unwrap_or_default()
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
    inputs
        .iter()
        .any(|input| !input.corked && !input.is_midikontrol_loopback() && input.sink == Some(sink_id))
}

fn loopback_matches_virtual_sink(args: &str, sink_name: &str) -> bool {
    let needle = format!("{PROP_LOOPBACK_PREFIX}{sink_name}");
    args.split_whitespace().any(|tok| tok == needle)
}

fn load_virtual_sink_loopbacks(vs: &VirtualSinkConfig, current_default: Option<&str>) {
    let source_arg = format!("source={}.monitor", vs.name);
    let escaped_label = escape_proplist_value(&vs.label);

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
            args.push(format!("sink={def_sink}"));
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        pactl_run(&arg_refs);
    } else {
        for output_sink in &vs.outputs {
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
pub fn update_virtual_sink_routing(vs: &VirtualSinkConfig, all_virtual_sinks: &[VirtualSinkConfig]) {
    let modules = pactl_output(&["list", "short", "modules"])
        .map(|out| parse_short_modules(&out))
        .unwrap_or_default();

    for module in &modules {
        if module.name == "module-loopback" && loopback_matches_virtual_sink(&module.args, &vs.name) {
            let id_str = module.id.to_string();
            pactl_run(&["unload-module", &id_str]);
        }
    }

    let configured_names: HashSet<&str> =
        all_virtual_sinks.iter().map(|v| v.name.as_str()).collect();
    let current_default = get_default_sink().filter(|s| !configured_names.contains(s.as_str()));
    load_virtual_sink_loopbacks(vs, current_default.as_deref());
}

/// Synchronize PipeWire/PulseAudio virtual sinks and their loopback routes with `virtual_sinks`.
///
/// - Existing virtual sinks that are still configured are kept alive so bound apps stay connected.
/// - Orphaned `midikontrol` virtual sinks that were removed from `config.json` are unloaded.
/// - Loopback routes are refreshed so dynamic (default sink) and fixed (A1/A2) outputs match config.
pub fn sync_virtual_sinks(virtual_sinks: &[VirtualSinkConfig]) {
    let modules = pactl_output(&["list", "short", "modules"])
        .map(|out| parse_short_modules(&out))
        .unwrap_or_default();

    let configured_by_name: HashMap<&str, &VirtualSinkConfig> = virtual_sinks
        .iter()
        .map(|vs| (vs.name.as_str(), vs))
        .collect();
    let mut existing_null_sinks: HashSet<String> = HashSet::new();

    // 1. Unload existing MidiKontrol loopbacks (we recreate them cleanly below), orphaned null sinks,
    //    and any null sinks whose channel_map (stereo <-> 5.1) changed.
    for module in &modules {
        if module.name == "module-loopback" && module.args.contains(PROP_LOOPBACK_PREFIX) {
            let id_str = module.id.to_string();
            pactl_run(&["unload-module", &id_str]);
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
                    let id_str = module.id.to_string();
                    pactl_run(&["unload-module", &id_str]);
                }
            } else if module.args.contains(PROP_VIRTUAL_MARKER) {
                let id_str = module.id.to_string();
                pactl_run(&["unload-module", &id_str]);
            }
        }
    }

    // Determine a safe non-virtual default sink for dynamic loopbacks.
    let current_default = get_default_sink().filter(|s| !configured_by_name.contains_key(s.as_str()));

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

        load_virtual_sink_loopbacks(vs, current_default.as_deref());
    }
}

/// Rebind all dynamic MidiKontrol loopbacks to the current system default sink.
///
/// Reloads only dynamic `module-loopback` instances whose `sink=` differs from `default_sink`
/// (the underlying `module-null-sink` stays alive so playing apps remain seamlessly connected).
/// This guarantees immediate live audio switching in PipeWire even while streams are active.
pub fn reroute_dynamic_loopbacks_to_default(virtual_sinks: &[VirtualSinkConfig]) {
    let Some(default_sink) = get_default_sink() else {
        return;
    };
    if virtual_sinks.iter().any(|vs| vs.name == default_sink) {
        return;
    }

    let modules = pactl_output(&["list", "short", "modules"])
        .map(|out| parse_short_modules(&out))
        .unwrap_or_default();

    for vs in virtual_sinks.iter().filter(|v| v.is_dynamic()) {
        let matching: Vec<&ModuleInfo> = modules
            .iter()
            .filter(|m| {
                m.name == "module-loopback"
                    && loopback_matches_virtual_sink(&m.args, &vs.name)
                    && m.args.contains("midikontrol.routing=dynamic")
            })
            .collect();

        let already_on_default = !matching.is_empty()
            && matching
                .iter()
                .all(|m| extract_arg_value(&m.args, "sink") == Some(default_sink.as_str()));

        if already_on_default {
            continue;
        }

        for m in matching {
            let id_str = m.id.to_string();
            pactl_run(&["unload-module", &id_str]);
        }
        load_virtual_sink_loopbacks(vs, Some(&default_sink));
    }
}

/// Automatically move newly spawned application streams to matching virtual sinks (once per stream ID).
pub fn auto_route_apps(virtual_sinks: &[VirtualSinkConfig], routed_ids: &mut HashSet<u32>) {
    if !virtual_sinks.iter().any(|vs| !vs.apps.is_empty()) {
        return;
    }

    let inputs = get_sink_inputs();
    let active_ids: HashSet<u32> = inputs.iter().map(|i| i.id).collect();
    routed_ids.retain(|id| active_ids.contains(id));

    let sink_ids = get_sink_id_map();

    for input in &inputs {
        if routed_ids.contains(&input.id) || input.is_midikontrol_loopback() {
            continue;
        }
        if let Some(vs) = virtual_sinks.iter().find(|vs| vs.matches_app(&input.text)) {
            routed_ids.insert(input.id);
            let target_sink_id = sink_ids.get(&vs.name).copied();
            if input.sink != target_sink_id {
                let id_str = input.id.to_string();
                pactl_run(&["move-sink-input", &id_str, &vs.name]);
            }
        }
    }
}

/// Set volume of a sink (output / virtual sink) or source (input/mic).
pub fn set_device_volume(is_source: bool, target: &str, percent: i32) {
    let cmd = if is_source {
        "set-source-volume"
    } else {
        "set-sink-volume"
    };
    let pct = format!("{percent}%");
    pactl_run(&[cmd, target, &pct]);
}

/// Check if a sink or source is muted.
#[must_use]
pub fn is_device_muted(is_source: bool, target: &str) -> bool {
    let cmd = if is_source {
        "get-source-mute"
    } else {
        "get-sink-mute"
    };
    pactl_output(&[cmd, target]).is_some_and(|out| out.contains("yes"))
}

/// Toggle mute for a sink or source.
pub fn toggle_device_mute(is_source: bool, target: &str) {
    let cmd = if is_source {
        "set-source-mute"
    } else {
        "set-sink-mute"
    };
    pactl_run(&[cmd, target, "toggle"]);
}

fn sink_matches_target(sink_name: &str, target: &str) -> bool {
    !sink_name.is_empty()
        && !target.is_empty()
        && (sink_name == target || sink_name.starts_with(target) || target.starts_with(sink_name))
}

/// Choose the next or previous candidate hardware sink from `pactl list short sinks` output,
/// ordered by `configured_order` (MIDI knob / OSD order) with unconfigured hardware sinks appended.
#[must_use]
pub fn select_default_sink(
    current_sink: &str,
    sinks_output: &str,
    configured_order: &[String],
    excluded_sinks: &[String],
    forward: bool,
) -> Option<String> {
    let available: Vec<&str> = sinks_output
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            !lower.contains("easyeffects")
                && lower != "stereo_to_5.1"
                && !excluded_sinks.iter().any(|ex| ex == name)
        })
        .collect();

    if available.is_empty() {
        return None;
    }

    let mut candidate_sinks: Vec<&str> = Vec::with_capacity(available.len());
    // 1. Add currently available sinks in configured knob/OSD order
    for target in configured_order {
        if let Some(&matched) = available
            .iter()
            .find(|&&name| sink_matches_target(name, target) && !candidate_sinks.contains(&name))
        {
            candidate_sinks.push(matched);
        }
    }
    // 2. Append any remaining available hardware sinks (excluding HDMI if not explicitly configured)
    for &name in &available {
        if !candidate_sinks.contains(&name) && !name.to_ascii_lowercase().contains("hdmi") {
            candidate_sinks.push(name);
        }
    }

    if candidate_sinks.is_empty() {
        return None;
    }

    let len = candidate_sinks.len();
    let next_idx = match candidate_sinks.iter().position(|&s| s == current_sink) {
        Some(idx) => {
            if forward {
                (idx + 1) % len
            } else {
                (idx + len - 1) % len
            }
        }
        None => {
            if forward {
                0
            } else {
                len - 1
            }
        }
    };
    Some(candidate_sinks[next_idx].to_string())
}

/// Cycle to the next or previous default hardware audio sink in configured order
/// and move dynamic virtual sink loopbacks to it.
pub fn switch_default_sink(
    virtual_sinks: &[VirtualSinkConfig],
    configured_order: &[String],
    forward: bool,
) {
    let current_sink = get_default_sink().unwrap_or_default();
    let sinks_output = pactl_output(&["list", "short", "sinks"]).unwrap_or_default();
    let excluded: Vec<String> = virtual_sinks.iter().map(|vs| vs.name.clone()).collect();

    if let Some(next_sink) = select_default_sink(
        &current_sink,
        &sinks_output,
        configured_order,
        &excluded,
        forward,
    ) {
        pactl_run(&["set-default-sink", &next_sink]);
        reroute_dynamic_loopbacks_to_default(virtual_sinks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_SINK_INPUTS: &str = "\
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
";

    #[test]
    fn test_parse_sink_inputs() {
        let inputs = parse_sink_inputs(SAMPLE_SINK_INPUTS);
        assert_eq!(inputs.len(), 3);

        assert_eq!(inputs[0].id, 42);
        assert_eq!(inputs[0].sink, Some(55));
        assert!(!inputs[0].corked);
        assert!(!inputs[0].is_midikontrol_loopback());

        assert_eq!(inputs[1].id, 99);
        assert_eq!(inputs[1].sink, Some(56));
        assert!(inputs[1].corked);

        assert_eq!(inputs[2].id, 101);
        assert!(inputs[2].is_midikontrol_loopback());
        assert!(inputs[2].is_dynamic_loopback());
    }

    #[test]
    fn test_virtual_sink_emitting_audio() {
        let inputs = parse_sink_inputs(SAMPLE_SINK_INPUTS);
        let mut sink_ids = HashMap::new();
        sink_ids.insert("mk_musik".to_string(), 55);
        sink_ids.insert("mk_browser".to_string(), 56);
        sink_ids.insert("alsa_output.pci".to_string(), 1);

        assert!(is_virtual_sink_emitting_audio(&inputs, &sink_ids, "mk_musik"));
        assert!(!is_virtual_sink_emitting_audio(&inputs, &sink_ids, "mk_browser"));
        // Loopback itself should not trigger activity
        assert!(!is_virtual_sink_emitting_audio(
            &inputs,
            &sink_ids,
            "alsa_output.pci"
        ));
    }

    #[test]
    fn test_parse_short_modules_and_extract() {
        let out = "\
536870912\tmodule-null-sink\tsink_name=mk_musik sink_properties=device.description=\"Musik\" midikontrol.virtual=true
536870913\tmodule-loopback\tsource=mk_musik.monitor latency_msec=20
";
        let mods = parse_short_modules(out);
        assert_eq!(mods.len(), 2);
        assert_eq!(mods[0].id, 536870912);
        assert_eq!(extract_arg_value(&mods[0].args, "sink_name"), Some("mk_musik"));
        assert_eq!(
            extract_arg_value(&mods[1].args, "source"),
            Some("mk_musik.monitor")
        );
    }

    #[test]
    fn test_select_default_sink_configured_order_and_direction() {
        let sinks = "\
1\talsa_output.pci.analog-stereo\tPipeWire\ts32le 2ch 48000Hz\tRUNNING
2\talsa_output.pci.hdmi-stereo-extra3\tPipeWire\ts32le 2ch 48000Hz\tSUSPENDED
3\teasyeffects_sink\tPipeWire\tfloat32le 2ch 48000Hz\tIDLE
4\tmk_musik\tPipeWire\tfloat32le 2ch 48000Hz\tIDLE
5\talsa_output.usb.analog-stereo\tPipeWire\ts16le 2ch 48000Hz\tIDLE
";
        let excluded = vec!["mk_musik".to_string()];
        let order = vec![
            "alsa_output.usb.analog-stereo".to_string(),
            "alsa_output.pci.analog-stereo".to_string(),
            "alsa_output.pci.hdmi-stereo".to_string(),
        ];

        // Forward in configured order (including prefix-matched HDMI)
        assert_eq!(
            select_default_sink("alsa_output.usb.analog-stereo", sinks, &order, &excluded, true),
            Some("alsa_output.pci.analog-stereo".to_string())
        );
        assert_eq!(
            select_default_sink("alsa_output.pci.analog-stereo", sinks, &order, &excluded, true),
            Some("alsa_output.pci.hdmi-stereo-extra3".to_string())
        );
        assert_eq!(
            select_default_sink("alsa_output.pci.hdmi-stereo-extra3", sinks, &order, &excluded, true),
            Some("alsa_output.usb.analog-stereo".to_string())
        );

        // Backward (Track <) wraps cleanly
        assert_eq!(
            select_default_sink("alsa_output.usb.analog-stereo", sinks, &order, &excluded, false),
            Some("alsa_output.pci.hdmi-stereo-extra3".to_string())
        );
        assert_eq!(
            select_default_sink("alsa_output.pci.analog-stereo", sinks, &order, &excluded, false),
            Some("alsa_output.usb.analog-stereo".to_string())
        );
    }
}
