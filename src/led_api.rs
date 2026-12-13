use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::midi::{self, SharedMidiOut};

pub const DEFAULT_BLINK_INTERVAL_MS: u64 = 250;
pub const MIN_BLINK_INTERVAL_MS: u64 = 40;
pub const MAX_BLINK_INTERVAL_MS: u64 = 10_000;
const SOCKET_IO_TIMEOUT: Duration = Duration::from_secs(2);

type SharedConfig = Arc<RwLock<Config>>;

#[must_use]
pub fn socket_path_in(base: &str) -> PathBuf {
    PathBuf::from(base).join("midikontrol").join("control.sock")
}

#[must_use]
pub fn socket_path() -> PathBuf {
    let base = env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/tmp".to_string());
    socket_path_in(&base)
}

fn validate_led_cc(cc: u8) -> Result<u8, String> {
    if midi::NANO_LEDS.contains(&cc) {
        Ok(cc)
    } else {
        Err(format!(
            "CC {cc} hat auf dem nanoKONTROL2 keine steuerbare LED."
        ))
    }
}

/// Resolve a button name (e.g. `"rec"`, `"play"`, `"s1"`, `"m4"`, `"r8"`) or numeric CC ID
/// to a valid nanoKONTROL2 LED CC ID.
pub fn parse_led_id(input: &str) -> Result<u8, String> {
    let normalized = input.trim().to_ascii_lowercase();
    let cc = if let Ok(num) = normalized.parse::<u8>() {
        num
    } else {
        match normalized.as_str() {
            "play" => 41,
            "stop" => 42,
            "prev" | "rew" | "rewind" => 43,
            "next" | "ff" | "fastforward" => 44,
            "rec" | "record" => 45,
            "cycle" => 46,
            "track_prev" | "track-prev" | "track<" | "tprev" => 58,
            "track_next" | "track-next" | "track>" | "tnext" => 59,
            _ => parse_channel_button(&normalized).ok_or_else(|| {
                format!(
                    "Unbekannte LED '{input}'. Nutze CC-ID oder Namen wie rec, play, stop, s1-s8, m1-m8, r1-r8."
                )
            })?,
        }
    };

    validate_led_cc(cc)
}

fn parse_channel_button(s: &str) -> Option<u8> {
    let (base, rest) = if let Some(r) = s.strip_prefix("solo") {
        (32u8, r)
    } else if let Some(r) = s.strip_prefix("mute") {
        (48u8, r)
    } else if let Some(r) = s.strip_prefix("rec") {
        (64u8, r)
    } else if let Some(r) = s.strip_prefix('s') {
        (32u8, r)
    } else if let Some(r) = s.strip_prefix('m') {
        (48u8, r)
    } else {
        let r = s.strip_prefix('r')?;
        (64u8, r)
    };

    let ch: u8 = rest.parse().ok()?;
    if (1..=8).contains(&ch) {
        Some(base + (ch - 1))
    } else {
        None
    }
}

