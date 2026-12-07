mod audio;
mod config;
mod dbus;
mod led_api;
mod midi;
mod osd;

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use midir::{
    MidiInput, MidiInputConnection, MidiInputPort, MidiOutput, MidiOutputConnection, MidiOutputPort,
};
use zbus::blocking::Connection;

use config::{Config, Mapping, MediaAction, SoloTarget};
use dbus::{DbusClient, LoginManagerProxyBlocking};
use led_api::{LedOverrides, SharedLedOverrides};
use midi::{CC_STATUS_BYTE, SharedMidiOut, midi_to_volume};

const RECONNECT_DELAY: Duration = Duration::from_secs(2);
const MIDI_HEALTH_CHECK_INTERVAL: Duration = Duration::from_secs(3);
const LED_SYNC_DEBOUNCE: Duration = Duration::from_millis(100);
const BLINK_INTERVAL: Duration = Duration::from_millis(500);
const WAKEUP_SYNC_DELAY: Duration = Duration::from_secs(2);
const ROUTING_PICK_TIMEOUT: Duration = Duration::from_secs(5);
const SOLO_LONG_PRESS: Duration = Duration::from_millis(600);
const KNOB_PICK_COOLDOWN: Duration = Duration::from_millis(500);
const ROUTING_BLINK_INTERVAL: Duration = Duration::from_millis(140);
const CONFIG_POLL_INTERVAL: Duration = Duration::from_millis(500);
const SELF_SAVE_IGNORE_WINDOW: Duration = Duration::from_millis(1200);

type SharedConfig = Arc<RwLock<Config>>;
type SharedRouting = Arc<Mutex<RoutingState>>;
type SharedSaveStamp = Arc<Mutex<Option<Instant>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReconnectReason {
    Wakeup,
    Disconnected,
}

#[derive(Debug, Clone)]
struct RoutingPick {
    id: u64,
    solo_cc: u8,
    target: SoloTarget,
    label: String,
    expires_at: Instant,
}

#[derive(Debug)]
struct SoloPress {
    id: u64,
    cc: u8,
    target: SoloTarget,
    label: String,
    long_press_handled: bool,
}

#[derive(Default)]
struct RoutingState {
    next_id: u64,
    pressed_solo: Option<SoloPress>,
    active_pick: Option<RoutingPick>,
    knob_cooldowns: HashMap<u8, Instant>,
}

impl RoutingState {
    fn next_token(&mut self) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        self.next_id
    }

    fn active_pick_led(&self) -> Option<u8> {
        self.active_pick
            .as_ref()
            .filter(|p| Instant::now() < p.expires_at)
            .map(|p| p.solo_cc)
    }
}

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

#[allow(clippy::too_many_arguments)]
fn establish_midi_connections(
    config: &SharedConfig,
    last_self_save: &SharedSaveStamp,
    routing: &SharedRouting,
    led_overrides: &SharedLedOverrides,
    shared_conn: &SharedMidiOut,
    dbus_client: &Arc<DbusClient>,
    sync_tx: &Sender<()>,
) -> (MidiInputConnection<()>, MidiOutputConnection) {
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
        let loop_config = Arc::clone(config);
        let loop_save = Arc::clone(last_self_save);
        let loop_routing = Arc::clone(routing);
        let loop_overrides = Arc::clone(led_overrides);
        let loop_conn = Arc::clone(shared_conn);
        let loop_dbus = Arc::clone(dbus_client);
        let loop_sync = sync_tx.clone();

        match midi_in.connect(
            &in_port,
            midi::MIDI_IN_PORT_NAME,
            move |_, message, ()| {
                if message.len() < 3 || message[0] != CC_STATUS_BYTE {
                    return;
                }
                handle_midi_cc(
                    message[1],
                    message[2],
                    &loop_config,
                    &loop_save,
                    &loop_routing,
                    &loop_overrides,
                    &loop_conn,
                    &loop_dbus,
                    &mut last_vols,
                    &loop_sync,
                );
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

fn sync_leds_after_connect(
    conn: &SharedMidiOut,
    config: &SharedConfig,
    led_overrides: &SharedLedOverrides,
    flash: bool,
) {
    let Some(cfg_snapshot) = config.read().ok().map(|guard| guard.clone()) else {
        return;
    };
    let states: Vec<(u8, bool)> = midi::collect_led_states(&cfg_snapshot)
        .into_iter()
        .filter(|(led_id, _)| !led_overrides.is_overridden(*led_id))
        .collect();
    let override_states = led_overrides.current_led_states();
    if let Ok(mut guard) = conn.lock()
        && let Some(out) = guard.as_mut()
    {
        if flash {
            midi::flash_all_leds(out);
        }
        midi::apply_led_states(out, &states);
        midi::apply_led_states(out, &override_states);
    }
}

/// Coalesces bursts of LED sync requests (e.g. from `pactl subscribe` or mute buttons)
/// and queries `pactl` outside the MIDI output mutex.
fn spawn_led_sync_worker(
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
            if let Ok(mut guard) = conn.lock()
                && let Some(out) = guard.as_mut()
            {
                midi::apply_led_states(out, &states);
            }
        }
    });
    tx
}

