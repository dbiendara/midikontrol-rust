mod audio;
mod config;
mod dbus;
mod midi;
mod osd;

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use midir::{MidiInput, MidiInputPort, MidiOutput, MidiOutputConnection, MidiOutputPort};
use zbus::blocking::Connection;

use config::{Config, Mapping, MediaAction};
use dbus::{DbusClient, LoginManagerProxyBlocking};
use midi::{CC_STATUS_BYTE, midi_to_volume};

const RECONNECT_DELAY: Duration = Duration::from_secs(2);
const LED_SYNC_DEBOUNCE: Duration = Duration::from_millis(100);
const BLINK_INTERVAL: Duration = Duration::from_millis(500);
const WAKEUP_SYNC_DELAY: Duration = Duration::from_secs(2);
const ROUTING_PICK_TIMEOUT: Duration = Duration::from_secs(5);
const SOLO_LONG_PRESS: Duration = Duration::from_millis(600);
const KNOB_PICK_COOLDOWN: Duration = Duration::from_millis(500);
const ROUTING_BLINK_INTERVAL: Duration = Duration::from_millis(140);

type SharedMidiOut = Arc<Mutex<MidiOutputConnection>>;
type SharedConfig = Arc<RwLock<Config>>;
type SharedRouting = Arc<Mutex<RoutingState>>;

#[derive(Debug, Clone)]
struct RoutingPick {
    id: u64,
    solo_cc: u8,
    virtual_sink: String,
    label: String,
    expires_at: Instant,
}

#[derive(Debug)]
struct SoloPress {
    id: u64,
    cc: u8,
    virtual_sink: String,
    label: String,
    long_press_handled: bool,
}