#[must_use]
pub fn led_name(cc: u8) -> String {
    match cc {
        32..=39 => format!("s{}", cc - 31),
        48..=55 => format!("m{}", cc - 47),
        64..=71 => format!("r{}", cc - 63),
        41 => "play".to_string(),
        42 => "stop".to_string(),
        43 => "prev".to_string(),
        44 => "next".to_string(),
        45 => "rec".to_string(),
        46 => "cycle".to_string(),
        58 => "track_prev".to_string(),
        59 => "track_next".to_string(),
        _ => cc.to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LedMode {
    On,
    Off,
    Blink,
}

impl LedMode {
    fn from_cli_str(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "on" => Some(Self::On),
            "off" => Some(Self::Off),
            "blink" => Some(Self::Blink),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum LedTarget {
    Id(u8),
    Name(String),
}

impl LedTarget {
    pub fn resolve(&self) -> Result<u8, String> {
        match self {
            Self::Id(cc) => validate_led_cc(*cc),
            Self::Name(name) => parse_led_id(name),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ApiRequest {
    Set {
        led: LedTarget,
        mode: LedMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interval_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ttl_ms: Option<u64>,
    },
    Clear {
        led: LedTarget,
    },
    ClearAll,
    Status,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OverrideStatusEntry {
    pub led: u8,
    pub name: String,
    pub mode: LedMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_ms: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ApiResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overrides: Option<Vec<OverrideStatusEntry>>,
}

impl ApiResponse {
    fn ok() -> Self {
        Self {
            ok: true,
            error: None,
            overrides: None,
        }
    }

    fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(msg.into()),
            overrides: None,
        }
    }

    fn status(overrides: Vec<OverrideStatusEntry>) -> Self {
        Self {
            ok: true,
            error: None,
            overrides: Some(overrides),
        }
    }
}

#[derive(Debug, Clone)]
struct LedOverrideEntry {
    mode: LedMode,
    interval: Duration,
    expires_at: Option<Instant>,
    current_on: bool,
    next_toggle: Instant,
}

pub struct LedOverrides {
    inner: Mutex<HashMap<u8, LedOverrideEntry>>,
    wake: Condvar,
}

impl Default for LedOverrides {
    fn default() -> Self {
        Self::new()
    }
}

impl LedOverrides {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
            wake: Condvar::new(),
        }
    }

    /// Returns `true` if `led_id` currently has an active (non-expired) API override.
    #[must_use]
    pub fn is_overridden(&self, led_id: u8) -> bool {
        let now = Instant::now();
        self.inner.lock().is_ok_and(|map| {
            map.get(&led_id)
                .is_some_and(|e| e.expires_at.is_none_or(|exp| now < exp))
        })
    }

    /// Snapshot of all currently active override LED states (used e.g. after sleep/wakeup).
    #[must_use]
    pub fn current_led_states(&self) -> Vec<(u8, bool)> {
        let now = Instant::now();
        self.inner
            .lock()
            .ok()
            .map(|map| {
                map.iter()
                    .filter(|(_, e)| e.expires_at.is_none_or(|exp| now < exp))
                    .map(|(&id, e)| (id, e.current_on))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn set(
        &self,
        led_id: u8,
        mode: LedMode,
        interval_ms: Option<u64>,
        ttl_ms: Option<u64>,
    ) -> bool {
        let now = Instant::now();
        let clamped_interval = interval_ms
            .unwrap_or(DEFAULT_BLINK_INTERVAL_MS)
            .clamp(MIN_BLINK_INTERVAL_MS, MAX_BLINK_INTERVAL_MS);
        let interval = Duration::from_millis(clamped_interval);
        let expires_at = ttl_ms.filter(|&ms| ms > 0).map(|ms| now + Duration::from_millis(ms));
        let initial_on = matches!(mode, LedMode::On | LedMode::Blink);

        let entry = LedOverrideEntry {
            mode,
            interval,
            expires_at,
            current_on: initial_on,
            next_toggle: now + interval,
        };

        if let Ok(mut map) = self.inner.lock() {
            map.insert(led_id, entry);
            self.wake.notify_all();
        }
        initial_on
    }

    pub fn clear(&self, led_id: u8) -> bool {
        if let Ok(mut map) = self.inner.lock() {
            let removed = map.remove(&led_id).is_some();
            if removed {
                self.wake.notify_all();
            }
            removed
        } else {
            false
        }
    }

    pub fn clear_all(&self) -> Vec<u8> {
        if let Ok(mut map) = self.inner.lock() {
            let ids: Vec<u8> = map.keys().copied().collect();
            if !ids.is_empty() {
                map.clear();
                self.wake.notify_all();
            }
            ids
        } else {
            Vec::new()
        }
    }

    #[must_use]
    pub fn status(&self) -> Vec<OverrideStatusEntry> {
        let now = Instant::now();
        let mut list: Vec<OverrideStatusEntry> = self
            .inner
            .lock()
            .ok()
            .map(|map| {
                map.iter()
                    .filter(|(_, e)| e.expires_at.is_none_or(|exp| now < exp))
                    .map(|(&led, e)| OverrideStatusEntry {
                        led,
                        name: led_name(led),
                        mode: e.mode,
                        interval_ms: (e.mode == LedMode::Blink)
                            .then_some(u64::try_from(e.interval.as_millis()).unwrap_or(u64::MAX)),
                        remaining_ms: e.expires_at.map(|exp| {
                            u64::try_from(exp.saturating_duration_since(now).as_millis())
                                .unwrap_or(u64::MAX)
                        }),
                    })
                    .collect()
            })
            .unwrap_or_default();
        list.sort_by_key(|e| e.led);
        list
    }
}

pub type SharedLedOverrides = Arc<LedOverrides>;

fn min_deadline(current: &mut Option<Instant>, candidate: Instant) {
    *current = Some(match *current {
        Some(cur) => cur.min(candidate),
        None => candidate,
    });
}

fn restore_cleared_leds(
    ids: &[u8],
    conn: &SharedMidiOut,
    config: &SharedConfig,
    sync_tx: &Sender<()>,
) {
    if ids.is_empty() {
        return;
    }
    let restore: Vec<(u8, bool)> = config.read().map_or_else(
        |_| ids.iter().map(|&id| (id, false)).collect(),
        |cfg| ids.iter().map(|&id| (id, cfg.is_static_led(id))).collect(),
    );

    midi::with_midi_out(conn, |out| midi::apply_led_states(out, &restore));
    let _ = sync_tx.send(());
}

fn spawn_override_animator(
    overrides: SharedLedOverrides,
    conn: SharedMidiOut,
    config: SharedConfig,
    sync_tx: Sender<()>,
) {
    thread::spawn(move || {
        let mut updates = Vec::new();
        let mut expired = Vec::new();

        loop {
            updates.clear();
            expired.clear();

            {
                let Ok(mut map) = overrides.inner.lock() else {
                    break;
                };

                loop {
                    let now = Instant::now();
                    let mut next_wake: Option<Instant> = None;

                    // Collect expired entries first
                    map.retain(|&id, entry| {
                        if entry.expires_at.is_some_and(|exp| now >= exp) {
                            expired.push(id);
                            false
                        } else {
                            true
                        }
                    });

                    // Advance any due blinkers and find earliest upcoming deadline
                    for (&id, entry) in map.iter_mut() {
                        if entry.mode == LedMode::Blink {
                            if now >= entry.next_toggle {
                                entry.current_on = !entry.current_on;
                                entry.next_toggle = now + entry.interval;
                                updates.push((id, entry.current_on));
                            }
                            min_deadline(&mut next_wake, entry.next_toggle);
                        }
                        if let Some(exp) = entry.expires_at {
                            min_deadline(&mut next_wake, exp);
                        }
                    }

                    if !updates.is_empty() || !expired.is_empty() {
                        break;
                    }

                    match next_wake {
                        Some(deadline) => {
                            let wait = deadline.saturating_duration_since(Instant::now());
                            if wait.is_zero() {
                                continue;
                            }
                            let Ok((guard, _)) = overrides.wake.wait_timeout(map, wait) else {
                                return;
                            };
                            map = guard;
                        }
                        None => {
                            let Ok(guard) = overrides.wake.wait(map) else {
                                return;
                            };
                            map = guard;
                        }
                    }
                }
            }

            if !updates.is_empty() {
                midi::with_midi_out(&conn, |out| midi::apply_led_states(out, &updates));
            }

            if !expired.is_empty() {
                restore_cleared_leds(&expired, &conn, &config, &sync_tx);
            }
        }
    });
}

fn handle_request(
    req: ApiRequest,
    overrides: &SharedLedOverrides,
    conn: &SharedMidiOut,
    config: &SharedConfig,
    sync_tx: &Sender<()>,
) -> ApiResponse {
    match req {
        ApiRequest::Set {
            led,
            mode,
            interval_ms,
            ttl_ms,
        } => match led.resolve() {
            Ok(led_id) => {
                let initial_on = overrides.set(led_id, mode, interval_ms, ttl_ms);
                midi::with_midi_out(conn, |out| midi::set_led(out, led_id, initial_on));
                ApiResponse::ok()
            }
            Err(err) => ApiResponse::err(err),
        },
        ApiRequest::Clear { led } => match led.resolve() {
            Ok(led_id) => {
                overrides.clear(led_id);
                restore_cleared_leds(&[led_id], conn, config, sync_tx);
                ApiResponse::ok()
            }
            Err(err) => ApiResponse::err(err),
        },
        ApiRequest::ClearAll => {
            let ids = overrides.clear_all();
            restore_cleared_leds(&ids, conn, config, sync_tx);
            ApiResponse::ok()
        }
        ApiRequest::Status => ApiResponse::status(overrides.status()),
    }
}

fn handle_client(
    mut stream: UnixStream,
    overrides: &SharedLedOverrides,
    conn: &SharedMidiOut,
    config: &SharedConfig,
    sync_tx: &Sender<()>,
) {
    let _ = stream.set_read_timeout(Some(SOCKET_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(SOCKET_IO_TIMEOUT));

    let Ok(read_clone) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read_clone);
    let mut line = String::new();

    match reader.read_line(&mut line) {
        Ok(0) | Err(_) => return,
        Ok(_) => {}
    }

    let response = match serde_json::from_str::<ApiRequest>(line.trim()) {
        Ok(req) => handle_request(req, overrides, conn, config, sync_tx),
        Err(err) => ApiResponse::err(format!("Ungültige JSON-Anfrage: {err}")),
    };

    if let Ok(mut json) = serde_json::to_string(&response) {
        json.push('\n');
        let _ = stream.write_all(json.as_bytes());
    }
}

/// Start the Unix-socket LED control server and its background blink/TTL animator.
pub fn spawn_api_server(
    overrides: SharedLedOverrides,
    conn: SharedMidiOut,
    config: SharedConfig,
    sync_tx: Sender<()>,
) {
    spawn_override_animator(
        Arc::clone(&overrides),
        Arc::clone(&conn),
        Arc::clone(&config),
        sync_tx.clone(),
    );

    thread::spawn(move || {
        let path = socket_path();
        if let Some(parent) = path.parent()
            && let Err(err) = fs::create_dir_all(parent)
        {
            eprintln!("Fehler beim Erstellen des Socket-Verzeichnisses: {err}");
            return;
        }
        if path.exists() {
            let _ = fs::remove_file(&path);
        }

        let listener = match UnixListener::bind(&path) {
            Ok(l) => l,
            Err(err) => {
                eprintln!(
                    "Warnung: Konnte LED-Control-Socket {} nicht öffnen: {err}",
                    path.display()
                );
                return;
            }
        };

        println!("LED-API aktiv unter {}", path.display());

        for incoming in listener.incoming() {
            match incoming {
                Ok(stream) => handle_client(stream, &overrides, &conn, &config, &sync_tx),
                Err(err) => eprintln!("Warnung: Socket-Verbindungsfehler: {err}"),
            }
        }
    });
}

fn send_request(req: &ApiRequest) -> Result<ApiResponse, Box<dyn Error>> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path).map_err(|err| {
        format!(
            "Verbindung zu {} fehlgeschlagen (läuft midikontrol-rust?): {err}",
            path.display()
        )
    })?;
    let _ = stream.set_read_timeout(Some(SOCKET_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(SOCKET_IO_TIMEOUT));

    let mut payload = serde_json::to_string(req)?;
    payload.push('\n');
    stream.write_all(payload.as_bytes())?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;

    let resp: ApiResponse = serde_json::from_str(line.trim())?;
    Ok(resp)
}

fn parse_flags(args: &[String]) -> Result<(Option<u64>, Option<u64>, bool), String> {
    let mut interval_ms: Option<u64> = None;
    let mut ttl_ms: Option<u64> = None;
    let mut json_output = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--interval" | "-i" => {
                let val = args
                    .get(i + 1)
                    .ok_or("Fehlender Wert für --interval (in ms)")?;
                interval_ms = Some(
                    val.parse::<u64>()
                        .map_err(|_| format!("Ungültiges --interval '{val}' (erwartet ms)"))?,
                );
                i += 2;
            }
            "--ttl" | "-t" => {
                let val = args.get(i + 1).ok_or("Fehlender Wert für --ttl (in ms)")?;
                ttl_ms = Some(
                    val.parse::<u64>()
                        .map_err(|_| format!("Ungültige --ttl '{val}' (erwartet ms)"))?,
                );
                i += 2;
            }
            "--json" => {
                json_output = true;
                i += 1;
            }
            other => return Err(format!("Unbekannte Option '{other}'.")),
        }
    }

    Ok((interval_ms, ttl_ms, json_output))
}

fn print_led_help() {
    println!(
        "\
Verwendung:
  midikontrol-rust led on <LED> [--ttl <MS>]
  midikontrol-rust led off <LED> [--ttl <MS>]
  midikontrol-rust led blink <LED> [--interval <MS>] [--ttl <MS>]
  midikontrol-rust led set <LED> <on|off|blink> [--interval <MS>] [--ttl <MS>]
  midikontrol-rust led clear <LED>
  midikontrol-rust led clear-all
  midikontrol-rust led status [--json]
  midikontrol-rust led list

LED-Namen:
  Transport: play (41), stop (42), prev/rew (43), next/ff (44),
             rec/record (45), cycle (46), track_prev (58), track_next (59)
  Kanäle:    s1..s8 (32-39), m1..m8 (48-55), r1..r8 (64-71)
  Alternativ kann direkt die numerische MIDI-CC-ID übergeben werden."
    );
}

fn print_led_list() {
    println!("Verfügbare nanoKONTROL2 LEDs:");
    for &cc in midi::NANO_LEDS {
        println!("  CC {:>2}  {}", cc, led_name(cc));
    }
}

enum LedCliAction {
    Help,
    List,
    Request { req: ApiRequest, json_output: bool },
}

fn parse_led_cli_args(args: &[String]) -> Result<LedCliAction, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Ok(LedCliAction::Help);
    };

    if matches!(sub, "-h" | "--help" | "help") {
        return Ok(LedCliAction::Help);
    }

    if sub == "list" {
        return Ok(LedCliAction::List);
    }

    let (req, json_output) = match sub {
        "on" | "off" | "blink" => {
            let led_arg = args
                .get(1)
                .ok_or_else(|| format!("Fehlende LED-Angabe für 'led {sub} <LED>'."))?;
            let led_id = parse_led_id(led_arg)?;
            let (interval_ms, ttl_ms, _) = parse_flags(&args[2..])?;
            let mode = LedMode::from_cli_str(sub).unwrap_or(LedMode::Blink);
            (
                ApiRequest::Set {
                    led: LedTarget::Id(led_id),
                    mode,
                    interval_ms,
                    ttl_ms,
                },
                false,
            )
        }
        "set" => {
            let led_arg = args
                .get(1)
                .ok_or("Fehlende LED-Angabe für 'led set <LED> <on|off|blink>'.")?;
            let mode_arg = args
                .get(2)
                .ok_or("Fehlender Modus für 'led set <LED> <on|off|blink>'.")?;
            let led_id = parse_led_id(led_arg)?;
            let mode = LedMode::from_cli_str(mode_arg)
                .ok_or_else(|| format!("Ungültiger Modus '{mode_arg}' (on|off|blink)."))?;
            let (interval_ms, ttl_ms, _) = parse_flags(&args[3..])?;
            (
                ApiRequest::Set {
                    led: LedTarget::Id(led_id),
                    mode,
                    interval_ms,
                    ttl_ms,
                },
                false,
            )
        }
        "clear" | "reset" => {
            let led_arg = args
                .get(1)
                .ok_or_else(|| format!("Fehlende LED-Angabe für 'led {sub} <LED>'."))?;
            let led_id = parse_led_id(led_arg)?;
            (
                ApiRequest::Clear {
                    led: LedTarget::Id(led_id),
                },
                false,
            )
        }
        "clear-all" | "clear_all" | "reset-all" | "reset_all" => (ApiRequest::ClearAll, false),
        "status" => {
            let (_, _, json_out) = parse_flags(&args[1..])?;
            (ApiRequest::Status, json_out)
        }
        other => {
            return Err(format!(
                "Unbekannter Unterbefehl 'led {other}'. Nutze 'midikontrol-rust led --help'."
            ));
        }
    };

    Ok(LedCliAction::Request { req, json_output })
}

/// Execute the `midikontrol-rust led ...` CLI subcommand.
pub fn run_led_cli(args: &[String]) -> Result<(), Box<dyn Error>> {
    let (req, json_output) = match parse_led_cli_args(args)? {
        LedCliAction::Help => {
            print_led_help();
            return Ok(());
        }
        LedCliAction::List => {
            print_led_list();
            return Ok(());
        }
        LedCliAction::Request { req, json_output } => (req, json_output),
    };

    let resp = send_request(&req)?;
    if !resp.ok {
        return Err(resp
            .error
            .unwrap_or_else(|| "Unbekannter API-Fehler".to_string())
            .into());
    }

    if let Some(entries) = resp.overrides {
        if json_output {
            println!("{}", serde_json::to_string_pretty(&entries)?);
        } else if entries.is_empty() {
            println!("Keine aktiven LED-Overrides.");
        } else {
            for e in entries {
                let mode_str = match e.mode {
                    LedMode::On => "on".to_string(),
                    LedMode::Off => "off".to_string(),
                    LedMode::Blink => format!(
                        "blink ({} ms)",
                        e.interval_ms.unwrap_or(DEFAULT_BLINK_INTERVAL_MS)
                    ),
                };
                let ttl_str = e
                    .remaining_ms
                    .map_or_else(String::new, |ms| format!("  [TTL: {ms} ms]"));
                println!("  CC {:>2} ({:<10})  {}{}", e.led, e.name, mode_str, ttl_str);
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_led_id_names_and_numbers() {
        assert_eq!(parse_led_id("rec"), Ok(45));
        assert_eq!(parse_led_id("RECORD"), Ok(45));
        assert_eq!(parse_led_id("45"), Ok(45));
        assert_eq!(parse_led_id("play"), Ok(41));
        assert_eq!(parse_led_id("cycle"), Ok(46));
        assert_eq!(parse_led_id("track_prev"), Ok(58));
        assert_eq!(parse_led_id("track>"), Ok(59));
        assert_eq!(parse_led_id("s1"), Ok(32));
        assert_eq!(parse_led_id("s8"), Ok(39));
        assert_eq!(parse_led_id("m1"), Ok(48));
        assert_eq!(parse_led_id("mute8"), Ok(55));
        assert_eq!(parse_led_id("r1"), Ok(64));
        assert_eq!(parse_led_id("r8"), Ok(71));

        assert!(parse_led_id("0").is_err()); // Fader has no LED
        assert!(parse_led_id("60").is_err()); // Marker Set has no LED
        assert!(parse_led_id("s9").is_err());
        assert!(parse_led_id("unknown").is_err());
    }

    #[test]
    fn test_led_overrides_set_status_clear() {
        let mgr = LedOverrides::new();
        assert!(!mgr.is_overridden(45));

        let on = mgr.set(45, LedMode::Blink, Some(120), Some(60_000));
        assert!(on);
        assert!(mgr.is_overridden(45));

        let st = mgr.status();
        assert_eq!(st.len(), 1);
        assert_eq!(st[0].led, 45);
        assert_eq!(st[0].name, "rec");
        assert_eq!(st[0].mode, LedMode::Blink);
        assert_eq!(st[0].interval_ms, Some(120));
        assert!(st[0].remaining_ms.is_some());

        assert!(mgr.clear(45));
        assert!(!mgr.is_overridden(45));
        assert!(mgr.status().is_empty());
    }

    #[test]
    fn test_api_request_deserialization() {
        let req: ApiRequest =
            serde_json::from_str(r#"{"cmd":"set","led":"rec","mode":"blink","interval_ms":120,"ttl_ms":65000}"#)
                .expect("should parse named led request");
        match req {
            ApiRequest::Set {
                led,
                mode,
                interval_ms,
                ttl_ms,
            } => {
                assert_eq!(led.resolve(), Ok(45));
                assert_eq!(mode, LedMode::Blink);
                assert_eq!(interval_ms, Some(120));
                assert_eq!(ttl_ms, Some(65000));
            }
            _ => panic!("unexpected variant"),
        }

        let clear_req: ApiRequest =
            serde_json::from_str(r#"{"cmd":"clear","led":45}"#).expect("should parse numeric clear");
        match clear_req {
            ApiRequest::Clear { led } => assert_eq!(led.resolve(), Ok(45)),
            _ => panic!("unexpected variant"),
        }
    }

    #[test]
    fn test_parse_led_cli_args() {
        let to_vec = |items: &[&str]| items.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();

        assert!(matches!(parse_led_cli_args(&[]), Ok(LedCliAction::Help)));
        assert!(matches!(
            parse_led_cli_args(&to_vec(&["--help"])),
            Ok(LedCliAction::Help)
        ));
        assert!(matches!(
            parse_led_cli_args(&to_vec(&["list"])),
            Ok(LedCliAction::List)
        ));

        match parse_led_cli_args(&to_vec(&["blink", "rec", "-i", "150", "--ttl", "5000"])) {
            Ok(LedCliAction::Request {
                req:
                    ApiRequest::Set {
                        led: LedTarget::Id(45),
                        mode: LedMode::Blink,
                        interval_ms: Some(150),
                        ttl_ms: Some(5000),
                    },
                json_output: false,
            }) => {}
            other => panic!("unexpected parse result: {:?}", other.is_ok()),
        }

        match parse_led_cli_args(&to_vec(&["status", "--json"])) {
            Ok(LedCliAction::Request {
                req: ApiRequest::Status,
                json_output: true,
            }) => {}
            _ => panic!("expected status --json"),
        }

        assert!(parse_led_cli_args(&to_vec(&["set", "rec", "invalid"])).is_err());
        assert!(parse_led_cli_args(&to_vec(&["blink", "rec", "--interval"])).is_err());
        assert!(parse_led_cli_args(&to_vec(&["unknown"])).is_err());
    }

    #[test]
    fn test_led_overrides_interval_clamping_and_clear_all() {
        let mgr = LedOverrides::new();
        mgr.set(45, LedMode::Blink, Some(1), None);
        mgr.set(41, LedMode::Blink, Some(99_999), None);

        let st = mgr.status();
        assert_eq!(st.len(), 2);
        assert_eq!(st[0].led, 41);
        assert_eq!(st[0].interval_ms, Some(MAX_BLINK_INTERVAL_MS));
        assert_eq!(st[1].led, 45);
        assert_eq!(st[1].interval_ms, Some(MIN_BLINK_INTERVAL_MS));

        let mut cleared = mgr.clear_all();
        cleared.sort_unstable();
        assert_eq!(cleared, vec![41, 45]);
        assert!(mgr.status().is_empty());
    }
}
