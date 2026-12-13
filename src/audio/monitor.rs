use crate::config::{DEFAULT_MONITOR_BUS_SINK, VirtualSinkConfig};

use super::cmd::{
    cmd_run, get_default_sink, get_sink_id_map, list_short_modules, pactl_run, pw_link_list,
    pw_link_ports, set_device_mute, unload_module,
};
use super::parse::{
    args_has_token, extract_arg_value, parse_pw_links_for_source, sink_matches_target,
};

const PROP_MONITOR_PREFIX: &str = "midikontrol.monitor=";
const PROP_MONITOR_BUS_MARKER: &str = "midikontrol.monitor_bus=true";
const MONITOR_QUANTUM: &str = "128";

fn loopback_matches_monitor_source(args: &str, source_name: &str) -> bool {
    args_has_token(args, PROP_MONITOR_PREFIX, source_name)
}

/// Extract channel suffix from a PipeWire port name (e.g. `node:capture_FL` -> `"FL"`).
fn port_channel_suffix(port: &str) -> &str {
    port.rsplit('_').next().unwrap_or("")
}

/// Pair source output ports with sink playback ports (stereo FL/FR, mono fan-out to FL+FR, or positional fallback).
#[must_use]
pub fn pair_monitor_ports(source_ports: &[String], sink_ports: &[String]) -> Vec<(String, String)> {
    if source_ports.is_empty() || sink_ports.is_empty() {
        return Vec::new();
    }

    let mut pairs = Vec::new();

    // 1. Direct stereo / matching channel suffix pairing (FL -> FL, FR -> FR)
    for ch in ["FL", "FR"] {
        if let (Some(src), Some(dst)) = (
            source_ports.iter().find(|p| port_channel_suffix(p) == ch),
            sink_ports.iter().find(|p| port_channel_suffix(p) == ch),
        ) {
            pairs.push((src.clone(), dst.clone()));
        }
    }
    if !pairs.is_empty() {
        return pairs;
    }

    // 2. Mono source fan-out to both FL and FR (e.g. raw USB mono mic -> stereo headphones)
    if let Some(mono) = source_ports
        .iter()
        .find(|p| port_channel_suffix(p).eq_ignore_ascii_case("MONO"))
        .or_else(|| (source_ports.len() == 1).then(|| &source_ports[0]))
    {
        for ch in ["FL", "FR"] {
            if let Some(dst) = sink_ports.iter().find(|p| port_channel_suffix(p) == ch) {
                pairs.push((mono.clone(), dst.clone()));
            }
        }
        if !pairs.is_empty() {
            return pairs;
        }
    }

    // 3. Positional fallback
    for (src, dst) in source_ports.iter().zip(sink_ports.iter()).take(2) {
        pairs.push((src.clone(), dst.clone()));
    }
    pairs
}

fn resolve_monitor_sink(
    monitor_sink: Option<&str>,
    virtual_sinks: &[VirtualSinkConfig],
) -> Option<String> {
    if let Some(target) = monitor_sink.map(str::trim).filter(|s| !s.is_empty()) {
        let sinks = get_sink_id_map();
        if let Some(matched) = sinks.keys().find(|name| sink_matches_target(name, target)) {
            return Some(matched.clone());
        }
        return Some(target.to_string());
    }
    get_default_sink()
        .filter(|s| s != DEFAULT_MONITOR_BUS_SINK && !virtual_sinks.iter().any(|vs| vs.name == *s))
}

/// Ensure the zero-latency PipeWire monitor gain bus (`mk_monitor`) exists when monitoring is configured,
/// or unload it if no monitor mappings are present.
pub fn sync_monitor_bus(enabled: bool) {
    let modules = list_short_modules();

    let existing = modules.iter().find(|m| {
        m.name == "module-null-sink"
            && extract_arg_value(&m.args, "sink_name") == Some(DEFAULT_MONITOR_BUS_SINK)
    });

    if enabled {
        let needs_recreate = existing.is_some_and(|m| {
            !m.args
                .contains(&format!("node.latency={MONITOR_QUANTUM}/48000"))
        });
        if needs_recreate && let Some(module) = existing {
            unload_module(module.id);
        }

        if existing.is_none() || needs_recreate {
            let sink_name_arg = format!("sink_name={DEFAULT_MONITOR_BUS_SINK}");
            let props_arg = format!(
                "sink_properties=device.description=\"Monitor\" node.latency={MONITOR_QUANTUM}/48000 {PROP_MONITOR_BUS_MARKER}"
            );
            println!("Erstelle Monitor-Bus '{DEFAULT_MONITOR_BUS_SINK}'...");
            pactl_run(&[
                "load-module",
                "module-null-sink",
                &sink_name_arg,
                "channel_map=front-left,front-right",
                &props_arg,
            ]);
            // Default state is Monitor OFF (muted) so OSD and M-button reflect muted state
            set_device_mute(false, DEFAULT_MONITOR_BUS_SINK, true);
        } else if pw_link_list()
            .is_none_or(|out| parse_pw_links_for_source(&out, DEFAULT_MONITOR_BUS_SINK).is_empty())
        {
            set_device_mute(false, DEFAULT_MONITOR_BUS_SINK, true);
        }
    } else if let Some(module) = existing
        && module.args.contains(PROP_MONITOR_BUS_MARKER)
    {
        unload_module(module.id);
    }
}