fn spawn_sleep_monitor(config: SharedConfig, reconnect_tx: Sender<ReconnectReason>) {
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
                        audio::sync_virtual_sinks(&cfg_snapshot.virtual_sinks);
                        audio::sync_monitor_bus(cfg_snapshot.has_monitor_mappings());
                        audio::sync_active_source_monitors(
                            &cfg_snapshot.configured_source_monitors(),
                            &cfg_snapshot.virtual_sinks,
                        );
                    }
                    let _ = reconnect_tx.send(ReconnectReason::Wakeup);
                }
            }

            eprintln!("Warnung: Sleep-Monitor Signal-Stream beendet. Verbinde neu...");
            thread::sleep(RECONNECT_DELAY);
        }
    });
}

fn spawn_blink_monitor(
    conn: SharedMidiOut,
    config: SharedConfig,
    routing: SharedRouting,
    led_overrides: SharedLedOverrides,
) {
    thread::spawn(move || {
        let mut toggle = false;
        let mut updates = Vec::new();

        loop {
            toggle = !toggle;
            enum BlinkKind {
                VirtualSink,
                MonitorBus,
            }

            let targets: Vec<(BlinkKind, String, u8, bool)> = config
                .read()
                .ok()
                .filter(|cfg| cfg.enable_blinking && cfg.has_blink_mappings())
                .map(|cfg| {
                    cfg.mappings
                        .values()
                        .filter_map(|mapping| match mapping {
                            Mapping::VirtualSink {
                                target,
                                blink_led: Some(led_id),
                            } => Some((
                                BlinkKind::VirtualSink,
                                target.clone(),
                                *led_id,
                                cfg.is_static_led(*led_id),
                            )),
                            Mapping::MonitorVolume {
                                target,
                                blink_led: Some(led_id),
                                ..
                            } => Some((
                                BlinkKind::MonitorBus,
                                target.clone(),
                                *led_id,
                                cfg.is_static_led(*led_id),
                            )),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();

            if !targets.is_empty() {
                let has_vs = targets
                    .iter()
                    .any(|(kind, _, _, _)| matches!(kind, BlinkKind::VirtualSink));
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
                let active_pick_led = routing.lock().ok().and_then(|r| r.active_pick_led());

                updates.clear();
                for (kind, target, led_id, is_static) in &targets {
                    if active_pick_led == Some(*led_id) || led_overrides.is_overridden(*led_id) {
                        continue;
                    }
                    let is_active = match kind {
                        BlinkKind::VirtualSink => {
                            audio::is_virtual_sink_emitting_audio(&inputs, &sink_ids, target)
                        }
                        BlinkKind::MonitorBus => audio::is_source_monitored(target),
                    };
                    let on = if is_active { toggle } else { *is_static };
                    updates.push((*led_id, on));
                }

                if !updates.is_empty()
                    && let Ok(mut guard) = conn.lock()
                    && let Some(out) = guard.as_mut()
                {
                    midi::apply_led_states(out, &updates);
                }
            }

            thread::sleep(BLINK_INTERVAL);
        }
    });
}

fn spawn_config_watcher(
    config: SharedConfig,
    sync_tx: Sender<()>,
    last_self_save: SharedSaveStamp,
) {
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

            let is_self_save = last_self_save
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
                    let vs_clone = new_cfg.virtual_sinks.clone();
                    let monitors_clone = new_cfg.configured_source_monitors();
                    let has_monitors = new_cfg.has_monitor_mappings();
                    if let Ok(mut guard) = config.write() {
                        *guard = new_cfg;
                    }
                    audio::sync_virtual_sinks(&vs_clone);
                    audio::sync_monitor_bus(has_monitors);
                    audio::sync_active_source_monitors(&monitors_clone, &vs_clone);
                    let _ = sync_tx.send(());
                }
                Err(err) => {
                    eprintln!("Warnung: Geänderte config.json ungültig (behalte alte Config): {err}");
                }
            }
        }
    });
}

