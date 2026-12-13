use std::env;
use std::fs;
use std::path::{Path, PathBuf};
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
    display_value: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    muted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    route_targets: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout_ms: Option<u32>,
}

impl<'a> OsdTrigger<'a> {
    fn new(kind: &'a str, target: &'a str, label: &'a str, percent: i32) -> Self {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        Self {
            ts,
            kind,
            target,
            label,
            percent,
            display_value: None,
            muted: None,
            active: None,
            route_targets: None,
            timeout_ms: None,
        }
    }

    const fn display_value(mut self, value: &'a str) -> Self {
        self.display_value = Some(value);
        self
    }

    const fn muted(mut self, muted: bool) -> Self {
        self.muted = Some(muted);
        self
    }

    const fn active(mut self, active: bool) -> Self {
        self.active = Some(active);
        self
    }

    const fn route_targets(mut self, targets: &'a [String]) -> Self {
        self.route_targets = Some(targets);
        self
    }

    const fn timeout_ms(mut self, timeout_ms: u32) -> Self {
        self.timeout_ms = Some(timeout_ms);
        self
    }

    fn write(self) {
        self.write_to(&trigger_path());
    }

    fn write_to(self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(&self) {
            let _ = fs::write(path, json);
        }
    }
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

#[must_use]
fn source_label(target: &str) -> &str {
    if target.to_lowercase().contains("easyeffects") {
        "Mikrofon"
    } else {
        target
    }
}

#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub(crate) fn slider_percent(value: i32, min: i32, max: i32) -> i32 {
    let span = (f64::from(max) - f64::from(min)).abs().max(1.0);
    let dist = (f64::from(value) - f64::from(min)).abs();
    ((dist / span) * 100.0).round().clamp(0.0, 100.0) as i32
}

#[must_use]
pub(crate) fn format_slider_display(value: i32, unit: Option<&str>) -> String {
    match unit.map(str::trim).filter(|u| !u.is_empty()) {
        Some(u) => format!("{value}{u}"),
        None => value.to_string(),
    }
}

pub fn trigger_sink(target: &str, percent: i32) {
    OsdTrigger::new("sink", target, "", percent).write();
}

pub fn trigger_virtual_sink(target: &str, label: &str, percent: i32) {
    OsdTrigger::new("virtual_sink", target, label, percent).write();
}

pub fn trigger_default_sink() {
    OsdTrigger::new("defaultsink", "", "", -1).write();
}

pub fn trigger_upmix_toggle(active: bool, target_sink: &str, label: &str) {
    OsdTrigger::new("upmix_toggle", target_sink, label, -1)
        .active(active)
        .write();
}

pub fn trigger_source(target: &str, percent: i32) {
    OsdTrigger::new("source", target, source_label(target), percent).write();
}

pub fn trigger_source_mute(target: &str, muted: bool) {
    OsdTrigger::new("source", target, source_label(target), -1)
        .muted(muted)
        .write();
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
    OsdTrigger::new("source_monitor", target, resolved_label, -1)
        .active(active)
        .route_targets(&targets)
        .write();
}

pub fn trigger_routing_pick(
    virtual_sink: &str,
    label: &str,
    route_targets: &[String],
    timeout_ms: u32,
) {
    OsdTrigger::new("routing_pick", virtual_sink, label, -1)
        .route_targets(route_targets)
        .timeout_ms(timeout_ms)
        .write();
}

pub fn trigger_routing_applied(virtual_sink: &str, label: &str, route_targets: &[String]) {
    OsdTrigger::new("routing_applied", virtual_sink, label, -1)
        .route_targets(route_targets)
        .write();
}

pub fn trigger_command(label: &str) {
    OsdTrigger::new("command", "", label, -1).write();
}

pub fn trigger_slider_command(
    label: &str,
    value: i32,
    min: i32,
    max: i32,
    unit: Option<&str>,
) {
    let pct = slider_percent(value, min, max);
    let display = format_slider_display(value, unit);
    OsdTrigger::new("slider_command", "", label, pct)
        .display_value(&display)
        .write();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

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

    #[test]
    fn test_slider_percent_and_display() {
        assert_eq!(slider_percent(0, 0, 100), 0);
        assert_eq!(slider_percent(50, 0, 100), 50);
        assert_eq!(slider_percent(100, 0, 100), 100);
        assert_eq!(slider_percent(4600, 2700, 6500), 50);
        // Reversed range (e.g. 6500K -> 2700K)
        assert_eq!(slider_percent(6500, 6500, 2700), 0);
        assert_eq!(slider_percent(2700, 6500, 2700), 100);
        // Equal bounds do not divide by zero
        assert_eq!(slider_percent(10, 10, 10), 0);

        assert_eq!(format_slider_display(50, Some("%")), "50%");
        assert_eq!(format_slider_display(4000, Some(" K ")), "4000K");
        assert_eq!(format_slider_display(42, Some("   ")), "42");
        assert_eq!(format_slider_display(42, None), "42");
    }

    #[test]
    fn test_osd_trigger_json_wire_format() {
        let sink_json: Value = serde_json::to_value(OsdTrigger::new("sink", "alsa_out", "", 75))
            .expect("serialize sink trigger");
        assert_eq!(sink_json["kind"], "sink");
        assert_eq!(sink_json["target"], "alsa_out");
        assert_eq!(sink_json["label"], "");
        assert_eq!(sink_json["percent"], 75);
        assert!(sink_json.get("display_value").is_none());
        assert!(sink_json.get("muted").is_none());
        assert!(sink_json.get("active").is_none());
        assert!(sink_json.get("route_targets").is_none());
        assert!(sink_json.get("timeout_ms").is_none());

        let targets = vec!["alsa_output.a".to_string()];
        let pick_json: Value = serde_json::to_value(
            OsdTrigger::new("routing_pick", "mk_musik", "Musik", -1)
                .route_targets(&targets)
                .timeout_ms(5000),
        )
        .expect("serialize routing_pick trigger");
        assert_eq!(pick_json["kind"], "routing_pick");
        assert_eq!(pick_json["route_targets"], serde_json::json!(["alsa_output.a"]));
        assert_eq!(pick_json["timeout_ms"], 5000);
        assert!(pick_json.get("display_value").is_none());

        let slider_json: Value = serde_json::to_value(
            OsdTrigger::new("slider_command", "", "Helligkeit", 60).display_value("60%"),
        )
        .expect("serialize slider_command trigger");
        assert_eq!(slider_json["kind"], "slider_command");
        assert_eq!(slider_json["label"], "Helligkeit");
        assert_eq!(slider_json["percent"], 60);
        assert_eq!(slider_json["display_value"], "60%");
    }
}
