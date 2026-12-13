use std::collections::HashMap;
use std::process::Command;

use super::parse::{
    ModuleInfo, SinkInputInfo, parse_short_modules, parse_short_sinks, parse_sink_inputs,
};

pub(super) fn cmd_output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub(super) fn cmd_run(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}

pub(super) fn pactl_output(args: &[&str]) -> Option<String> {
    cmd_output("pactl", args)
}

pub(super) fn pactl_run(args: &[&str]) {
    let _ = cmd_run("pactl", args);
}

pub(super) fn unload_module(id: u32) {
    let id_str = id.to_string();
    pactl_run(&["unload-module", &id_str]);
}

#[must_use]
pub(super) fn list_short_modules() -> Vec<ModuleInfo> {
    pactl_output(&["list", "short", "modules"])
        .map(|out| parse_short_modules(&out))
        .unwrap_or_default()
}

#[must_use]
pub(super) fn pw_link_list() -> Option<String> {
    cmd_output("pw-link", &["-l"])
}

fn filter_ports_by_prefix(output: &str, prefix: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|p| p.starts_with(prefix))
        .map(ToString::to_string)
        .collect()
}

#[must_use]
pub(super) fn pw_link_ports(flag: &str, prefix: &str) -> Vec<String> {
    cmd_output("pw-link", &[flag])
        .map(|out| filter_ports_by_prefix(&out, prefix))
        .unwrap_or_default()
}

#[must_use]
pub fn get_sink_id_map() -> HashMap<String, u32> {
    pactl_output(&["list", "short", "sinks"])
        .map(|out| parse_short_sinks(&out))
        .unwrap_or_default()
}

fn parse_default_sink_output(output: &str) -> Option<String> {
    let trimmed = output.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[must_use]
pub fn get_default_sink() -> Option<String> {
    pactl_output(&["get-default-sink"]).and_then(|s| parse_default_sink_output(&s))
}

/// Fetch and parse all current sink inputs from `pactl`.
#[must_use]
pub fn get_sink_inputs() -> Vec<SinkInputInfo> {
    pactl_output(&["list", "sink-inputs"])
        .map(|out| parse_sink_inputs(&out))
        .unwrap_or_default()
}

const fn device_cmd(
    is_source: bool,
    source_cmd: &'static str,
    sink_cmd: &'static str,
) -> &'static str {
    if is_source { source_cmd } else { sink_cmd }
}

/// Set volume of a sink (output / virtual sink) or source (input/mic).
pub fn set_device_volume(is_source: bool, target: &str, percent: i32) {
    let cmd = device_cmd(is_source, "set-source-volume", "set-sink-volume");
    let pct = format!("{percent}%");
    pactl_run(&[cmd, target, &pct]);
}

/// Check if a sink or source is muted.
#[must_use]
pub fn is_device_muted(is_source: bool, target: &str) -> bool {
    let cmd = device_cmd(is_source, "get-source-mute", "get-sink-mute");
    pactl_output(&[cmd, target]).is_some_and(|out| out.contains("yes"))
}

/// Explicitly mute or unmute a sink or source.
pub fn set_device_mute(is_source: bool, target: &str, muted: bool) {
    let cmd = device_cmd(is_source, "set-source-mute", "set-sink-mute");
    pactl_run(&[cmd, target, if muted { "1" } else { "0" }]);
}

/// Toggle mute for a sink or source.
pub fn toggle_device_mute(is_source: bool, target: &str) {
    let cmd = device_cmd(is_source, "set-source-mute", "set-sink-mute");
    pactl_run(&[cmd, target, "toggle"]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_device_cmd_selection() {
        assert_eq!(
            device_cmd(true, "set-source-volume", "set-sink-volume"),
            "set-source-volume"
        );
        assert_eq!(
            device_cmd(false, "set-source-volume", "set-sink-volume"),
            "set-sink-volume"
        );
    }

    #[test]
    fn test_parse_default_sink_output() {
        assert_eq!(
            parse_default_sink_output("  alsa_output.pci.analog-stereo \n"),
            Some("alsa_output.pci.analog-stereo".to_string())
        );
        assert_eq!(parse_default_sink_output("   \n"), None);
    }

    #[test]
    fn test_filter_ports_by_prefix() {
        let output = "\
  easyeffects_source:capture_FL
  easyeffects_source:capture_FR
  other_node:capture_FL
";
        assert_eq!(
            filter_ports_by_prefix(output, "easyeffects_source:"),
            vec![
                "easyeffects_source:capture_FL".to_string(),
                "easyeffects_source:capture_FR".to_string(),
            ]
        );
    }
}
