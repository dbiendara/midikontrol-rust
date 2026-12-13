use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, SystemTime};

use midir::{
    MidiInput, MidiInputConnection, MidiInputPort, MidiOutput, MidiOutputConnection, MidiOutputPort,
};
use zbus::blocking::Connection;

use crate::audio;
use crate::config::{Config, Mapping};
use crate::dbus::LoginManagerProxyBlocking;
use crate::led_api::SharedLedOverrides;
use crate::midi::{self, CC_STATUS_BYTE, SharedMidiOut};
use crate::midi_dispatch::handle_midi_cc;
use crate::state::{AppContext, ReconnectReason, SharedConfig, sync_audio_for_config};

pub const MIDI_HEALTH_CHECK_INTERVAL: Duration = Duration::from_secs(3);
const RECONNECT_DELAY: Duration = Duration::from_secs(2);
const LED_SYNC_DEBOUNCE: Duration = Duration::from_millis(100);
const BLINK_INTERVAL: Duration = Duration::from_millis(500);
const WAKEUP_SYNC_DELAY: Duration = Duration::from_secs(2);
const CONFIG_POLL_INTERVAL: Duration = Duration::from_millis(500);
const SELF_SAVE_IGNORE_WINDOW: Duration = Duration::from_millis(1200);

fn connect_nanokontrol() -> (MidiInput, MidiOutput, MidiInputPort, MidiOutputPort) {
    let mut logged_waiting = false;
    loop {
        let mut midi_in = match MidiInput::new(midi::MIDI_IN_CLIENT_NAME) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("Fehler beim Initialisieren von MidiInput: {e}. Warte...");
                thread::sleep(RECONNECT_DELAY);
                continue;
            }
        };

        let midi_out = match MidiOutput::new(midi::MIDI_OUT_CLIENT_NAME) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("Fehler beim Initialisieren von MidiOutput: {e}. Warte...");
                thread::sleep(RECONNECT_DELAY);
                continue;
            }
        };

        if let Some((in_port, out_port)) = midi::find_nano_ports(&mut midi_in, &midi_out) {
            println!("nanoKONTROL2 erfolgreich gefunden.");
            return (midi_in, midi_out, in_port, out_port);
        }

        if !logged_waiting {
            println!("Warte auf nanoKONTROL2 Controller...");
            logged_waiting = true;
        }
        thread::sleep(RECONNECT_DELAY);
    }
}

pub fn establish_midi_connections(ctx: &AppContext) -> (MidiInputConnection<()>, MidiOutputConnection) {
    loop {
        let (midi_in, midi_out, in_port, out_port) = connect_nanokontrol();
        let conn_out = match midi_out.connect(&out_port, midi::MIDI_OUT_PORT_NAME) {
            Ok(conn) => conn,
            Err(err) => {
                eprintln!("Fehler beim Verbinden von MidiOutput: {err}. Versuche erneut...");
                thread::sleep(RECONNECT_DELAY);
                continue;
            }
        };

        let mut last_vols = HashMap::<u8, i32>::new();
        let callback_ctx = ctx.clone();

        match midi_in.connect(
            &in_port,
            midi::MIDI_IN_PORT_NAME,
            move |_, message, ()| {
                if message.len() < 3 || message[0] != CC_STATUS_BYTE {
                    return;
                }
                handle_midi_cc(message[1], message[2], &callback_ctx, &mut last_vols);
            },
            (),
        ) {
            Ok(conn_in) => return (conn_in, conn_out),
            Err(err) => {
                eprintln!("Fehler beim Verbinden von MidiInput: {err}. Versuche erneut...");
                drop(conn_out);
                thread::sleep(RECONNECT_DELAY);
            }
        }
    }
}

/// Coalesces bursts of LED sync requests (e.g. from `pactl subscribe` or mute buttons)
/// and queries `pactl` outside the MIDI output mutex.
pub fn spawn_led_sync_worker(
    conn: SharedMidiOut,
    config: SharedConfig,
    led_overrides: SharedLedOverrides,
) -> Sender<()> {
    let (tx, rx): (Sender<()>, Receiver<()>) = mpsc::channel();
    thread::spawn(move || {
        while rx.recv().is_ok() {
            thread::sleep(LED_SYNC_DEBOUNCE);
            while rx.try_recv().is_ok() {}

            let cfg_snapshot = match config.read() {
                Ok(guard) => guard.clone(),
                Err(_) => continue,
            };
            let states: Vec<(u8, bool)> = midi::collect_led_states(&cfg_snapshot)
                .into_iter()
                .filter(|(led_id, _)| !led_overrides.is_overridden(*led_id))
                .collect();
            midi::with_midi_out(&conn, |out| midi::apply_led_states(out, &states));
        }
    });
    tx
}