fn spawn_pulse_monitor(sync_tx: Sender<()>, config: SharedConfig) {
    thread::spawn(move || {
        let mut routed_ids = HashSet::new();
        if let Ok(guard) = config.read() {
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
                        if line.contains("change")
                            && (line.contains("sink") || line.contains("source"))
                        {
                            let _ = sync_tx.send(());
                        }
                        if line.contains("change")
                            && line.contains("server")
                            && let Ok(guard) = config.read()
                        {
                            audio::reroute_dynamic_loopbacks_to_default(&guard.virtual_sinks);
                            audio::sync_active_source_monitors(
                                &guard.configured_source_monitors(),
                                &guard.virtual_sinks,
                            );
                        }
                        if line.contains("sink-input")
                            && (line.contains("new") || line.contains("change"))
                            && let Ok(guard) = config.read()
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

fn save_config_recorded(cfg: &Config, last_self_save: &SharedSaveStamp) {
    if let Ok(mut stamp) = last_self_save.lock() {
        *stamp = Some(Instant::now());
    }
    if let Err(err) = cfg.save() {
        eprintln!("Fehler beim Speichern von config.json: {err}");
    }
}

fn apply_solo_routing_reset(
    config: &SharedConfig,
    last_self_save: &SharedSaveStamp,
    target: &SoloTarget,
    label: &str,
    sync_tx: &Sender<()>,
) {
    match target {
        SoloTarget::VirtualSink(virtual_sink) => {
            let updated = {
                let Ok(mut guard) = config.write() else {
                    return;
                };
                if !guard.set_virtual_sink_outputs(virtual_sink, Vec::new()) {
                    return;
                }
                save_config_recorded(&guard, last_self_save);
                let vs = guard
                    .virtual_sinks
                    .iter()
                    .find(|v| v.name == *virtual_sink)
                    .cloned();
                let all_vs = guard.virtual_sinks.clone();
                (vs, all_vs)
            };

            if let (Some(vs), all_vs) = updated {
                audio::update_virtual_sink_routing(&vs, &all_vs);
            }
            osd::trigger_routing_applied(virtual_sink, label, &[]);
            let _ = sync_tx.send(());
        }
        SoloTarget::MonitorBus(bus_name) => {
            let updated = {
                let Ok(mut guard) = config.write() else {
                    return;
                };
                if !guard.set_monitor_sink(None) {
                    return;
                }
                save_config_recorded(&guard, last_self_save);
                (
                    guard.configured_source_monitors(),
                    guard.virtual_sinks.clone(),
                )
            };

            audio::sync_active_source_monitors(&updated.0, &updated.1);
            osd::trigger_routing_applied(bus_name, label, &[]);
            let _ = sync_tx.send(());
        }
    }
}

fn toggle_solo_routing(
    config: &SharedConfig,
    last_self_save: &SharedSaveStamp,
    target: &SoloTarget,
    label: &str,
    output_sink: &str,
    sync_tx: &Sender<()>,
) {
    #[allow(clippy::cast_possible_truncation)]
    let timeout_ms = ROUTING_PICK_TIMEOUT.as_millis() as u32;

    match target {
        SoloTarget::VirtualSink(virtual_sink) => {
            let updated = {
                let Ok(mut guard) = config.write() else {
                    return;
                };
                let Some(new_outputs) = guard.toggle_virtual_sink_output(virtual_sink, output_sink) else {
                    return;
                };
                save_config_recorded(&guard, last_self_save);
                let vs = guard
                    .virtual_sinks
                    .iter()
                    .find(|v| v.name == *virtual_sink)
                    .cloned();
                let all_vs = guard.virtual_sinks.clone();
                (vs, all_vs, new_outputs)
            };

            if let (Some(vs), all_vs, new_outputs) = updated {
                audio::update_virtual_sink_routing(&vs, &all_vs);
                osd::trigger_routing_pick(virtual_sink, label, &new_outputs, timeout_ms);
            }
            let _ = sync_tx.send(());
        }
        SoloTarget::MonitorBus(bus_name) => {
            let updated = {
                let Ok(mut guard) = config.write() else {
                    return;
                };
                let Some(new_outputs) = guard.toggle_monitor_sink(output_sink) else {
                    return;
                };
                save_config_recorded(&guard, last_self_save);
                (
                    guard.configured_source_monitors(),
                    guard.virtual_sinks.clone(),
                    new_outputs,
                )
            };

            audio::sync_active_source_monitors(&updated.0, &updated.1);
            osd::trigger_routing_pick(bus_name, label, &updated.2, timeout_ms);
            let _ = sync_tx.send(());
        }
    }
}

fn reset_all_virtual_sinks_to_default(
    config: &SharedConfig,
    last_self_save: &SharedSaveStamp,
    sync_tx: &Sender<()>,
) {
    let all_vs = {
        let Ok(mut guard) = config.write() else {
            return;
        };
        let changed = guard.reset_all_virtual_sink_outputs();
        if changed {
            save_config_recorded(&guard, last_self_save);
        }
        guard.virtual_sinks.clone()
    };

    audio::sync_virtual_sinks(&all_vs);
    osd::trigger_routing_applied("", "Alle Kanäle", &[]);
    let _ = sync_tx.send(());
}

fn spawn_routing_blink(
    conn: SharedMidiOut,
    routing: SharedRouting,
    sync_tx: Sender<()>,
    pick_id: u64,
    solo_cc: u8,
) {
    thread::spawn(move || {
        let mut on = true;
        loop {
            let still_active = {
                let Ok(mut guard) = routing.lock() else {
                    break;
                };
                match guard.active_pick.as_ref() {
                    Some(p) if p.id == pick_id => {
                        if Instant::now() >= p.expires_at {
                            guard.active_pick = None;
                            false
                        } else {
                            true
                        }
                    }
                    _ => break,
                }
            };

            if !still_active {
                let _ = sync_tx.send(());
                break;
            }

            if let Ok(mut midi_out) = conn.lock()
                && let Some(out) = midi_out.as_mut()
            {
                midi::apply_led_states(out, &[(solo_cc, on)]);
            }
            on = !on;
            thread::sleep(ROUTING_BLINK_INTERVAL);
        }
    });
}

fn handle_solo_button(
    id: u8,
    value: u8,
    config: &SharedConfig,
    last_self_save: &SharedSaveStamp,
    routing: &SharedRouting,
    conn: &SharedMidiOut,
    sync_tx: &Sender<()>,
) -> bool {
    let target_info = config.read().ok().and_then(|cfg| {
        let solo_target = cfg.solo_target_for_cc(id)?;
        let (target_name, label, outputs) = match &solo_target {
            SoloTarget::VirtualSink(name) => (
                name.clone(),
                cfg.virtual_sink_label(name).to_string(),
                cfg.virtual_sink_outputs(name),
            ),
            SoloTarget::MonitorBus(name) => (
                name.clone(),
                cfg.monitor_volume_label(name),
                cfg.primary_monitor_outputs(),
            ),
        };
        Some((solo_target, target_name, label, outputs))
    });

    let Some((solo_target, target_name, label, current_outputs)) = target_info else {
        return false;
    };

    if value > 0 {
        let press_id = {
            let Ok(mut state) = routing.lock() else {
                return true;
            };
            let pid = state.next_token();
            state.pressed_solo = Some(SoloPress {
                id: pid,
                cc: id,
                target: solo_target,
                label: label.clone(),
                long_press_handled: false,
            });
            pid
        };

        // Long press (>= 600ms) resets routing back to dynamic default (STD)
        let cfg_clone = Arc::clone(config);
        let save_clone = Arc::clone(last_self_save);
        let routing_clone = Arc::clone(routing);
        let sync_clone = sync_tx.clone();
        thread::spawn(move || {
            thread::sleep(SOLO_LONG_PRESS);
            let triggered = {
                let Ok(mut state) = routing_clone.lock() else {
                    return;
                };
                let result = if let Some(ref mut press) = state.pressed_solo
                    && press.id == press_id
                    && !press.long_press_handled
                {
                    press.long_press_handled = true;
                    Some((press.target.clone(), press.label.clone()))
                } else {
                    None
                };
                if result.is_some() {
                    state.active_pick = None;
                }
                result
            };

            if let Some((target, target_label)) = triggered {
                apply_solo_routing_reset(
                    &cfg_clone,
                    &save_clone,
                    &target,
                    &target_label,
                    &sync_clone,
                );
            }
        });
    } else {
        // Button released
        enum ReleaseAction {
            None,
            Finish,
            StartPick(u64),
        }

        let action = {
            let Ok(mut state) = routing.lock() else {
                return true;
            };
            let Some(press) = state.pressed_solo.take() else {
                return true;
            };
            if press.cc != id || press.long_press_handled {
                ReleaseAction::None
            } else if state
                .active_pick
                .as_ref()
                .is_some_and(|p| p.solo_cc == id && Instant::now() < p.expires_at)
            {
                state.active_pick = None;
                ReleaseAction::Finish
            } else {
                let pick_id = state.next_token();
                state.active_pick = Some(RoutingPick {
                    id: pick_id,
                    solo_cc: id,
                    target: press.target,
                    label: press.label,
                    expires_at: Instant::now() + ROUTING_PICK_TIMEOUT,
                });
                ReleaseAction::StartPick(pick_id)
            }
        };

        match action {
            ReleaseAction::None => {}
            ReleaseAction::Finish => {
                osd::trigger_routing_applied(&target_name, &label, &current_outputs);
                let _ = sync_tx.send(());
            }
            ReleaseAction::StartPick(pick_id) => {
                #[allow(clippy::cast_possible_truncation)]
                let timeout_ms = ROUTING_PICK_TIMEOUT.as_millis() as u32;
                osd::trigger_routing_pick(&target_name, &label, &current_outputs, timeout_ms);
                spawn_routing_blink(
                    Arc::clone(conn),
                    Arc::clone(routing),
                    sync_tx.clone(),
                    pick_id,
                    id,
                );
            }
        }
    }

    true
}

fn spawn_shell_command(cmd: String) {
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

fn volume_changed(last_vols: &mut HashMap<u8, i32>, id: u8, vol: i32) -> bool {
    if last_vols.get(&id) == Some(&vol) {
        return false;
    }
    last_vols.insert(id, vol);
    true
}

#[allow(clippy::too_many_arguments)]
fn handle_midi_cc(
    id: u8,
    value: u8,
    config: &SharedConfig,
    last_self_save: &SharedSaveStamp,
    routing: &SharedRouting,
    led_overrides: &SharedLedOverrides,
    conn: &SharedMidiOut,
    dbus_client: &DbusClient,
    last_vols: &mut HashMap<u8, i32>,
    sync_tx: &Sender<()>,
) {
    if handle_solo_button(id, value, config, last_self_save, routing, conn, sync_tx) {
        return;
    }

    let (mapping, label_for_vs, default_sink_ctx) = {
        let Ok(guard) = config.read() else {
            return;
        };
        let Some(m) = guard.mappings.get(&id).cloned() else {
            return;
        };
        let label = match &m {
            Mapping::VirtualSink { target, .. } | Mapping::MuteVirtualSink { target } => {
                Some(guard.virtual_sink_label(target).to_string())
            }
            _ => None,
        };
        let ctx = if matches!(&m, Mapping::Media { .. })
            && matches!(
                m.media_action(),
                Some(MediaAction::DefaultSink | MediaAction::DefaultSinkPrev)
            ) {
            Some((
                guard.virtual_sinks.clone(),
                guard.configured_hardware_sinks_ordered(),
            ))
        } else {
            None
        };
        (m, label, ctx)
    };

    match mapping {
        Mapping::Sink { target, .. } => {
            // If routing-pick mode is active, turning any hardware knob toggles that output on/off
            // and extends the 5s window instead of changing the hardware sink's volume.
            let picked = {
                let Ok(mut state) = routing.lock() else {
                    return;
                };
                let now = Instant::now();
                if state
                    .knob_cooldowns
                    .get(&id)
                    .is_some_and(|&until| now < until)
                {
                    return;
                }
                if let Some(pick) = state.active_pick.as_mut() {
                    if now < pick.expires_at {
                        pick.expires_at = now + ROUTING_PICK_TIMEOUT;
                        let cloned = pick.clone();
                        state
                            .knob_cooldowns
                            .insert(id, now + KNOB_PICK_COOLDOWN);
                        Some(cloned)
                    } else {
                        state.active_pick = None;
                        None
                    }
                } else {
                    None
                }
            };

            if let Some(pick) = picked {
                let cfg_clone = Arc::clone(config);
                let save_clone = Arc::clone(last_self_save);
                let sync_clone = sync_tx.clone();
                let target_clone = target.clone();
                thread::spawn(move || {
                    toggle_solo_routing(
                        &cfg_clone,
                        &save_clone,
                        &pick.target,
                        &pick.label,
                        &target_clone,
                        &sync_clone,
                    );
                });
                return;
            }

            let vol = midi_to_volume(value);
            if volume_changed(last_vols, id, vol) {
                audio::set_device_volume(false, &target, vol);
                osd::trigger_sink(&target, vol);
            }
        }
        Mapping::VirtualSink { target, .. } => {
            let vol = midi_to_volume(value);
            if volume_changed(last_vols, id, vol) {
                audio::set_device_volume(false, &target, vol);
                osd::trigger_virtual_sink(
                    &target,
                    label_for_vs.as_deref().unwrap_or(&target),
                    vol,
                );
            }
        }
        Mapping::Source { target, .. } => {
            let vol = midi_to_volume(value);
            if volume_changed(last_vols, id, vol) {
                audio::set_device_volume(true, &target, vol);
                osd::trigger_source(&target, vol);
            }
        }
        Mapping::MonitorVolume { target, label, .. } => {
            let vol = midi_to_volume(value);
            if volume_changed(last_vols, id, vol) {
                audio::set_device_volume(false, &target, vol);
                osd::trigger_virtual_sink(&target, label.as_deref().unwrap_or("Monitor"), vol);
            }
        }
        Mapping::MuteSink { target } if value > 0 => {
            audio::toggle_device_mute(false, &target);
            osd::trigger_sink(&target, -1);
            let _ = sync_tx.send(());
        }
        Mapping::MuteVirtualSink { target } if value > 0 => {
            audio::toggle_device_mute(false, &target);
            osd::trigger_virtual_sink(
                &target,
                label_for_vs.as_deref().unwrap_or(&target),
                -1,
            );
            let _ = sync_tx.send(());
        }
        Mapping::MuteSource { target } if value > 0 => {
            audio::toggle_device_mute(true, &target);
            let muted = audio::is_device_muted(true, &target);
            osd::trigger_source_mute(&target, muted);
            let _ = sync_tx.send(());
        }
        Mapping::MonitorSource {
            target,
            monitor_sink,
            label,
        } if value > 0 => {
            let virtual_sinks = config
                .read()
                .map(|g| g.virtual_sinks.clone())
                .unwrap_or_default();
            let active =
                audio::toggle_source_monitor(&target, monitor_sink.as_deref(), &virtual_sinks);
            if !led_overrides.is_overridden(id)
                && let Ok(mut guard) = conn.lock()
                && let Some(out) = guard.as_mut()
            {
                midi::set_led(out, id, midi::monitor_led_state(id, active));
            }
            osd::trigger_source_monitor(
                &target,
                label.as_deref().unwrap_or(""),
                monitor_sink.as_deref(),
                active,
            );
            let _ = sync_tx.send(());
        }
        Mapping::Media { .. } if value > 0 => {
            if let Some(action) = mapping.media_action() {
                match action {
                    MediaAction::DefaultSink | MediaAction::DefaultSinkPrev => {
                        if let Some((vs_list, hw_order)) = default_sink_ctx {
                            audio::switch_default_sink(
                                &vs_list,
                                &hw_order,
                                action == MediaAction::DefaultSink,
                            );
                        }
                        osd::trigger_default_sink();
                    }
                    MediaAction::ResetVirtualSinks => {
                        let cfg_clone = Arc::clone(config);
                        let save_clone = Arc::clone(last_self_save);
                        let sync_clone = sync_tx.clone();
                        thread::spawn(move || {
                            reset_all_virtual_sinks_to_default(&cfg_clone, &save_clone, &sync_clone);
                        });
                    }
                    MediaAction::ToggleUpmix => {
                        let cfg_clone = Arc::clone(config);
                        let sync_clone = sync_tx.clone();
                        let conn_clone = Arc::clone(conn);
                        let overrides_clone = Arc::clone(led_overrides);
                        thread::spawn(move || {
                            static PREV_UPMIX_SINK: OnceLock<Mutex<Option<String>>> =
                                OnceLock::new();
                            let prev_lock = PREV_UPMIX_SINK.get_or_init(|| Mutex::new(None));
                            let virtual_sinks = cfg_clone
                                .read()
                                .map(|g| g.virtual_sinks.clone())
                                .unwrap_or_default();

                            let (active, target_sink) = {
                                let mut prev_guard = prev_lock
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                audio::toggle_upmix(&virtual_sinks, &mut prev_guard)
                            };

                            let label = if active {
                                "5.1 Upmix".to_string()
                            } else {
                                cfg_clone
                                    .read()
                                    .ok()
                                    .and_then(|g| {
                                        g.mappings.values().find_map(|m| match m {
                                            Mapping::Sink { target, label }
                                                if target == &target_sink =>
                                            {
                                                label.clone()
                                            }
                                            _ => None,
                                        })
                                    })
                                    .unwrap_or_default()
                            };

                            if !overrides_clone.is_overridden(id)
                                && let Ok(mut guard) = conn_clone.lock()
                                && let Some(out) = guard.as_mut()
                            {
                                midi::set_led(out, id, active);
                            }
                            osd::trigger_upmix_toggle(active, &target_sink, &label);
                            let _ = sync_clone.send(());
                        });
                    }
                    _ => dbus_client.send_mpris_action(action),
                }
            }
        }
        Mapping::Command {
            target,
            release_target,
            label,
        } => {
            if value > 0 {
                if !target.trim().is_empty() {
                    spawn_shell_command(target);
                }
                if release_target
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                    && !led_overrides.is_overridden(id)
                    && let Ok(mut guard) = conn.lock()
                    && let Some(out) = guard.as_mut()
                {
                    midi::set_led(out, id, true);
                }
                if let Some(lbl) = label
                    && !lbl.trim().is_empty()
                {
                    osd::trigger_command(lbl.trim());
                }
            } else if let Some(rel) = release_target
                && !rel.trim().is_empty()
            {
                spawn_shell_command(rel);
                if !led_overrides.is_overridden(id) {
                    let is_static = config.read().ok().is_some_and(|cfg| cfg.is_static_led(id));
                    if let Ok(mut guard) = conn.lock()
                        && let Some(out) = guard.as_mut()
                    {
                        midi::set_led(out, id, is_static);
                    }
                }
            }
        }
        _ => {}
    }
}

fn print_main_help() {
    println!(
        "\
MidiKontrol-Rust v{}

Verwendung:
  midikontrol-rust                     Daemon starten (Standard)
  midikontrol-rust led <BEFEHL> ...    Externe LED-Steuerung (CLI-Client)
  midikontrol-rust --version           Version anzeigen
  midikontrol-rust --help              Diese Hilfe anzeigen

Für LED-Beispiele: midikontrol-rust led --help",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(first) = args.first().map(String::as_str) {
        return match first {
            "led" => led_api::run_led_cli(&args[1..]),
            "-h" | "--help" | "help" => {
                print_main_help();
                Ok(())
            }
            "-V" | "--version" => {
                println!("midikontrol-rust {}", env!("CARGO_PKG_VERSION"));
                Ok(())
            }
            other => Err(format!(
                "Unbekannter Befehl '{other}'. Nutze 'midikontrol-rust --help'."
            )
            .into()),
        };
    }

    println!("Starte MidiKontrol-Rust v{}...", env!("CARGO_PKG_VERSION"));
    osd::ensure_trigger_file();

    let initial_config = Config::load()?;
    println!(
        "Synchronisiere {} virtuelle Sinks...",
        initial_config.virtual_sinks.len()
    );
    audio::sync_virtual_sinks(&initial_config.virtual_sinks);
    audio::sync_monitor_bus(initial_config.has_monitor_mappings());

    let config: SharedConfig = Arc::new(RwLock::new(initial_config));
    let routing: SharedRouting = Arc::new(Mutex::new(RoutingState::default()));
    let led_overrides: SharedLedOverrides = Arc::new(LedOverrides::new());
    let last_self_save: SharedSaveStamp = Arc::new(Mutex::new(None));

    let dbus_client = match DbusClient::new() {
        Ok(client) => Arc::new(client),
        Err(e) => {
            eprintln!("Warnung: Konnte Session D-Bus nicht verbinden: {e}");
            return Err(Box::new(e));
        }
    };

    let shared_conn: SharedMidiOut = Arc::new(Mutex::new(None));
    let sync_tx = spawn_led_sync_worker(
        Arc::clone(&shared_conn),
        Arc::clone(&config),
        Arc::clone(&led_overrides),
    );
    let (reconnect_tx, reconnect_rx) = mpsc::channel::<ReconnectReason>();

    let (mut conn_in, conn_out) = establish_midi_connections(
        &config,
        &last_self_save,
        &routing,
        &led_overrides,
        &shared_conn,
        &dbus_client,
        &sync_tx,
    );
    if let Ok(mut guard) = shared_conn.lock() {
        *guard = Some(conn_out);
    }

    // Initial LED animation and sync
    sync_leds_after_connect(&shared_conn, &config, &led_overrides, true);

    led_api::spawn_api_server(
        Arc::clone(&led_overrides),
        Arc::clone(&shared_conn),
        Arc::clone(&config),
        sync_tx.clone(),
    );
    spawn_blink_monitor(
        Arc::clone(&shared_conn),
        Arc::clone(&config),
        Arc::clone(&routing),
        Arc::clone(&led_overrides),
    );
    spawn_sleep_monitor(Arc::clone(&config), reconnect_tx);
    spawn_pulse_monitor(sync_tx.clone(), Arc::clone(&config));
    spawn_config_watcher(
        Arc::clone(&config),
        sync_tx.clone(),
        Arc::clone(&last_self_save),
    );

    println!("System aktiv. Monitoring läuft...");
    loop {
        let reason = match reconnect_rx.recv_timeout(MIDI_HEALTH_CHECK_INTERVAL) {
            Ok(reason) => Some(reason),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if midi::check_alsa_seq_connected() == Some(false) {
                    Some(ReconnectReason::Disconnected)
                } else {
                    None
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => None,
        };

        let Some(reason) = reason else {
            continue;
        };

        match reason {
            ReconnectReason::Wakeup => {
                println!("Baue MIDI-Verbindung nach Standby neu auf...");
            }
            ReconnectReason::Disconnected => {
                eprintln!(
                    "Warnung: MIDI-Verbindung zu nanoKONTROL2 verloren (USB-Reset/Disconnect). Verbinde neu..."
                );
            }
        }

        // Tear down stale ALSA sequencer clients before establishing fresh connections
        drop(conn_in);
        if let Ok(mut guard) = shared_conn.lock() {
            *guard = None;
        }

        while reconnect_rx.try_recv().is_ok() {}

        let (new_in, new_out) = establish_midi_connections(
            &config,
            &last_self_save,
            &routing,
            &led_overrides,
            &shared_conn,
            &dbus_client,
            &sync_tx,
        );
        conn_in = new_in;
        if let Ok(mut guard) = shared_conn.lock() {
            *guard = Some(new_out);
        }

        sync_leds_after_connect(
            &shared_conn,
            &config,
            &led_overrides,
            reason == ReconnectReason::Wakeup,
        );
        println!("MIDI-Verbindung zu nanoKONTROL2 wiederhergestellt.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_volume_changed_deduplication() {
        let mut cache = HashMap::new();
        assert!(volume_changed(&mut cache, 16, 50));
        assert!(!volume_changed(&mut cache, 16, 50));
        assert!(volume_changed(&mut cache, 16, 51));
        assert!(volume_changed(&mut cache, 17, 50));
    }
}
