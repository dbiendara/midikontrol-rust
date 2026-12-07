use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::sync::Mutex;

use crate::config::{DEFAULT_MONITOR_BUS_SINK, VirtualSinkConfig};

static LOOPBACK_LOCK: Mutex<()> = Mutex::new(());

const PROP_VIRTUAL_MARKER: &str = "midikontrol.virtual=true";
const PROP_LOOPBACK_PREFIX: &str = "midikontrol.loopback=";
const PROP_MONITOR_PREFIX: &str = "midikontrol.monitor=";
const PROP_MONITOR_BUS_MARKER: &str = "midikontrol.monitor_bus=true";
const MONITOR_QUANTUM: &str = "128";
pub const UPMIX_SINK_NAME: &str = "Stereo_to_5.1";
pub const SURROUND_51_SINK_NAME: &str = "alsa_output.pci-0000_0d_00.4.iec958-ac3-surround-51";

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
            || self.text.contains("midikontrol.monitor")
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

fn cmd_output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn cmd_run(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}

fn pactl_output(args: &[&str]) -> Option<String> {
    cmd_output("pactl", args)
}

fn pactl_run(args: &[&str]) {
    let _ = cmd_run("pactl", args);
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

fn loopback_matches_monitor_source(args: &str, source_name: &str) -> bool {
    let needle = format!("{PROP_MONITOR_PREFIX}{source_name}");
    args.split_whitespace().any(|tok| tok == needle)
}

/// Parse `pw-link -l` output and return all outgoing links `(src_port, dst_port)` from `source_name`
/// to any sink playback port (`:playback_`), ignoring recording applications (`:input_`).
#[must_use]
pub fn parse_pw_links_for_source(output: &str, source_name: &str) -> Vec<(String, String)> {
    let src_prefix = format!("{source_name}:");
    let mut links = Vec::new();
    let mut current_port: Option<&str> = None;

    for line in output.lines() {
        if !line.starts_with(char::is_whitespace) {
            let trimmed = line.trim();
            current_port = if trimmed.starts_with(&src_prefix) {
                Some(trimmed)
            } else {
                None
            };
        } else if let Some(src_port) = current_port
            && let Some(dst_port) = line.trim().strip_prefix("|->")
        {
            let dst = dst_port.trim();
            if dst.contains(":playback_") {
                links.push((src_port.to_string(), dst.to_string()));
            }
        }
    }

    links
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
    get_default_sink().filter(|s| {
        s != DEFAULT_MONITOR_BUS_SINK && !virtual_sinks.iter().any(|vs| vs.name == *s)
    })
}

/// Ensure the zero-latency PipeWire monitor gain bus (`mk_monitor`) exists when monitoring is configured,
/// or unload it if no monitor mappings are present.
pub fn sync_monitor_bus(enabled: bool) {
    let modules = pactl_output(&["list", "short", "modules"])
        .map(|out| parse_short_modules(&out))
        .unwrap_or_default();

    let existing = modules.iter().find(|m| {
        m.name == "module-null-sink"
            && extract_arg_value(&m.args, "sink_name") == Some(DEFAULT_MONITOR_BUS_SINK)
    });

    if enabled {
        let needs_recreate = existing
            .is_some_and(|m| !m.args.contains(&format!("node.latency={MONITOR_QUANTUM}/48000")));
        if needs_recreate && let Some(module) = existing {
            let id_str = module.id.to_string();
            pactl_run(&["unload-module", &id_str]);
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
        } else if cmd_output("pw-link", &["-l"])
            .is_none_or(|out| parse_pw_links_for_source(&out, DEFAULT_MONITOR_BUS_SINK).is_empty())
        {
            set_device_mute(false, DEFAULT_MONITOR_BUS_SINK, true);
        }
    } else if let Some(module) = existing
        && module.args.contains(PROP_MONITOR_BUS_MARKER)
    {
        let id_str = module.id.to_string();
        pactl_run(&["unload-module", &id_str]);
    }
}

fn link_ports_between(src_prefix: &str, dst_prefix: &str) -> bool {
    let source_ports: Vec<String> = cmd_output("pw-link", &["-o"])
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|p| p.starts_with(src_prefix))
        .map(ToString::to_string)
        .collect();

    let sink_ports: Vec<String> = cmd_output("pw-link", &["-i"])
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|p| p.starts_with(dst_prefix))
        .map(ToString::to_string)
        .collect();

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

