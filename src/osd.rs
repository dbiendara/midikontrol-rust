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

fn trigger_path() -> PathBuf {
    let base = env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(base)
        .join("midikontrol-osd")
        .join("trigger.json")
}

/// Ensure the runtime directory and trigger file exist so Quickshell's FileView can watch it immediately.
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
        .map(|d| d.as_millis())
        .unwrap_or(0);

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

pub fn trigger_sink(target: &str, percent: i32) {
    write_trigger("sink", target, "", percent);
}

pub fn trigger_default_sink() {
    write_trigger("defaultsink", "", "", -1);
}

pub fn trigger_source(target: &str, percent: i32) {
    let label = if target.to_lowercase().contains("easyeffects") {
        "Mikrofon"
    } else {
        target
    };
    write_trigger("source", target, label, percent);
}

pub fn trigger_app(target: &str, percent: i32) {
    let label = target.split('|').next().unwrap_or(target).trim();
    write_trigger("app", target, label, percent);
}