#[derive(Default)]
struct RoutingState {
    next_id: u64,
    pressed_solo: Option<SoloPress>,
    active_pick: Option<RoutingPick>,
    knob_cooldown: Option<(u8, Instant)>,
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
    loop {
        let mut midi_in = match MidiInput::new("Midicontrol-In") {
            Ok(m) => m,
            Err(e) => {
                eprintln!("Fehler beim Initialisieren von MidiInput: {e}. Warte...");
                thread::sleep(RECONNECT_DELAY);
                continue;
            }
        };

        let midi_out = match MidiOutput::new("Midicontrol-Out") {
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

        println!("Warte auf nanoKONTROL2 Controller...");
        thread::sleep(RECONNECT_DELAY);
    }
}

/// Coalesces bursts of LED sync requests (e.g. from `pactl subscribe` or mute buttons)
/// and queries `pactl` outside the MIDI output mutex.
fn spawn_led_sync_worker(conn: SharedMidiOut, config: SharedConfig) -> Sender<()> {
    let (tx, rx): (Sender<()>, Receiver<()>) = mpsc::channel();
    thread::spawn(move || {
        while rx.recv().is_ok() {
            thread::sleep(LED_SYNC_DEBOUNCE);
            while rx.try_recv().is_ok() {}

            let cfg_snapshot = match config.read() {
                Ok(guard) => guard.clone(),
                Err(_) => continue,
            };
            let states = midi::collect_led_states(&cfg_snapshot);
            if let Ok(mut guard) = conn.lock() {
                midi::apply_led_states(&mut guard, &states);
            }
        }
    });
    tx
}

fn spawn_sleep_monitor(conn: SharedMidiOut, config: SharedConfig) {
    thread::spawn(move || {
        let Ok(system_bus) = Connection::system() else {
            return;
        };
        let Ok(proxy) = LoginManagerProxyBlocking::new(&system_bus) else {
            return;
        };
        let Ok(signals) = proxy.receive_prepare_for_sleep() else {
            return;
        };

        for signal in signals {
            if let Ok(args) = signal.args()
                && !args.sleep
            {
                thread::sleep(WAKEUP_SYNC_DELAY);
                let cfg_snapshot = match config.read() {
                    Ok(guard) => guard.clone(),
                    Err(_) => continue,
                };
                audio::sync_virtual_sinks(&cfg_snapshot.virtual_sinks);
                let states = midi::collect_led_states(&cfg_snapshot);
                if let Ok(mut guard) = conn.lock() {
                    midi::flash_all_leds(&mut guard);
                    midi::apply_led_states(&mut guard, &states);
                }
            }
        }
    });
}

fn spawn_blink_monitor(conn: SharedMidiOut, config: &Config, routing: SharedRouting) {
    if !config.enable_blinking || !config.has_blink_mappings() {
        return;
    }

    let targets: Vec<(String, u8, bool)> = config
        .mappings
        .values()
        .filter_map(|mapping| match mapping {
            Mapping::VirtualSink {
                target,
                blink_led: Some(led_id),
            } => Some((target.clone(), *led_id, config.is_static_led(*led_id))),
            _ => None,
        })
        .collect();

    thread::spawn(move || {
        let mut toggle = false;
        let mut updates = Vec::with_capacity(targets.len());

        loop {
            toggle = !toggle;
            // Fetch sink-inputs and sink IDs once per tick outside the MIDI output mutex
            let inputs = audio::get_sink_inputs();
            let sink_ids = audio::get_sink_id_map();
            let active_pick_led = routing.lock().ok().and_then(|r| r.active_pick_led());

            updates.clear();
            for (target, led_id, is_static) in &targets {
                if active_pick_led == Some(*led_id) {
                    continue;
                }
                let on = if audio::is_virtual_sink_emitting_audio(&inputs, &sink_ids, target) {
                    toggle
                } else {
                    *is_static
                };
                updates.push((*led_id, on));
            }

            if !updates.is_empty()
                && let Ok(mut guard) = conn.lock()
            {
                midi::apply_led_states(&mut guard, &updates);
            }

            thread::sleep(BLINK_INTERVAL);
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

fn apply_virtual_sink_routing(
    config: &SharedConfig,
    virtual_sink: &str,
    label: &str,
    outputs: Vec<String>,
    sync_tx: &Sender<()>,
) {
    let route_target = outputs.first().cloned();
    let updated = {
        let Ok(mut guard) = config.write() else {
            return;
        };
        if !guard.set_virtual_sink_outputs(virtual_sink, outputs) {
            return;
        }
        if let Err(err) = guard.save() {
            eprintln!("Fehler beim Speichern von config.json: {err}");
        }
        let vs = guard
            .virtual_sinks
            .iter()
            .find(|v| v.name == virtual_sink)
            .cloned();
        let all_vs = guard.virtual_sinks.clone();
        (vs, all_vs)
    };

    if let (Some(vs), all_vs) = updated {
        audio::update_virtual_sink_routing(&vs, &all_vs);
    }
    osd::trigger_routing_applied(virtual_sink, label, route_target.as_deref());
    let _ = sync_tx.send(());
}

fn reset_all_virtual_sinks_to_default(config: &SharedConfig, sync_tx: &Sender<()>) {
    let all_vs = {
        let Ok(mut guard) = config.write() else {
            return;
        };
        let changed = guard.reset_all_virtual_sink_outputs();
        if changed && let Err(err) = guard.save() {
            eprintln!("Fehler beim Speichern von config.json: {err}");
        }
        guard.virtual_sinks.clone()
    };

    audio::sync_virtual_sinks(&all_vs);
    osd::trigger_routing_applied("", "Alle Kanäle", None);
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

            if let Ok(mut midi_out) = conn.lock() {
                midi::apply_led_states(&mut midi_out, &[(solo_cc, on)]);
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
    routing: &SharedRouting,
    conn: &SharedMidiOut,
    sync_tx: &Sender<()>,
) -> bool {
    let target_info = config.read().ok().and_then(|cfg| {
        cfg.virtual_sink_for_solo_cc(id)
            .map(|name| (name.to_string(), cfg.virtual_sink_label(name).to_string()))
    });

    let Some((virtual_sink, label)) = target_info else {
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
                virtual_sink: virtual_sink.clone(),
                label: label.clone(),
                long_press_handled: false,
            });
            pid
        };

        // Long press (>= 600ms) resets the virtual sink back to dynamic default routing (STD)
        let cfg_clone = Arc::clone(config);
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
                    Some((press.virtual_sink.clone(), press.label.clone()))
                } else {
                    None
                };
                if result.is_some() {
                    state.active_pick = None;
                }
                result
            };

            if let Some((vs_name, vs_label)) = triggered {
                apply_virtual_sink_routing(&cfg_clone, &vs_name, &vs_label, Vec::new(), &sync_clone);
            }
        });
    } else {
        // Button released
        enum ReleaseAction {
            None,
            Cancel,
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
                ReleaseAction::Cancel
            } else {
                let pick_id = state.next_token();
                state.active_pick = Some(RoutingPick {
                    id: pick_id,
                    solo_cc: id,
                    virtual_sink: press.virtual_sink,
                    label: press.label,
                    expires_at: Instant::now() + ROUTING_PICK_TIMEOUT,
                });
                ReleaseAction::StartPick(pick_id)
            }
        };

        match action {
            ReleaseAction::None => {}
            ReleaseAction::Cancel => {
                osd::trigger_routing_cancelled();
                let _ = sync_tx.send(());
            }
            ReleaseAction::StartPick(pick_id) => {
                #[allow(clippy::cast_possible_truncation)]
                let timeout_ms = ROUTING_PICK_TIMEOUT.as_millis() as u32;
                osd::trigger_routing_pick(&virtual_sink, &label, timeout_ms);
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
    routing: &SharedRouting,
    conn: &SharedMidiOut,
    dbus_client: &DbusClient,
    last_vols: &mut HashMap<u8, i32>,
    sync_tx: &Sender<()>,
) {
    if handle_solo_button(id, value, config, routing, conn, sync_tx) {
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
            // If routing-pick mode is active, turning any hardware knob assigns that output
            // instead of changing the hardware sink's volume.
            let picked = {
                let Ok(mut state) = routing.lock() else {
                    return;
                };
                if let Some(pick) = state.active_pick.as_ref() {
                    if Instant::now() < pick.expires_at {
                        let picked = state.active_pick.take();
                        state.knob_cooldown = Some((id, Instant::now() + KNOB_PICK_COOLDOWN));
                        picked
                    } else {
                        state.active_pick = None;
                        None
                    }
                } else {
                    if let Some((cd_id, until)) = state.knob_cooldown
                        && cd_id == id
                        && Instant::now() < until
                    {
                        return;
                    }
                    None
                }
            };

            if let Some(pick) = picked {
                let cfg_clone = Arc::clone(config);
                let sync_clone = sync_tx.clone();
                let target_clone = target.clone();
                thread::spawn(move || {
                    apply_virtual_sink_routing(
                        &cfg_clone,
                        &pick.virtual_sink,
                        &pick.label,
                        vec![target_clone],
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
                        let sync_clone = sync_tx.clone();
                        thread::spawn(move || {
                            reset_all_virtual_sinks_to_default(&cfg_clone, &sync_clone);
                        });
                    }
                    _ => dbus_client.send_mpris_action(action),
                }
            }
        }
        _ => {}
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    println!("Starte MidiKontrol-Rust v{}...", env!("CARGO_PKG_VERSION"));
    osd::ensure_trigger_file();

    let initial_config = Config::load()?;
    println!(
        "Synchronisiere {} virtuelle Sinks...",
        initial_config.virtual_sinks.len()
    );
    audio::sync_virtual_sinks(&initial_config.virtual_sinks);

    let config: SharedConfig = Arc::new(RwLock::new(initial_config));
    let routing: SharedRouting = Arc::new(Mutex::new(RoutingState::default()));

    let dbus_client = match DbusClient::new() {
        Ok(client) => Arc::new(client),
        Err(e) => {
            eprintln!("Warnung: Konnte Session D-Bus nicht verbinden: {e}");
            return Err(Box::new(e));
        }
    };

    let (midi_in, midi_out, in_port, out_port) = connect_nanokontrol();
    let conn_out = midi_out.connect(&out_port, "midicontrol-leds")?;
    let shared_conn = Arc::new(Mutex::new(conn_out));

    // Initial LED animation and sync
    if let Ok(cfg_guard) = config.read() {
        let states = midi::collect_led_states(&cfg_guard);
        if let Ok(mut guard) = shared_conn.lock() {
            midi::flash_all_leds(&mut guard);
            midi::apply_led_states(&mut guard, &states);
        }
        spawn_blink_monitor(Arc::clone(&shared_conn), &cfg_guard, Arc::clone(&routing));
    }

    let sync_tx = spawn_led_sync_worker(Arc::clone(&shared_conn), Arc::clone(&config));
    spawn_sleep_monitor(Arc::clone(&shared_conn), Arc::clone(&config));
    spawn_pulse_monitor(sync_tx.clone(), Arc::clone(&config));

    let mut last_vols = HashMap::<u8, i32>::new();
    let loop_config = Arc::clone(&config);
    let loop_routing = Arc::clone(&routing);
    let loop_conn = Arc::clone(&shared_conn);
    let loop_dbus = Arc::clone(&dbus_client);

    let _conn_in = midi_in.connect(
        &in_port,
        "midicontrol-input",
        move |_, message, ()| {
            if message.len() < 3 || message[0] != CC_STATUS_BYTE {
                return;
            }
            handle_midi_cc(
                message[1],
                message[2],
                &loop_config,
                &loop_routing,
                &loop_conn,
                &loop_dbus,
                &mut last_vols,
                &sync_tx,
            );
        },
        (),
    )?;

    println!("System aktiv. Monitoring läuft...");
    loop {
        thread::park();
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
