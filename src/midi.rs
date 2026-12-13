use midir::{Ignore, MidiInput, MidiInputPort, MidiOutput, MidiOutputConnection, MidiOutputPort};
use rand::seq::SliceRandom;
use rand::thread_rng;
use std::collections::HashSet;
use std::fs;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::audio;
use crate::config::{Config, Mapping, MediaAction};

pub type SharedMidiOut = Arc<Mutex<Option<MidiOutputConnection>>>;

pub const MIDI_IN_CLIENT_NAME: &str = "Midicontrol-In";
pub const MIDI_OUT_CLIENT_NAME: &str = "Midicontrol-Out";
pub const MIDI_IN_PORT_NAME: &str = "midicontrol-input";
pub const MIDI_OUT_PORT_NAME: &str = "midicontrol-leds";
pub const NANO_DEVICE_NAME: &str = "nanoKONTROL2";
const ALSA_SEQ_CLIENTS_PATH: &str = "/proc/asound/seq/clients";

pub const NANO_LEDS: &[u8] = &[
    32, 33, 34, 35, 36, 37, 38, 39,
    48, 49, 50, 51, 52, 53, 54, 55,
    64, 65, 66, 67, 68, 69, 70, 71,
    41, 42, 43, 44, 45, 46, 58, 59,
];

pub const CC_STATUS_BYTE: u8 = 0xB0;
pub const LED_ON: u8 = 0x7F;
pub const LED_OFF: u8 = 0x00;

const DEADZONE_LOW: u8 = 3;
const DEADZONE_HIGH: u8 = 124;
const ACTIVE_MIN: f32 = 4.0;
const ACTIVE_SPAN: f32 = 123.0 - ACTIVE_MIN;

/// Map MIDI CC value (`0..=127`) to volume percent (`0..=100`) with dead-zones at both endpoints.
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn midi_to_volume(value: u8) -> i32 {
    if value <= DEADZONE_LOW {
        0
    } else if value >= DEADZONE_HIGH {
        100
    } else {
        ((f32::from(value) - ACTIVE_MIN) * 100.0 / ACTIVE_SPAN).round() as i32
    }
}

pub fn with_midi_out(conn: &SharedMidiOut, f: impl FnOnce(&mut MidiOutputConnection)) {
    if let Ok(mut guard) = conn.lock()
        && let Some(out) = guard.as_mut()
    {
        f(out);
    }
}

pub fn send_cc(conn: &mut MidiOutputConnection, cc: u8, val: u8) {
    let _ = conn.send(&[CC_STATUS_BYTE, cc, val]);
}

pub fn set_led(conn: &mut MidiOutputConnection, led_id: u8, on: bool) {
    send_cc(conn, led_id, if on { LED_ON } else { LED_OFF });
}

pub fn flash_all_leds(conn: &mut MidiOutputConnection) {
    for &id in NANO_LEDS {
        set_led(conn, id, false);
    }
    let mut ids = NANO_LEDS.to_vec();
    ids.shuffle(&mut thread_rng());
    for id in ids {
        set_led(conn, id, true);
        thread::sleep(Duration::from_millis(20));
    }
    thread::sleep(Duration::from_millis(500));
    for &id in NANO_LEDS {
        set_led(conn, id, false);
    }
}

/// On nanoKONTROL2 Mute buttons (CC 48..=55), the LED follows mute semantics
/// (lit when Monitor is OFF/muted, dark when Monitor is ON).
/// On other buttons (e.g. Rec CC 64..=71), the LED lights up while Monitor is ON.
#[must_use]
pub const fn monitor_led_state(cc: u8, active: bool) -> bool {
    if matches!(cc, 48..=55) {
        !active
    } else {
        active
    }
}

/// Query all required LED states from PulseAudio/PipeWire without holding the MIDI output lock.
#[must_use]
pub fn collect_led_states(config: &Config) -> Vec<(u8, bool)> {
    let mut states = Vec::with_capacity(config.static_leds.len() + config.mappings.len());

    for &led_id in &config.static_leds {
        states.push((led_id, true));
    }

    for (&id, mapping) in &config.mappings {
        match mapping {
            Mapping::MuteSource { target } => {
                states.push((id, audio::is_device_muted(true, target)));
            }
            Mapping::MonitorSource { target, .. } => {
                let active = audio::is_source_monitored(target);
                states.push((id, monitor_led_state(id, active)));
            }
            Mapping::MuteSink { target } | Mapping::MuteVirtualSink { target } => {
                states.push((id, audio::is_device_muted(false, target)));
            }
            Mapping::Media { .. } if mapping.media_action() == Some(MediaAction::ToggleUpmix) => {
                states.push((id, audio::is_upmix_active()));
            }
            _ => {}
        }
    }

    states
}

