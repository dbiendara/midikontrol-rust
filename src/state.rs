use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Instant;

use crate::audio;
use crate::config::Config;
use crate::dbus::DbusClient;
use crate::led_api::SharedLedOverrides;
use crate::midi::{self, SharedMidiOut};
use crate::routing::SharedRouting;
use crate::slider::SliderDispatcher;

pub type SharedConfig = Arc<RwLock<Config>>;
pub type SharedSaveStamp = Arc<Mutex<Option<Instant>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconnectReason {
    Wakeup,
    Disconnected,
}

/// Shared runtime state passed across MIDI dispatch, live routing, and background workers.
#[derive(Clone)]
pub struct AppContext {
    pub config: SharedConfig,
    pub last_self_save: SharedSaveStamp,
    pub routing: SharedRouting,
    pub led_overrides: SharedLedOverrides,
    pub midi_out: SharedMidiOut,
    pub dbus: Arc<DbusClient>,
    pub sync_tx: Sender<()>,
    pub slider: Arc<SliderDispatcher>,
}

impl AppContext {
    pub fn request_led_sync(&self) {
        let _ = self.sync_tx.send(());
    }

    pub fn set_led_if_not_overridden(&self, led_id: u8, on: bool) {
        if !self.led_overrides.is_overridden(led_id) {
            midi::with_midi_out(&self.midi_out, |out| midi::set_led(out, led_id, on));
        }
    }

    pub fn save_config_recorded(&self, cfg: &Config) {
        if let Ok(mut stamp) = self.last_self_save.lock() {
            *stamp = Some(Instant::now());
        }
        if let Err(err) = cfg.save() {
            eprintln!("Fehler beim Speichern von config.json: {err}");
        }
    }

    pub fn sync_leds_after_connect(&self, flash: bool) {
        let Some(cfg_snapshot) = self.config.read().ok().map(|guard| guard.clone()) else {
            return;
        };
        let states: Vec<(u8, bool)> = midi::collect_led_states(&cfg_snapshot)
            .into_iter()
            .filter(|(led_id, _)| !self.led_overrides.is_overridden(*led_id))
            .collect();
        let override_states = self.led_overrides.current_led_states();
        midi::with_midi_out(&self.midi_out, |out| {
            if flash {
                midi::flash_all_leds(out);
            }
            midi::apply_led_states(out, &states);
            midi::apply_led_states(out, &override_states);
        });
    }
}

/// Re-synchronize virtual sinks, monitor bus, and active source monitors after live reload or wakeup.
pub fn sync_audio_for_config(cfg: &Config) {
    audio::sync_virtual_sinks(&cfg.virtual_sinks);
    audio::sync_monitor_bus(cfg.has_monitor_mappings());
    audio::sync_active_source_monitors(&cfg.configured_source_monitors(), &cfg.virtual_sinks);
}

/// Spawn a fire-and-forget shell command with detached stdio.
pub fn spawn_shell_command(cmd: String) {
    thread::spawn(move || {
        if let Err(err) = Command::new("sh")
            .arg("-c")
            .arg(&cmd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            eprintln!("Fehler beim Ausführen von Befehl '{cmd}': {err}");
        }
    });
}
