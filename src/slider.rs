use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::osd;
use crate::state::spawn_shell_command;

pub struct SliderCommandParams<'a> {
    pub cc_id: u8,
    pub midi_val: u8,
    pub target: &'a str,
    pub min: i32,
    pub max: i32,
    pub debounce_ms: u64,
    pub label: Option<&'a str>,
    pub unit: Option<&'a str>,
    pub show_osd: bool,
}

/// Maps a `0..=127` MIDI CC value linearly onto `min..=max` (also supports reversed `min > max`).
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn map_midi_to_range(midi_val: u8, min: i32, max: i32) -> i32 {
    let clamped = midi_val.min(127);
    let span = f64::from(max) - f64::from(min);
    let mapped = f64::from(min) + (f64::from(clamped) / 127.0) * span;
    mapped.round() as i32
}

#[must_use]
pub fn resolve_slider_label(label: Option<&str>) -> &str {
    label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Regler")
}

#[must_use]
pub fn format_slider_command(target: &str, mapped_value: i32) -> Option<String> {
    if target.trim().is_empty() {
        return None;
    }
    Some(target.replace("{value}", &mapped_value.to_string()))
}

/// Tracks per-CC mapped values and debounce generations for `Mapping::SliderCommand`.
#[derive(Default)]
pub struct SliderDispatcher {
    state: Mutex<HashMap<u8, (i32, u64)>>,
}

impl SliderDispatcher {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a newly mapped value for `cc_id`.
    /// Returns `None` if unchanged; otherwise increments and returns the new generation token.
    pub fn record_value(&self, cc_id: u8, mapped: i32) -> Option<u64> {
        let mut guard = self.state.lock().ok()?;
        if let Some((last_val, _)) = guard.get(&cc_id)
            && *last_val == mapped
        {
            return None;
        }
        let next_gen = guard.get(&cc_id).map_or(1, |(_, g)| g.wrapping_add(1));
        guard.insert(cc_id, (mapped, next_gen));
        Some(next_gen)
    }

    #[must_use]
    pub fn is_latest(&self, cc_id: u8, generation: u64) -> bool {
        self.state
            .lock()
            .is_ok_and(|guard| guard.get(&cc_id).is_some_and(|(_, g)| *g == generation))
    }

    /// Maps `midi_val` onto `min..=max`, updates the OSD immediately (if enabled),
    /// and executes `target` (with `{value}` substituted) debounced per CC id.
    pub fn dispatch(self: &Arc<Self>, params: &SliderCommandParams<'_>) {
        let mapped = map_midi_to_range(params.midi_val, params.min, params.max);

        let Some(my_gen) = self.record_value(params.cc_id, mapped) else {
            return;
        };

        if params.show_osd {
            let osd_label = resolve_slider_label(params.label);
            osd::trigger_slider_command(osd_label, mapped, params.min, params.max, params.unit);
        }

        let Some(cmd) = format_slider_command(params.target, mapped) else {
            return;
        };

        if params.debounce_ms == 0 {
            spawn_shell_command(cmd);
            return;
        }

        let dispatcher = Arc::clone(self);
        let cc_id = params.cc_id;
        let delay = Duration::from_millis(params.debounce_ms);
        thread::spawn(move || {
            thread::sleep(delay);
            if dispatcher.is_latest(cc_id, my_gen) {
                spawn_shell_command(cmd);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_map_midi_to_range_bounds_and_midpoint() {
        assert_eq!(map_midi_to_range(0, 0, 100), 0);
        assert_eq!(map_midi_to_range(127, 0, 100), 100);
        assert_eq!(map_midi_to_range(64, 0, 100), 50);
        assert_eq!(map_midi_to_range(0, 2700, 6500), 2700);
        assert_eq!(map_midi_to_range(127, 2700, 6500), 6500);
        // Clamps out-of-spec values above 127
        assert_eq!(map_midi_to_range(200, 0, 100), 100);
    }

    #[test]
    fn test_map_midi_to_range_reversed_and_negative() {
        assert_eq!(map_midi_to_range(0, 6500, 2700), 6500);
        assert_eq!(map_midi_to_range(127, 6500, 2700), 2700);
        assert_eq!(map_midi_to_range(0, -50, 50), -50);
        assert_eq!(map_midi_to_range(127, -50, 50), 50);
        assert_eq!(map_midi_to_range(64, 10, 10), 10);
    }

    #[test]
    fn test_resolve_label_and_format_command() {
        assert_eq!(resolve_slider_label(None), "Regler");
        assert_eq!(resolve_slider_label(Some("   ")), "Regler");
        assert_eq!(resolve_slider_label(Some(" Helligkeit ")), "Helligkeit");

        assert_eq!(format_slider_command("   ", 50), None);
        assert_eq!(
            format_slider_command("ddcutil setvcp 10 {value} --val={value}", 75),
            Some("ddcutil setvcp 10 75 --val=75".to_string())
        );
    }

    #[test]
    fn test_dispatcher_dedup_and_generation_invalidation() {
        let dispatcher = SliderDispatcher::new();

        let g1 = dispatcher.record_value(20, 42).expect("first value should record");
        assert_eq!(g1, 1);
        assert!(dispatcher.is_latest(20, g1));
        assert_eq!(dispatcher.record_value(20, 42), None);

        let g2 = dispatcher
            .record_value(20, 43)
            .expect("changed value should advance generation");
        assert_eq!(g2, 2);
        assert!(!dispatcher.is_latest(20, g1));
        assert!(dispatcher.is_latest(20, g2));

        // Independent CC channels have independent generations
        let other = dispatcher.record_value(21, 42).expect("other CC should record");
        assert_eq!(other, 1);
        assert!(dispatcher.is_latest(20, g2));
        assert!(dispatcher.is_latest(21, other));
    }
}