pub fn apply_led_states(conn: &mut MidiOutputConnection, states: &[(u8, bool)]) {
    for &(led_id, on) in states {
        set_led(conn, led_id, on);
    }
}

#[must_use]
pub fn find_nano_ports(
    midi_in: &mut MidiInput,
    midi_out: &MidiOutput,
) -> Option<(MidiInputPort, MidiOutputPort)> {
    midi_in.ignore(Ignore::None);

    let in_port = midi_in.ports().into_iter().find(|p| {
        midi_in
            .port_name(p)
            .is_ok_and(|n| n.contains(NANO_DEVICE_NAME))
    })?;

    let out_port = midi_out.ports().into_iter().find(|p| {
        midi_out
            .port_name(p)
            .is_ok_and(|n| n.contains(NANO_DEVICE_NAME))
    })?;

    Some((in_port, out_port))
}

fn parse_seq_client_header(line: &str) -> Option<(u32, &str)> {
    let rest = line.strip_prefix("Client")?;
    let (id_part, after_colon) = rest.split_once(':')?;
    let id = id_part.trim().parse::<u32>().ok()?;
    let after_quote = after_colon.split_once('"')?.1;
    let name = after_quote.split_once('"')?.0;
    Some((id, name))
}

fn parse_seq_client_ids(list: &str, out: &mut HashSet<u32>) {
    for token in list.split([',', ' ', '\t']) {
        if let Some((client_str, _)) = token.split_once(':')
            && let Ok(id) = client_str.parse::<u32>()
        {
            out.insert(id);
        }
    }
}

/// Inspect `/proc/asound/seq/clients` content to verify that both `Midicontrol-In`
/// and `Midicontrol-Out` still have active ALSA sequencer subscriptions to `nanoKONTROL2`.
#[must_use]
pub fn is_alsa_seq_connected(proc_clients: &str) -> bool {
    #[derive(Clone, Copy)]
    enum ActiveClient {
        Other,
        MidiIn,
        MidiOut,
    }

    let mut nano_clients = HashSet::new();
    let mut in_connected_from = HashSet::new();
    let mut out_connecting_to = HashSet::new();
    let mut current = ActiveClient::Other;

    for line in proc_clients.lines() {
        if let Some((id, name)) = parse_seq_client_header(line) {
            if name.contains(NANO_DEVICE_NAME) {
                nano_clients.insert(id);
            }
            current = if name == MIDI_IN_CLIENT_NAME {
                ActiveClient::MidiIn
            } else if name == MIDI_OUT_CLIENT_NAME {
                ActiveClient::MidiOut
            } else {
                ActiveClient::Other
            };
            continue;
        }

        let trimmed = line.trim();
        match current {
            ActiveClient::MidiIn => {
                if let Some(rest) = trimmed.strip_prefix("Connected From:") {
                    parse_seq_client_ids(rest, &mut in_connected_from);
                }
            }
            ActiveClient::MidiOut => {
                if let Some(rest) = trimmed.strip_prefix("Connecting To:") {
                    parse_seq_client_ids(rest, &mut out_connecting_to);
                }
            }
            ActiveClient::Other => {}
        }
    }

    !nano_clients.is_empty()
        && in_connected_from.iter().any(|id| nano_clients.contains(id))
        && out_connecting_to.iter().any(|id| nano_clients.contains(id))
}

