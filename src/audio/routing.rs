use std::collections::HashSet;
use std::time::Duration;

use crate::config::{DEFAULT_MONITOR_BUS_SINK, VirtualSinkConfig};

use super::cmd::{
    get_default_sink, get_sink_id_map, get_sink_inputs, pactl_output, pactl_run, set_device_mute,
};
use super::parse::sink_matches_target;
use super::upmix::{SURROUND_51_SINK_NAME, UPMIX_SINK_NAME};
use super::virtual_sinks::reroute_dynamic_loopbacks_to_default;

const SOFT_MUTE_PRE_MS: u64 = 15;
const SOFT_MUTE_POST_MS: u64 = 25;

/// Automatically move newly spawned application streams to matching virtual sinks (once per stream ID).
pub fn auto_route_apps(virtual_sinks: &[VirtualSinkConfig], routed_ids: &mut HashSet<u32>) {
    if !virtual_sinks.iter().any(|vs| !vs.apps.is_empty()) {
        return;
    }

    let inputs = get_sink_inputs();
    let active_ids: HashSet<u32> = inputs.iter().map(|i| i.id).collect();
    routed_ids.retain(|id| active_ids.contains(id));

    let sink_ids = get_sink_id_map();

    for input in &inputs {
        if routed_ids.contains(&input.id) || input.is_midikontrol_loopback() {
            continue;
        }
        if let Some(vs) = virtual_sinks.iter().find(|vs| vs.matches_app(&input.text)) {
            routed_ids.insert(input.id);
            let target_sink_id = sink_ids.get(&vs.name).copied();
            if input.sink != target_sink_id {
                let id_str = input.id.to_string();
                pactl_run(&["move-sink-input", &id_str, &vs.name]);
            }
        }
    }
}

/// Choose the next or previous candidate hardware sink from `pactl list short sinks` output,
/// ordered by `configured_order` (MIDI knob / OSD order) with unconfigured hardware sinks appended.
#[must_use]
pub fn select_default_sink(
    current_sink: &str,
    sinks_output: &str,
    configured_order: &[String],
    excluded_sinks: &[String],
    forward: bool,
) -> Option<String> {
    let available: Vec<&str> = sinks_output
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            !lower.contains("easyeffects")
                && !name.eq_ignore_ascii_case(UPMIX_SINK_NAME)
                && *name != DEFAULT_MONITOR_BUS_SINK
                && !excluded_sinks.iter().any(|ex| ex == name)
        })
        .collect();

    if available.is_empty() {
        return None;
    }

    let mut candidate_sinks: Vec<&str> = Vec::with_capacity(available.len());
    // 1. Add currently available sinks in configured knob/OSD order
    for target in configured_order {
        if let Some(&matched) = available
            .iter()
            .find(|&&name| sink_matches_target(name, target) && !candidate_sinks.contains(&name))
        {
            candidate_sinks.push(matched);
        }
    }
    // 2. Append any remaining available hardware sinks (excluding HDMI if not explicitly configured)
    for &name in &available {
        if !candidate_sinks.contains(&name) && !name.to_ascii_lowercase().contains("hdmi") {
            candidate_sinks.push(name);
        }
    }

    if candidate_sinks.is_empty() {
        return None;
    }

    let len = candidate_sinks.len();
    let next_idx = match candidate_sinks.iter().position(|&s| s == current_sink) {
        Some(idx) => {
            if forward {
                (idx + 1) % len
            } else {
                (idx + len - 1) % len
            }
        }
        None => {
            if forward {
                0
            } else {
                len - 1
            }
        }
    };
    Some(candidate_sinks[next_idx].to_string())
}

/// Collect unique sink names that should be temporarily soft-muted while switching
/// between `current_sink` and `target_sink` (including the underlying 5.1 sink when upmix is involved).
#[must_use]
fn collect_soft_mute_targets(current_sink: &str, target_sink: &str) -> Vec<String> {
    let mut targets: Vec<String> = Vec::new();
    for candidate in [current_sink, target_sink] {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() && !targets.iter().any(|s| s == trimmed) {
            targets.push(trimmed.to_string());
        }
    }
    if targets
        .iter()
        .any(|s| s.eq_ignore_ascii_case(UPMIX_SINK_NAME))
        && !targets.iter().any(|s| s == SURROUND_51_SINK_NAME)
    {
        targets.push(SURROUND_51_SINK_NAME.to_string());
    }
    targets
}

/// Briefly soft-mute unmuted `targets` around `action` so PipeWire/ALSA transitions without clicks.
pub(super) fn with_soft_mute(targets: &[String], action: impl FnOnce()) {
    let mut muted_by_us: Vec<String> = Vec::new();

    for sink in targets {
        if let Some(out) = pactl_output(&["get-sink-mute", sink])
            && !out.contains("yes")
        {
            set_device_mute(false, sink, true);
            muted_by_us.push(sink.clone());
        }
    }

    if !muted_by_us.is_empty() {
        std::thread::sleep(Duration::from_millis(SOFT_MUTE_PRE_MS));
    }

    action();

    if !muted_by_us.is_empty() {
        std::thread::sleep(Duration::from_millis(SOFT_MUTE_POST_MS));
        for sink in &muted_by_us {
            set_device_mute(false, sink, false);
        }
    }
}

