mod audio;
mod config;
mod dbus;
mod led_api;
mod midi;
mod midi_dispatch;
mod osd;
mod routing;
mod slider;
mod state;
mod workers;

use std::error::Error;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, RwLock};

use config::Config;
use dbus::DbusClient;
use led_api::{LedOverrides, SharedLedOverrides};
use midi::SharedMidiOut;
use routing::{RoutingState, SharedRouting};
use slider::SliderDispatcher;
use state::{AppContext, ReconnectReason, SharedConfig, SharedSaveStamp};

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

fn handle_cli_args(args: &[String]) -> Option<Result<(), Box<dyn Error>>> {
    let first = args.first().map(String::as_str)?;
    Some(match first {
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
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(result) = handle_cli_args(&args) {
        return result;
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
    let midi_out: SharedMidiOut = Arc::new(Mutex::new(None));

    let dbus = match DbusClient::new() {
        Ok(client) => Arc::new(client),
        Err(e) => {
            eprintln!("Warnung: Konnte Session D-Bus nicht verbinden: {e}");
            return Err(Box::new(e));
        }
    };

    let sync_tx = workers::spawn_led_sync_worker(
        Arc::clone(&midi_out),
        Arc::clone(&config),
        Arc::clone(&led_overrides),
    );
    let ctx = AppContext {
        config,
        last_self_save,
        routing,
        led_overrides,
        midi_out,
        dbus,
        sync_tx,
        slider: Arc::new(SliderDispatcher::new()),
    };

    let (reconnect_tx, reconnect_rx) = mpsc::channel::<ReconnectReason>();

    let (mut conn_in, conn_out) = workers::establish_midi_connections(&ctx);
    if let Ok(mut guard) = ctx.midi_out.lock() {
        *guard = Some(conn_out);
    }

    // Initial LED animation and sync
    ctx.sync_leds_after_connect(true);

    led_api::spawn_api_server(
        Arc::clone(&ctx.led_overrides),
        Arc::clone(&ctx.midi_out),
        Arc::clone(&ctx.config),
        ctx.sync_tx.clone(),
    );
    workers::spawn_blink_monitor(ctx.clone());
    workers::spawn_sleep_monitor(Arc::clone(&ctx.config), reconnect_tx);
    workers::spawn_pulse_monitor(ctx.clone());
    workers::spawn_config_watcher(ctx.clone());

    println!("System aktiv. Monitoring läuft...");
    loop {
        let reason = match reconnect_rx.recv_timeout(workers::MIDI_HEALTH_CHECK_INTERVAL) {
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
        if let Ok(mut guard) = ctx.midi_out.lock() {
            *guard = None;
        }

        while reconnect_rx.try_recv().is_ok() {}

        let (new_in, new_out) = workers::establish_midi_connections(&ctx);
        conn_in = new_in;
        if let Ok(mut guard) = ctx.midi_out.lock() {
            *guard = Some(new_out);
        }

        ctx.sync_leds_after_connect(reason == ReconnectReason::Wakeup);
        println!("MIDI-Verbindung zu nanoKONTROL2 wiederhergestellt.");
    }
}
