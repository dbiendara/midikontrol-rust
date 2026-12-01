use midir::{Ignore, MidiInput, MidiInputPort, MidiOutput, MidiOutputConnection, MidiOutputPort};
use rand::seq::SliceRandom;
use rand::thread_rng;
use std::thread;
use std::time::Duration;

use crate::audio;
use crate::config::{Config, Mapping, MediaAction};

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
    if cc >= 48 && cc <= 55 {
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
            .is_ok_and(|n| n.contains("nanoKONTROL2"))
    })?;

    let out_port = midi_out.ports().into_iter().find(|p| {
        midi_out
            .port_name(p)
            .is_ok_and(|n| n.contains("nanoKONTROL2"))
    })?;

    Some((in_port, out_port))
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
}