/// Switch the system default sink to `target_sink` and reroute dynamic loopbacks,
/// briefly soft-muting involved unmuted sinks so PipeWire/ALSA transitions without an audible click.
fn set_default_sink_and_reroute(
    current_sink: &str,
    target_sink: &str,
    virtual_sinks: &[VirtualSinkConfig],
) {
    let candidates = collect_soft_mute_targets(current_sink, target_sink);
    with_soft_mute(&candidates, || {
        pactl_run(&["set-default-sink", target_sink]);
        reroute_dynamic_loopbacks_to_default(virtual_sinks);
    });
}

/// Cycle to the next or previous default hardware audio sink in configured order
/// and move dynamic virtual sink loopbacks to it.
pub fn switch_default_sink(
    virtual_sinks: &[VirtualSinkConfig],
    configured_order: &[String],
    forward: bool,
) {
    let current_sink = get_default_sink().unwrap_or_default();
    let sinks_output = pactl_output(&["list", "short", "sinks"]).unwrap_or_default();
    let excluded: Vec<String> = virtual_sinks.iter().map(|vs| vs.name.clone()).collect();

    if let Some(next_sink) = select_default_sink(
        &current_sink,
        &sinks_output,
        configured_order,
        &excluded,
        forward,
    ) && next_sink != current_sink
    {
        set_default_sink_and_reroute(&current_sink, &next_sink, virtual_sinks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_select_default_sink_configured_order_and_direction() {
        let sinks = "\
1\talsa_output.pci.analog-stereo\tPipeWire\ts32le 2ch 48000Hz\tRUNNING
2\talsa_output.pci.hdmi-stereo-extra3\tPipeWire\ts32le 2ch 48000Hz\tSUSPENDED
3\teasyeffects_sink\tPipeWire\tfloat32le 2ch 48000Hz\tIDLE
4\tmk_musik\tPipeWire\tfloat32le 2ch 48000Hz\tIDLE
5\talsa_output.usb.analog-stereo\tPipeWire\ts16le 2ch 48000Hz\tIDLE
";
        let excluded = vec!["mk_musik".to_string()];
        let order = vec![
            "alsa_output.usb.analog-stereo".to_string(),
            "alsa_output.pci.analog-stereo".to_string(),
            "alsa_output.pci.hdmi-stereo".to_string(),
        ];

        // Forward in configured order (including prefix-matched HDMI)
        assert_eq!(
            select_default_sink(
                "alsa_output.usb.analog-stereo",
                sinks,
                &order,
                &excluded,
                true
            ),
            Some("alsa_output.pci.analog-stereo".to_string())
        );
        assert_eq!(
            select_default_sink(
                "alsa_output.pci.analog-stereo",
                sinks,
                &order,
                &excluded,
                true
            ),
            Some("alsa_output.pci.hdmi-stereo-extra3".to_string())
        );
        assert_eq!(
            select_default_sink(
                "alsa_output.pci.hdmi-stereo-extra3",
                sinks,
                &order,
                &excluded,
                true
            ),
            Some("alsa_output.usb.analog-stereo".to_string())
        );

        // Backward (Track <) wraps cleanly
        assert_eq!(
            select_default_sink(
                "alsa_output.usb.analog-stereo",
                sinks,
                &order,
                &excluded,
                false
            ),
            Some("alsa_output.pci.hdmi-stereo-extra3".to_string())
        );
        assert_eq!(
            select_default_sink(
                "alsa_output.pci.analog-stereo",
                sinks,
                &order,
                &excluded,
                false
            ),
            Some("alsa_output.usb.analog-stereo".to_string())
        );
    }

    #[test]
    fn test_select_default_sink_excludes_internal_and_unconfigured_hdmi() {
        let sinks = "\
1\tStereo_to_5.1\tPipeWire\tfloat32le 6ch 48000Hz\tIDLE
2\tmk_monitor\tPipeWire\tfloat32le 2ch 48000Hz\tIDLE
3\talsa_output.pci.hdmi-stereo\tPipeWire\ts32le 2ch 48000Hz\tSUSPENDED
4\talsa_output.usb.analog-stereo\tPipeWire\ts16le 2ch 48000Hz\tIDLE
5\talsa_output.pci.analog-stereo\tPipeWire\ts32le 2ch 48000Hz\tRUNNING
";
        assert_eq!(
            select_default_sink("unknown", sinks, &[], &[], true),
            Some("alsa_output.usb.analog-stereo".to_string())
        );
        assert_eq!(
            select_default_sink("unknown", sinks, &[], &[], false),
            Some("alsa_output.pci.analog-stereo".to_string())
        );
        assert_eq!(select_default_sink("any", "", &[], &[], true), None);
    }

    #[test]
    fn test_collect_soft_mute_targets() {
        assert_eq!(
            collect_soft_mute_targets("alsa_output.usb", "alsa_output.pci"),
            vec!["alsa_output.usb", "alsa_output.pci"]
        );
        assert_eq!(
            collect_soft_mute_targets("alsa_output.usb", "alsa_output.usb"),
            vec!["alsa_output.usb"]
        );
        assert_eq!(
            collect_soft_mute_targets("alsa_output.usb", UPMIX_SINK_NAME),
            vec!["alsa_output.usb", UPMIX_SINK_NAME, SURROUND_51_SINK_NAME]
        );
        assert_eq!(
            collect_soft_mute_targets(SURROUND_51_SINK_NAME, UPMIX_SINK_NAME),
            vec![SURROUND_51_SINK_NAME, UPMIX_SINK_NAME]
        );
        assert_eq!(
            collect_soft_mute_targets("  ", "alsa_output.usb"),
            vec!["alsa_output.usb"]
        );
    }
}