fn unload_legacy_monitor_loopbacks(source_name: &str) {
    let modules = pactl_output(&["list", "short", "modules"])
        .map(|out| parse_short_modules(&out))
        .unwrap_or_default();

    for module in &modules {
        if module.name == "module-loopback"
            && loopback_matches_monitor_source(&module.args, source_name)
        {
            let id_str = module.id.to_string();
            pactl_run(&["unload-module", &id_str]);
        }
    }
}

/// Check if live native PipeWire monitoring is currently active for `source_name`.
#[must_use]
pub fn is_source_monitored(source_name: &str) -> bool {
    cmd_output("pw-link", &["-l"])
        .is_some_and(|out| !parse_pw_links_for_source(&out, source_name).is_empty())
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
    if let Some(links_out) = cmd_output("pw-link", &["-l"]) {
        disconnect_playback_links(&links_out, source_name);
        disconnect_playback_links(&links_out, DEFAULT_MONITOR_BUS_SINK);
    }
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
        if let Some(links_out) = cmd_output("pw-link", &["-l"]) {
            disconnect_playback_links(&links_out, source_name);
            disconnect_playback_links(&links_out, DEFAULT_MONITOR_BUS_SINK);
        }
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

    let Some(links_out) = cmd_output("pw-link", &["-l"]) else {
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
        let already_matches = desired_sink.as_deref().is_some_and(|want| {
            let want_prefix = format!("{want}:playback_");
            output_links
                .iter()
                .all(|(_, dst)| dst.starts_with(&want_prefix))
        });

        if !already_matches {
            set_source_monitor(source_name, monitor_sink.as_deref(), virtual_sinks, true);
        }
    }
}

fn is_surround_51_sink(sink_name: &str) -> bool {
    sink_name.eq_ignore_ascii_case(SURROUND_51_SINK_NAME)
        || sink_name
            .to_ascii_lowercase()
            .contains("iec958-ac3-surround-51")
}

