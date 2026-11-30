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
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use midir::{MidiInput, MidiInputPort, MidiOutput, MidiOutputConnection, MidiOutputPort};
use zbus::blocking::Connection;

use config::{Config, Mapping, MediaAction};
use dbus::{DbusClient, LoginManagerProxyBlocking};
use midi::{CC_STATUS_BYTE, midi_to_volume};

const RECONNECT_DELAY: Duration = Duration::from_secs(2);
const LED_SYNC_DEBOUNCE: Duration = Duration::from_millis(100);
const BLINK_INTERVAL: Duration = Duration::from_millis(500);
const WAKEUP_SYNC_DELAY: Duration = Duration::from_secs(2);

type SharedMidiOut = Arc<Mutex<MidiOutputConnection>>;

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
fn spawn_led_sync_worker(conn: SharedMidiOut, config: Arc<Config>) -> Sender<()> {
    let (tx, rx): (Sender<()>, Receiver<()>) = mpsc::channel();
    thread::spawn(move || {
        while rx.recv().is_ok() {
            thread::sleep(LED_SYNC_DEBOUNCE);
            while rx.try_recv().is_ok() {}

            let states = midi::collect_led_states(&config);
            if let Ok(mut guard) = conn.lock() {
                midi::apply_led_states(&mut guard, &states);
            }
        }
    });
    tx
}

fn spawn_sleep_monitor(conn: SharedMidiOut, config: Arc<Config>) {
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
                audio::sync_virtual_sinks(&config.virtual_sinks);
                let states = midi::collect_led_states(&config);
                if let Ok(mut guard) = conn.lock() {
                    midi::flash_all_leds(&mut guard);
                    midi::apply_led_states(&mut guard, &states);
                }
            }
        }
    });
}

fn spawn_blink_monitor(conn: SharedMidiOut, config: &Config) {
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

            updates.clear();
            for (target, led_id, is_static) in &targets {
                let on = if audio::is_virtual_sink_emitting_audio(&inputs, &sink_ids, target) {
                    toggle
                } else {
                    *is_static
                };
                updates.push((*led_id, on));
            }

            if let Ok(mut guard) = conn.lock() {
                midi::apply_led_states(&mut guard, &updates);
            }

            thread::sleep(BLINK_INTERVAL);
        }
    });
}

fn spawn_pulse_monitor(sync_tx: Sender<()>, config: Arc<Config>) {
    thread::spawn(move || {
        let mut routed_ids = HashSet::new();
        audio::auto_route_apps(&config.virtual_sinks, &mut routed_ids);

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
                        if line.contains("change") && line.contains("server") {
                            audio::reroute_dynamic_loopbacks_to_default(&config.virtual_sinks);
                        }
                        if config.has_auto_route_apps()
                            && line.contains("sink-input")
                            && (line.contains("new") || line.contains("change"))
                        {
                            audio::auto_route_apps(&config.virtual_sinks, &mut routed_ids);
                        }
                    }
                }
                let _ = child.wait();
            }
            thread::sleep(RECONNECT_DELAY);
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

fn handle_midi_cc(
    id: u8,
    value: u8,
    config: &Config,
    dbus_client: &DbusClient,
    last_vols: &mut HashMap<u8, i32>,
    sync_tx: &Sender<()>,
) {
    let Some(mapping) = config.mappings.get(&id) else {
        return;
    };

    match mapping {
        Mapping::Sink { target } => {
            let vol = midi_to_volume(value);
            if volume_changed(last_vols, id, vol) {
                audio::set_device_volume(false, target, vol);
                osd::trigger_sink(target, vol);
            }
        }
        Mapping::VirtualSink { target, .. } => {
            let vol = midi_to_volume(value);
            if volume_changed(last_vols, id, vol) {
                audio::set_device_volume(false, target, vol);
                osd::trigger_virtual_sink(target, config.virtual_sink_label(target), vol);
            }
        }
        Mapping::Source { target } => {
            let vol = midi_to_volume(value);
            if volume_changed(last_vols, id, vol) {
                audio::set_device_volume(true, target, vol);
                osd::trigger_source(target, vol);
            }
        }
        Mapping::MuteSink { target } if value > 0 => {
            audio::toggle_device_mute(false, target);
            osd::trigger_sink(target, -1);
            let _ = sync_tx.send(());
        }
        Mapping::MuteVirtualSink { target } if value > 0 => {
            audio::toggle_device_mute(false, target);
            osd::trigger_virtual_sink(target, config.virtual_sink_label(target), -1);
            let _ = sync_tx.send(());
        }
        Mapping::MuteSource { target } if value > 0 => {
            audio::toggle_device_mute(true, target);
            let _ = sync_tx.send(());
        }
        Mapping::Media { .. } if value > 0 => {
            if let Some(action) = mapping.media_action() {
                if action == MediaAction::DefaultSink {
                    audio::switch_next_default_sink(&config.virtual_sinks);
                    osd::trigger_default_sink();
                } else {
                    dbus_client.send_mpris_action(action);
                }
            }
        }
        _ => {}
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    println!("Starte MidiKontrol-Rust v{}...", env!("CARGO_PKG_VERSION"));
    osd::ensure_trigger_file();

    let config = Arc::new(Config::load()?);

    println!(
        "Synchronisiere {} virtuelle Sinks...",
        config.virtual_sinks.len()
    );
    audio::sync_virtual_sinks(&config.virtual_sinks);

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
    {
        let states = midi::collect_led_states(&config);
        if let Ok(mut guard) = shared_conn.lock() {
            midi::flash_all_leds(&mut guard);
            midi::apply_led_states(&mut guard, &states);
        }
    }

    let sync_tx = spawn_led_sync_worker(Arc::clone(&shared_conn), Arc::clone(&config));
    spawn_sleep_monitor(Arc::clone(&shared_conn), Arc::clone(&config));
    spawn_blink_monitor(Arc::clone(&shared_conn), &config);
    spawn_pulse_monitor(sync_tx.clone(), Arc::clone(&config));

    let mut last_vols = HashMap::<u8, i32>::new();
    let loop_config = Arc::clone(&config);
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