/// Read `/proc/asound/seq/clients` to check whether ALSA MIDI subscriptions are still active.
/// Returns `None` if the proc file is unavailable (e.g. non-Linux systems).
#[must_use]
pub fn check_alsa_seq_connected() -> Option<bool> {
    fs::read_to_string(ALSA_SEQ_CLIENTS_PATH)
        .ok()
        .map(|content| is_alsa_seq_connected(&content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_midi_to_volume_dead_zones() {
        for v in 0..=4 {
            assert_eq!(midi_to_volume(v), 0, "expected 0 for MIDI {v}");
        }
        for v in 123..=127 {
            assert_eq!(midi_to_volume(v), 100, "expected 100 for MIDI {v}");
        }

        let mid = midi_to_volume(64);
        assert!((49..=52).contains(&mid), "mid was {mid}");
    }

    #[test]
    fn test_midi_to_volume_monotonic() {
        let mut prev = 0;
        for v in 0..=127 {
            let cur = midi_to_volume(v);
            assert!(
                (0..=100).contains(&cur),
                "volume {cur} out of range for MIDI {v}"
            );
            assert!(cur >= prev, "volume decreased at MIDI {v}: {prev} -> {cur}");
            prev = cur;
        }
    }

    #[test]
    fn test_monitor_led_state_semantics() {
        // Mute buttons (CC 48..=55): lit when Monitor is OFF (muted), off when Monitor is ON
        assert!(monitor_led_state(49, false));
        assert!(!monitor_led_state(49, true));
        // Rec buttons (CC 64..=71): lit when Monitor is ON, off when Monitor is OFF
        assert!(!monitor_led_state(64, false));
        assert!(monitor_led_state(64, true));
    }

    #[test]
    fn test_is_alsa_seq_connected_healthy() {
        let sample = "\
Client  28 : \"nanoKONTROL2\" [Kernel Legacy]
  Port   0 : \"nanoKONTROL2 _ CTRL\" (RWeX) [In/Out]
    Connecting To: 128:0
    Connected From: 129:0[r:0]
Client 128 : \"Midicontrol-In\" [User Legacy]
  Port   0 : \"midicontrol-input\" (-We-) [Out]
    Connected From: 28:0
Client 129 : \"Midicontrol-Out\" [User Legacy]
  Port   0 : \"midicontrol-leds\" (R-e-) [In]
    Connecting To: 28:0[r:0]
";
        assert!(is_alsa_seq_connected(sample));
    }

    #[test]
    fn test_is_alsa_seq_connected_after_usb_reset() {
        // After USB disconnect + re-enumeration, nanoKONTROL2 exists again,
        // but Midicontrol-In / Midicontrol-Out lost their subscriptions.
        let sample = "\
Client  28 : \"nanoKONTROL2\" [Kernel Legacy]
  Port   0 : \"nanoKONTROL2 _ CTRL\" (RWeX) [In/Out]
Client 128 : \"Midicontrol-In\" [User Legacy]
  Port   0 : \"midicontrol-input\" (-We-) [Out]
Client 129 : \"Midicontrol-Out\" [User Legacy]
  Port   0 : \"midicontrol-leds\" (R-e-) [In]
";
        assert!(!is_alsa_seq_connected(sample));
    }

    #[test]
    fn test_is_alsa_seq_connected_partial_or_wrong_client() {
        let only_in = "\
Client  28 : \"nanoKONTROL2\" [Kernel Legacy]
  Port   0 : \"nanoKONTROL2 _ CTRL\" (RWeX) [In/Out]
Client 128 : \"Midicontrol-In\" [User Legacy]
  Port   0 : \"midicontrol-input\" (-We-) [Out]
    Connected From: 28:0
Client 129 : \"Midicontrol-Out\" [User Legacy]
  Port   0 : \"midicontrol-leds\" (R-e-) [In]
";
        assert!(!is_alsa_seq_connected(only_in));

        let wrong_target = "\
Client  14 : \"Midi Through\" [Kernel Legacy]
Client  28 : \"nanoKONTROL2\" [Kernel Legacy]
Client 128 : \"Midicontrol-In\" [User Legacy]
  Port   0 : \"midicontrol-input\" (-We-) [Out]
    Connected From: 14:0
Client 129 : \"Midicontrol-Out\" [User Legacy]
  Port   0 : \"midicontrol-leds\" (R-e-) [In]
    Connecting To: 14:0
";
        assert!(!is_alsa_seq_connected(wrong_target));
    }

    #[test]
    fn test_is_alsa_seq_connected_multiple_subscriptions() {
        let sample = "\
Client  28 : \"nanoKONTROL2\" [Kernel Legacy]
Client 128 : \"Midicontrol-In\" [User Legacy]
  Port   0 : \"midicontrol-input\" (-We-) [Out]
    Connected From: 14:0, 28:0
Client 129 : \"Midicontrol-Out\" [User Legacy]
  Port   0 : \"midicontrol-leds\" (R-e-) [In]
    Connecting To: 14:0, 28:0[r:0]
";
        assert!(is_alsa_seq_connected(sample));
    }
}
