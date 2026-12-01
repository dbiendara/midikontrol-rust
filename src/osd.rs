use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

#[derive(Serialize)]
struct OsdTrigger<'a> {
    ts: u128,
    kind: &'a str,
    target: &'a str,
    label: &'a str,
    percent: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    muted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    route_targets: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout_ms: Option<u32>,
}

fn trigger_path_in(base: &str) -> PathBuf {
    PathBuf::from(base)
        .join("midikontrol-osd")
        .join("trigger.json")
}

fn trigger_path() -> PathBuf {
    let base = env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/tmp".to_string());
    trigger_path_in(&base)
}

/// Ensure the runtime directory and trigger file exist so Quickshell's `FileView` can watch it immediately.
pub fn ensure_trigger_file() {
    let path = trigger_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if !path.exists() {
        let _ = fs::write(&path, "");
    }
}

#[allow(clippy::too_many_arguments)]
fn write_trigger(
    kind: &str,
    target: &str,
    label: &str,
    percent: i32,
    muted: Option<bool>,
    active: Option<bool>,
    route_targets: Option<&[String]>,
    timeout_ms: Option<u32>,
) {
    let path = trigger_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());

    let payload = OsdTrigger {
        ts,
        kind,
        target,
        label,
        percent,
        muted,
        active,
        route_targets,
        timeout_ms,
    };

    if let Ok(json) = serde_json::to_string(&payload) {
        let _ = fs::write(&path, json);
    }
}

#[must_use]
fn source_label(target: &str) -> &str {
    if target.to_lowercase().contains("easyeffects") {
        "Mikrofon"
    } else {
        target
    }
}

pub fn trigger_sink(target: &str, percent: i32) {
    write_trigger("sink", target, "", percent, None, None, None, None);
}

pub fn trigger_virtual_sink(target: &str, label: &str, percent: i32) {
    write_trigger("virtual_sink", target, label, percent, None, None, None, None);
}

pub fn trigger_default_sink() {
    write_trigger("defaultsink", "", "", -1, None, None, None, None);
}

pub fn trigger_upmix_toggle(active: bool, target_sink: &str, label: &str) {
    write_trigger(
        "upmix_toggle",
        target_sink,
        label,
        -1,
        None,
        Some(active),
        None,
        None,
    );
}

pub fn trigger_source(target: &str, percent: i32) {
    write_trigger("source", target, source_label(target), percent, None, None, None, None);
}

pub fn trigger_source_mute(target: &str, muted: bool) {
    write_trigger(
        "source",
        target,
        source_label(target),
        -1,
        Some(muted),
        None,
        None,
        None,
    );
}

pub fn trigger_source_monitor(
    target: &str,
    label: &str,
    monitor_sink: Option<&str>,
    active: bool,
) {
    let resolved_label = if label.trim().is_empty() {
        source_label(target)
    } else {
        label.trim()
    };
    let targets: Vec<String> = monitor_sink
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| vec![s.to_string()])
        .unwrap_or_default();
    write_trigger(
        "source_monitor",
        target,
        resolved_label,
        -1,
        None,
        Some(active),
        Some(&targets),
        None,
    );
}

pub fn trigger_routing_pick(
    virtual_sink: &str,
    label: &str,
    route_targets: &[String],
    timeout_ms: u32,
) {
    write_trigger(
        "routing_pick",
        virtual_sink,
        label,
        -1,
        None,
        None,
        Some(route_targets),
        Some(timeout_ms),
    );
}

pub fn trigger_routing_applied(virtual_sink: &str, label: &str, route_targets: &[String]) {
    write_trigger(
        "routing_applied",
        virtual_sink,
        label,
        -1,
        None,
        None,
        Some(route_targets),
        None,
    );
}

pub fn trigger_command(label: &str) {
    write_trigger("command", "", label, -1, None, None, None, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_labels() {
        assert_eq!(source_label("easyeffects_source"), "Mikrofon");
        assert_eq!(source_label("EasyEffects_Mic"), "Mikrofon");
        assert_eq!(source_label("alsa_input.usb"), "alsa_input.usb");
    }

    #[test]
    fn test_trigger_path() {
        assert_eq!(
            trigger_path_in("/run/user/1000"),
            PathBuf::from("/run/user/1000/midikontrol-osd/trigger.json")
        );
    }
}