pub fn spawn_sleep_monitor(config: SharedConfig, reconnect_tx: Sender<ReconnectReason>) {
    thread::spawn(move || {
        loop {
            let system_bus = match Connection::system() {
                Ok(bus) => bus,
                Err(err) => {
                    eprintln!("Warnung: System-D-Bus für Sleep-Monitor nicht erreichbar: {err}");
                    thread::sleep(RECONNECT_DELAY);
                    continue;
                }
            };
            let proxy = match LoginManagerProxyBlocking::new(&system_bus) {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("Warnung: login1-Proxy konnte nicht erstellt werden: {err}");
                    thread::sleep(RECONNECT_DELAY);
                    continue;
                }
            };
            let signals = match proxy.receive_prepare_for_sleep() {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("Warnung: PrepareForSleep-Signal konnte nicht abonniert werden: {err}");
                    thread::sleep(RECONNECT_DELAY);
                    continue;
                }
            };

            for signal in signals {
                if let Ok(args) = signal.args()
                    && !args.sleep
                {
                    println!(
                        "System aus Standby aufgewacht – synchronisiere Audio & verbinde MIDI neu..."
                    );
                    thread::sleep(WAKEUP_SYNC_DELAY);
                    if let Ok(cfg_snapshot) = config.read().map(|guard| guard.clone()) {
                        sync_audio_for_config(&cfg_snapshot);
                    }
                    let _ = reconnect_tx.send(ReconnectReason::Wakeup);
                }
            }

            eprintln!("Warnung: Sleep-Monitor Signal-Stream beendet. Verbinde neu...");
            thread::sleep(RECONNECT_DELAY);
        }
    });
}

enum BlinkKind {
    VirtualSink,
    MonitorBus,
}

struct BlinkTarget {
    kind: BlinkKind,
    target: String,
    led_id: u8,
    is_static: bool,
}

fn collect_blink_targets(cfg: &Config) -> Vec<BlinkTarget> {
    if !cfg.enable_blinking || !cfg.has_blink_mappings() {
        return Vec::new();
    }
    cfg.mappings
        .values()
        .filter_map(|mapping| match mapping {
            Mapping::VirtualSink {
                target,
                blink_led: Some(led_id),
            } => Some(BlinkTarget {
                kind: BlinkKind::VirtualSink,
                target: target.clone(),
                led_id: *led_id,
                is_static: cfg.is_static_led(*led_id),
            }),
            Mapping::MonitorVolume {
                target,
                blink_led: Some(led_id),
                ..
            } => Some(BlinkTarget {
                kind: BlinkKind::MonitorBus,
                target: target.clone(),
                led_id: *led_id,
                is_static: cfg.is_static_led(*led_id),
            }),
            _ => None,
        })
        .collect()
}

pub fn spawn_blink_monitor(ctx: AppContext) {
    thread::spawn(move || {
        let mut toggle = false;
        let mut updates = Vec::new();

        loop {
            toggle = !toggle;

            let targets = ctx
                .config
                .read()
                .ok()
                .map(|cfg| collect_blink_targets(&cfg))
                .unwrap_or_default();

            if !targets.is_empty() {
                let has_vs = targets
                    .iter()
                    .any(|t| matches!(t.kind, BlinkKind::VirtualSink));
                // Fetch sink-inputs and sink IDs once per tick outside the MIDI output mutex
                let inputs = if has_vs {
                    audio::get_sink_inputs()
                } else {
                    Vec::new()
                };
                let sink_ids = if has_vs {
                    audio::get_sink_id_map()
                } else {
                    HashMap::new()
                };
                let active_pick_led = ctx.routing.lock().ok().and_then(|r| r.active_pick_led());

                updates.clear();
                for entry in &targets {
                    if active_pick_led == Some(entry.led_id)
                        || ctx.led_overrides.is_overridden(entry.led_id)
                    {
                        continue;
                    }
                    let is_active = match entry.kind {
                        BlinkKind::VirtualSink => {
                            audio::is_virtual_sink_emitting_audio(&inputs, &sink_ids, &entry.target)
                        }
                        BlinkKind::MonitorBus => audio::is_source_monitored(&entry.target),
                    };
                    let on = if is_active { toggle } else { entry.is_static };
                    updates.push((entry.led_id, on));
                }

                if !updates.is_empty() {
                    midi::with_midi_out(&ctx.midi_out, |out| midi::apply_led_states(out, &updates));
                }
            }

            thread::sleep(BLINK_INTERVAL);
        }
    });
}