/// Resolve the effective PipeWire output sinks for a fixed-output virtual sink.
/// When 5.1 Upmix (`Stereo_to_5.1`) is active, manual routes to the 5.1 sink transparently
/// target `Stereo_to_5.1` while keeping the underlying 5.1 sink configured in `config.json`.
#[must_use]
fn resolve_fixed_output_sinks<'a>(outputs: &'a [String], upmix_active: bool) -> Vec<&'a str> {
    let mut resolved: Vec<&'a str> = Vec::with_capacity(outputs.len());
    for output_sink in outputs {
        let effective = if upmix_active && is_surround_51_sink(output_sink) {
            UPMIX_SINK_NAME
        } else {
            output_sink.as_str()
        };
        if !resolved.iter().any(|s| s.eq_ignore_ascii_case(effective)) {
            resolved.push(effective);
        }
    }
    resolved
}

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
        let upmix_active =
            current_default.is_some_and(|s| s.eq_ignore_ascii_case(UPMIX_SINK_NAME));
        for output_sink in resolve_fixed_output_sinks(&vs.outputs, upmix_active) {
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
    let _guard = LOOPBACK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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
    let _guard = LOOPBACK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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

/// Rebind all dynamic MidiKontrol loopbacks to the current system default sink,
/// and redirect fixed 5.1 virtual-sink loopbacks to/from `Stereo_to_5.1` when 5.1 Upmix toggles.
///
/// Reloads only `module-loopback` instances whose `sink=` differs from the desired target
/// (the underlying `module-null-sink` stays alive so playing apps remain seamlessly connected).
/// This guarantees immediate live audio switching in PipeWire even while streams are active.
pub fn reroute_dynamic_loopbacks_to_default(virtual_sinks: &[VirtualSinkConfig]) {
    let _guard = LOOPBACK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(default_sink) = get_default_sink() else {
        return;
    };
    if virtual_sinks.iter().any(|vs| vs.name == default_sink) {
        return;
    }

    let modules = pactl_output(&["list", "short", "modules"])
        .map(|out| parse_short_modules(&out))
        .unwrap_or_default();

    let upmix_active = default_sink.eq_ignore_ascii_case(UPMIX_SINK_NAME);

    for vs in virtual_sinks {
        if vs.is_dynamic() {
            let matching: Vec<&ModuleInfo> = modules
                .iter()
                .filter(|m| {
                    m.name == "module-loopback"
                        && loopback_matches_virtual_sink(&m.args, &vs.name)
                        && m.args.contains("midikontrol.routing=dynamic")
                })
                .collect();

            if loaded_loopbacks_match_sinks(&matching, &[default_sink.as_str()]) {
                continue;
            }

            for m in matching {
                let id_str = m.id.to_string();
                pactl_run(&["unload-module", &id_str]);
            }
            load_virtual_sink_loopbacks(vs, Some(&default_sink));
        } else if vs.outputs.iter().any(|o| is_surround_51_sink(o)) {
            let desired_sinks = resolve_fixed_output_sinks(&vs.outputs, upmix_active);
            let matching: Vec<&ModuleInfo> = modules
                .iter()
                .filter(|m| {
                    m.name == "module-loopback"
                        && loopback_matches_virtual_sink(&m.args, &vs.name)
                        && m.args.contains("midikontrol.routing=fixed")
                })
                .collect();

            if loaded_loopbacks_match_sinks(&matching, &desired_sinks) {
                continue;
            }

            for m in matching {
                let id_str = m.id.to_string();
                pactl_run(&["unload-module", &id_str]);
            }
            load_virtual_sink_loopbacks(vs, Some(&default_sink));
        }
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

/// Explicitly mute or unmute a sink or source.
pub fn set_device_mute(is_source: bool, target: &str, muted: bool) {
    let cmd = if is_source {
        "set-source-mute"
    } else {
        "set-sink-mute"
    };
    pactl_run(&[cmd, target, if muted { "1" } else { "0" }]);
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
                && *name != DEFAULT_MONITOR_BUS_SINK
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

/// Check whether the virtual 5.1 Upmix sink (`Stereo_to_5.1`) is currently the system default sink.
#[must_use]
pub fn is_upmix_active() -> bool {
    get_default_sink().is_some_and(|s| s.eq_ignore_ascii_case(UPMIX_SINK_NAME))
}

/// Toggle the system default sink between `Stereo_to_5.1` (5.1 Upmix) and the previously active
/// hardware sink (or the discrete 5.1 sink as fallback).
/// Starts `pipewire-upmix.service` on demand if `Stereo_to_5.1` does not exist yet.
/// Returns `(upmix_now_active, resulting_sink_name)`.
pub fn toggle_upmix(
    virtual_sinks: &[VirtualSinkConfig],
    previous_sink: &mut Option<String>,
) -> (bool, String) {
    let current = get_default_sink().unwrap_or_default();
    let sinks = get_sink_id_map();

    if current.eq_ignore_ascii_case(UPMIX_SINK_NAME) {
        let target = previous_sink
            .as_deref()
            .filter(|s| {
                !s.eq_ignore_ascii_case(UPMIX_SINK_NAME)
                    && *s != DEFAULT_MONITOR_BUS_SINK
                    && !virtual_sinks.iter().any(|vs| vs.name == *s)
                    && sinks.contains_key(*s)
            })
            .map(ToString::to_string)
            .or_else(|| {
                sinks
                    .contains_key(SURROUND_51_SINK_NAME)
                    .then(|| SURROUND_51_SINK_NAME.to_string())
            })
            .or_else(|| {
                sinks
                    .keys()
                    .find(|name| {
                        let lower = name.to_ascii_lowercase();
                        !lower.contains("easyeffects")
                            && lower != "stereo_to_5.1"
                            && name.as_str() != DEFAULT_MONITOR_BUS_SINK
                            && !virtual_sinks.iter().any(|vs| vs.name == **name)
                    })
                    .cloned()
            });

        if let Some(fallback) = target {
            pactl_run(&["set-default-sink", &fallback]);
            reroute_dynamic_loopbacks_to_default(virtual_sinks);
            return (false, fallback);
        }
        return (true, current);
    }

    if !current.is_empty()
        && current != DEFAULT_MONITOR_BUS_SINK
        && !virtual_sinks.iter().any(|vs| vs.name == current)
    {
        *previous_sink = Some(current.clone());
    }

    let mut upmix_ready = sinks
        .keys()
        .any(|k| k.eq_ignore_ascii_case(UPMIX_SINK_NAME));

    if !upmix_ready {
        let _ = cmd_run("systemctl", &["--user", "start", "pipewire-upmix.service"]);
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if get_sink_id_map()
                .keys()
                .any(|k| k.eq_ignore_ascii_case(UPMIX_SINK_NAME))
            {
                upmix_ready = true;
                break;
            }
        }
    }

    if upmix_ready {
        pactl_run(&["set-default-sink", UPMIX_SINK_NAME]);
        reroute_dynamic_loopbacks_to_default(virtual_sinks);
        return (true, UPMIX_SINK_NAME.to_string());
    }

    (false, current)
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
    fn test_monitor_loopback_matching() {
        let args = "source=easyeffects_source sink=alsa_output.usb latency_msec=10 sink_input_properties=application.name=\"MidiKontrol\" midikontrol.monitor=easyeffects_source midikontrol.routing=fixed";
        assert!(loopback_matches_monitor_source(args, "easyeffects_source"));
        assert!(!loopback_matches_monitor_source(args, "other_source"));
        assert!(!loopback_matches_virtual_sink(args, "easyeffects_source"));
    }

    #[test]
    fn test_parse_pw_links_for_source_and_pairing() {
        let pw_out = "\
easyeffects_source:capture_FL
  |-> discord:input_FL
  |-> alsa_output.usb:playback_FL
easyeffects_source:capture_FR
  |-> alsa_output.usb:playback_FR
alsa_output.usb:playback_FL
  |<- easyeffects_source:capture_FL
";
        let links = parse_pw_links_for_source(pw_out, "easyeffects_source");
        assert_eq!(
            links,
            vec![
                (
                    "easyeffects_source:capture_FL".to_string(),
                    "alsa_output.usb:playback_FL".to_string()
                ),
                (
                    "easyeffects_source:capture_FR".to_string(),
                    "alsa_output.usb:playback_FR".to_string()
                ),
            ]
        );
        assert!(parse_pw_links_for_source(pw_out, "other_source").is_empty());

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

    #[test]
    fn test_resolve_fixed_output_sinks_with_upmix() {
        let only_51 = vec![SURROUND_51_SINK_NAME.to_string()];
        assert_eq!(
            resolve_fixed_output_sinks(&only_51, false),
            vec![SURROUND_51_SINK_NAME]
        );
        assert_eq!(
            resolve_fixed_output_sinks(&only_51, true),
            vec![UPMIX_SINK_NAME]
        );

        let mixed = vec![
            "alsa_output.usb.analog-stereo".to_string(),
            SURROUND_51_SINK_NAME.to_string(),
        ];
        assert_eq!(
            resolve_fixed_output_sinks(&mixed, false),
            vec!["alsa_output.usb.analog-stereo", SURROUND_51_SINK_NAME]
        );
        assert_eq!(
            resolve_fixed_output_sinks(&mixed, true),
            vec!["alsa_output.usb.analog-stereo", UPMIX_SINK_NAME]
        );

        let headphones_only = vec!["alsa_output.usb.analog-stereo".to_string()];
        assert_eq!(
            resolve_fixed_output_sinks(&headphones_only, true),
            vec!["alsa_output.usb.analog-stereo"]
        );

        let dedup = vec![
            SURROUND_51_SINK_NAME.to_string(),
            UPMIX_SINK_NAME.to_string(),
        ];
        assert_eq!(resolve_fixed_output_sinks(&dedup, true), vec![UPMIX_SINK_NAME]);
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

        assert!(loaded_loopbacks_match_sinks(&[&m1], &[SURROUND_51_SINK_NAME]));
        assert!(!loaded_loopbacks_match_sinks(&[&m1], &[UPMIX_SINK_NAME]));
        assert!(loaded_loopbacks_match_sinks(&[&m_upmix], &[UPMIX_SINK_NAME]));
        assert!(loaded_loopbacks_match_sinks(
            &[&m1, &m2],
            &["alsa_output.usb.analog-stereo", SURROUND_51_SINK_NAME]
        ));
        assert!(!loaded_loopbacks_match_sinks(
            &[&m1, &m2],
            &["alsa_output.usb.analog-stereo", UPMIX_SINK_NAME]
        ));
    }
}
