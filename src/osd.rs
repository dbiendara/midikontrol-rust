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

fn write_trigger(kind: &str, target: &str, label: &str, percent: i32) {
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

#[must_use]
fn app_label(target: &str) -> &str {
    target.split('|').next().unwrap_or(target).trim()
}

pub fn trigger_sink(target: &str, percent: i32) {
    write_trigger("sink", target, "", percent);
}

pub fn trigger_default_sink() {
    write_trigger("defaultsink", "", "", -1);
}

pub fn trigger_source(target: &str, percent: i32) {
    write_trigger("source", target, source_label(target), percent);
}

pub fn trigger_app(target: &str, percent: i32) {
    write_trigger("app", target, app_label(target), percent);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_labels() {
        assert_eq!(source_label("easyeffects_source"), "Mikrofon");
        assert_eq!(source_label("EasyEffects_Mic"), "Mikrofon");
        assert_eq!(source_label("alsa_input.usb"), "alsa_input.usb");

        assert_eq!(app_label("vivaldi|firefox"), "vivaldi");
        assert_eq!(app_label(" spotify "), "spotify");
    }

    #[test]
    fn test_trigger_path() {
        assert_eq!(
            trigger_path_in("/run/user/1000"),
            PathBuf::from("/run/user/1000/midikontrol-osd/trigger.json")
        );
    }
}