fn link_ports_between(src_prefix: &str, dst_prefix: &str) -> bool {
    let source_ports = pw_link_ports("-o", src_prefix);
    let sink_ports = pw_link_ports("-i", dst_prefix);

    let pairs = pair_monitor_ports(&source_ports, &sink_ports);
    if pairs.is_empty() {
        return false;
    }

    let mut linked_any = false;
    for (src_port, dst_port) in &pairs {
        if cmd_run("pw-link", &[src_port, dst_port]) {
            linked_any = true;
        }
    }
    linked_any
}

fn disconnect_playback_links(links_out: &str, node_name: &str) {
    for (src_port, dst_port) in parse_pw_links_for_source(links_out, node_name) {
        let _ = cmd_run("pw-link", &["-d", &src_port, &dst_port]);
    }
}

fn disconnect_monitor_links(source_name: &str) {
    if let Some(links_out) = pw_link_list() {
        disconnect_playback_links(&links_out, source_name);
        disconnect_playback_links(&links_out, DEFAULT_MONITOR_BUS_SINK);
    }
}

fn unload_legacy_monitor_loopbacks(source_name: &str) {
    for module in list_short_modules() {
        if module.name == "module-loopback"
            && loopback_matches_monitor_source(&module.args, source_name)
        {
            unload_module(module.id);
        }
    }
}

fn links_target_sink(links: &[(String, String)], desired_sink: Option<&str>) -> bool {
    desired_sink.is_some_and(|want| {
        let want_prefix = format!("{want}:playback_");
        links.iter().all(|(_, dst)| dst.starts_with(&want_prefix))
    })
}

/// Check if live native PipeWire monitoring is currently active for `source_name`.
#[must_use]
pub fn is_source_monitored(source_name: &str) -> bool {
    pw_link_list().is_some_and(|out| !parse_pw_links_for_source(&out, source_name).is_empty())
}

/// Enable or disable zero-overhead native PipeWire monitoring (`pw-link`) of `source_name`
/// through `mk_monitor` (inline PipeWire gain stage for independent Monitor fader control)
/// onto `monitor_sink` (or the current default hardware sink if `monitor_sink` is `None`/empty).
/// Temporarily lowers PipeWire's clock quantum to 128 samples (~2.7 ms @ 48 kHz) while active.
/// Returns the resulting active state (`true` if monitoring is active).
pub fn set_source_monitor(
    source_name: &str,
    monitor_sink: Option<&str>,
    virtual_sinks: &[VirtualSinkConfig],
    enabled: bool,
) -> bool {
    // Clean up any existing direct playback links (both source and monitor bus) and legacy loopbacks
    disconnect_monitor_links(source_name);
    unload_legacy_monitor_loopbacks(source_name);

    if !enabled {
        set_device_mute(false, DEFAULT_MONITOR_BUS_SINK, true);
        return false;
    }

    let Some(resolved_sink) = resolve_monitor_sink(monitor_sink, virtual_sinks) else {
        set_device_mute(false, DEFAULT_MONITOR_BUS_SINK, true);
        return false;
    };

    sync_monitor_bus(true);

    let src_prefix = format!("{source_name}:");
    let bus_in_prefix = format!("{DEFAULT_MONITOR_BUS_SINK}:playback_");
    let bus_out_prefix = format!("{DEFAULT_MONITOR_BUS_SINK}:monitor_");
    let dst_prefix = format!("{resolved_sink}:playback_");

    let stage1 = link_ports_between(&src_prefix, &bus_in_prefix);
    let stage2 = stage1 && link_ports_between(&bus_out_prefix, &dst_prefix);

    let active = if stage2 {
        true
    } else {
        // Clean up partial link and fall back to direct source -> sink linking if bus ports aren't ready
        disconnect_monitor_links(source_name);
        link_ports_between(&src_prefix, &dst_prefix)
    };

    set_device_mute(false, DEFAULT_MONITOR_BUS_SINK, !active);
    active
}