pub fn spawn_config_watcher(ctx: AppContext) {
    let Some(path) = Config::find_config_path() else {
        return;
    };

    thread::spawn(move || {
        let mut last_mtime: Option<SystemTime> =
            fs::metadata(&path).and_then(|m| m.modified()).ok();

        loop {
            thread::sleep(CONFIG_POLL_INTERVAL);
            let Ok(mtime) = fs::metadata(&path).and_then(|m| m.modified()) else {
                continue;
            };
            if last_mtime == Some(mtime) {
                continue;
            }
            last_mtime = Some(mtime);

            let is_self_save = ctx
                .last_self_save
                .lock()
                .ok()
                .and_then(|g| *g)
                .is_some_and(|ts| ts.elapsed() < SELF_SAVE_IGNORE_WINDOW);
            if is_self_save {
                continue;
            }

            // Brief settle delay in case an editor or config_gui.py is mid-write
            thread::sleep(Duration::from_millis(80));
            match Config::load_from_path(&path) {
                Ok(new_cfg) => {
                    println!(
                        "Konfiguration live neu geladen ({} virtuelle Sinks, {} Mappings).",
                        new_cfg.virtual_sinks.len(),
                        new_cfg.mappings.len()
                    );
                    let cfg_for_audio = new_cfg.clone();
                    if let Ok(mut guard) = ctx.config.write() {
                        *guard = new_cfg;
                    }
                    sync_audio_for_config(&cfg_for_audio);
                    ctx.request_led_sync();
                }
                Err(err) => {
                    eprintln!("Warnung: Geänderte config.json ungültig (behalte alte Config): {err}");
                }
            }
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PulseEventActions {
    sync_leds: bool,
    reroute_default: bool,
    auto_route: bool,
}

fn classify_pulse_event(line: &str) -> PulseEventActions {
    let is_change = line.contains("change");
    PulseEventActions {
        sync_leds: is_change && (line.contains("sink") || line.contains("source")),
        reroute_default: is_change && line.contains("server"),
        auto_route: line.contains("sink-input") && (line.contains("new") || is_change),
    }
}

pub fn spawn_pulse_monitor(ctx: AppContext) {
    thread::spawn(move || {
        let mut routed_ids = HashSet::new();
        if let Ok(guard) = ctx.config.read() {
            audio::auto_route_apps(&guard.virtual_sinks, &mut routed_ids);
        }

        loop {
            if let Ok(mut child) = Command::new("pactl")
                .arg("subscribe")
                .stdout(Stdio::piped())
                .spawn()
            {
                if let Some(stdout) = child.stdout.take() {
                    let reader = BufReader::new(stdout);
                    for line in reader.lines().map_while(Result::ok) {
                        let actions = classify_pulse_event(&line);
                        if actions.sync_leds {
                            ctx.request_led_sync();
                        }
                        if actions.reroute_default
                            && let Ok(guard) = ctx.config.read()
                        {
                            audio::reroute_dynamic_loopbacks_to_default(&guard.virtual_sinks);
                            audio::sync_active_source_monitors(
                                &guard.configured_source_monitors(),
                                &guard.virtual_sinks,
                            );
                        }
                        if actions.auto_route
                            && let Ok(guard) = ctx.config.read()
                            && guard.has_auto_route_apps()
                        {
                            audio::auto_route_apps(&guard.virtual_sinks, &mut routed_ids);
                        }
                    }
                }
                let _ = child.wait();
            }
            thread::sleep(RECONNECT_DELAY);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_pulse_event() {
        assert_eq!(
            classify_pulse_event("Event 'change' on sink #42"),
            PulseEventActions {
                sync_leds: true,
                reroute_default: false,
                auto_route: false,
            }
        );
        assert_eq!(
            classify_pulse_event("Event 'change' on source #7"),
            PulseEventActions {
                sync_leds: true,
                reroute_default: false,
                auto_route: false,
            }
        );
        assert_eq!(
            classify_pulse_event("Event 'change' on server #0"),
            PulseEventActions {
                sync_leds: false,
                reroute_default: true,
                auto_route: false,
            }
        );
        assert_eq!(
            classify_pulse_event("Event 'new' on sink-input #105"),
            PulseEventActions {
                sync_leds: false,
                reroute_default: false,
                auto_route: true,
            }
        );
        assert_eq!(
            classify_pulse_event("Event 'change' on sink-input #105"),
            PulseEventActions {
                sync_leds: true,
                reroute_default: false,
                auto_route: true,
            }
        );
        assert_eq!(
            classify_pulse_event("Event 'remove' on sink-input #105"),
            PulseEventActions {
                sync_leds: false,
                reroute_default: false,
                auto_route: false,
            }
        );
    }
}