/// Toggle live monitoring for `source_name`. Returns `true` if monitoring is now active.
pub fn toggle_source_monitor(
    source_name: &str,
    monitor_sink: Option<&str>,
    virtual_sinks: &[VirtualSinkConfig],
) -> bool {
    let currently_on = is_source_monitored(source_name);
    set_source_monitor(source_name, monitor_sink, virtual_sinks, !currently_on)
}

/// Rebind any currently active source-monitor links whose target sink changed
/// (e.g. after a live config reload or a default-sink switch when using dynamic monitoring).
pub fn sync_active_source_monitors(
    monitors: &[(String, Option<String>)],
    virtual_sinks: &[VirtualSinkConfig],
) {
    if monitors.is_empty() {
        return;
    }

    let Some(links_out) = pw_link_list() else {
        return;
    };

    for (source_name, monitor_sink) in monitors {
        let current_links = parse_pw_links_for_source(&links_out, source_name);
        if current_links.is_empty() {
            continue;
        }

        let bus_links = parse_pw_links_for_source(&links_out, DEFAULT_MONITOR_BUS_SINK);
        let output_links = if bus_links.is_empty() {
            &current_links
        } else {
            &bus_links
        };

        let desired_sink = resolve_monitor_sink(monitor_sink.as_deref(), virtual_sinks);
        if !links_target_sink(output_links, desired_sink.as_deref()) {
            set_source_monitor(source_name, monitor_sink.as_deref(), virtual_sinks, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::virtual_sinks::loopback_matches_virtual_sink;

    #[test]
    fn test_monitor_loopback_matching() {
        let args = "source=easyeffects_source sink=alsa_output.usb latency_msec=10 sink_input_properties=application.name=\"MidiKontrol\" midikontrol.monitor=easyeffects_source midikontrol.routing=fixed";
        assert!(loopback_matches_monitor_source(args, "easyeffects_source"));
        assert!(!loopback_matches_monitor_source(args, "other_source"));
        assert!(!loopback_matches_virtual_sink(args, "easyeffects_source"));
    }

    #[test]
    fn test_pair_monitor_ports_stereo_mono_and_fallback() {
        let stereo = pair_monitor_ports(
            &[
                "easyeffects_source:capture_FL".to_string(),
                "easyeffects_source:capture_FR".to_string(),
            ],
            &[
                "alsa_output.usb:playback_FL".to_string(),
                "alsa_output.usb:playback_FR".to_string(),
            ],
        );
        assert_eq!(stereo.len(), 2);

        let mono = pair_monitor_ports(
            &["alsa_input.usb:capture_MONO".to_string()],
            &[
                "alsa_output.usb:playback_FL".to_string(),
                "alsa_output.usb:playback_FR".to_string(),
            ],
        );
        assert_eq!(
            mono,
            vec![
                (
                    "alsa_input.usb:capture_MONO".to_string(),
                    "alsa_output.usb:playback_FL".to_string()
                ),
                (
                    "alsa_input.usb:capture_MONO".to_string(),
                    "alsa_output.usb:playback_FR".to_string()
                ),
            ]
        );

        let positional = pair_monitor_ports(
            &[
                "src:out_1".to_string(),
                "src:out_2".to_string(),
                "src:out_3".to_string(),
            ],
            &["dst:in_1".to_string(), "dst:in_2".to_string()],
        );
        assert_eq!(
            positional,
            vec![
                ("src:out_1".to_string(), "dst:in_1".to_string()),
                ("src:out_2".to_string(), "dst:in_2".to_string()),
            ]
        );

        assert!(pair_monitor_ports(&[], &["dst:playback_FL".to_string()]).is_empty());
        assert!(pair_monitor_ports(&["src:capture_FL".to_string()], &[]).is_empty());
    }

    #[test]
    fn test_links_target_sink() {
        let links = vec![
            (
                "mk_monitor:monitor_FL".to_string(),
                "alsa_output.usb:playback_FL".to_string(),
            ),
            (
                "mk_monitor:monitor_FR".to_string(),
                "alsa_output.usb:playback_FR".to_string(),
            ),
        ];
        assert!(links_target_sink(&links, Some("alsa_output.usb")));
        assert!(!links_target_sink(&links, Some("alsa_output.pci")));
        assert!(!links_target_sink(&links, None));
    }
}
