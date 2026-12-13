use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::config::VirtualSinkConfig;

use super::cmd::{cmd_run, get_default_sink, get_sink_id_map, pactl_run};
use super::parse::{ModuleInfo, SinkInputInfo, extract_arg_value, resolve_live_sink_name};
use super::routing::with_soft_mute;
use super::virtual_sinks::{PROP_LOOPBACK_PREFIX, reroute_dynamic_loopbacks_to_default};

pub const UPMIX_SINK_NAME: &str = "Stereo_to_5.1";
pub const SURROUND_51_SINK_NAME: &str = "alsa_output.pci-0000_0d_00.4.iec958-ac3-surround-51";

const UPMIX_SERVICE_NAME: &str = "pipewire-upmix.service";
const UPMIX_READY_POLL_ATTEMPTS: usize = 20;
const UPMIX_READY_POLL_INTERVAL: Duration = Duration::from_millis(100);

static UPMIX_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Check whether 5.1 Upmix (`Stereo_to_5.1`) is currently active for virtual sinks routed to 5.1.
#[must_use]
pub fn is_upmix_active() -> bool {
    UPMIX_ACTIVE.load(Ordering::Relaxed)
}

pub(super) fn set_upmix_active(active: bool) {
    UPMIX_ACTIVE.store(active, Ordering::Relaxed);
}

#[must_use]
pub(super) fn is_surround_51_sink(sink_name: &str) -> bool {
    sink_name.eq_ignore_ascii_case(SURROUND_51_SINK_NAME)
        || sink_name
            .to_ascii_lowercase()
            .contains("iec958-ac3-surround-51")
}

#[must_use]
fn is_upmix_sink_available(sink_ids: &HashMap<String, u32>) -> bool {
    sink_ids
        .keys()
        .any(|k| k.eq_ignore_ascii_case(UPMIX_SINK_NAME))
}

/// Map a target sink name to `Stereo_to_5.1` when 5.1 Upmix is active and the target is the 5.1 sink;
/// all other sinks (e.g. stereo speakers, USB headphones) remain untouched.
#[must_use]
pub(super) fn resolve_effective_sink(sink_name: &str, upmix_active: bool) -> &str {
    if upmix_active && is_surround_51_sink(sink_name) {
        UPMIX_SINK_NAME
    } else {
        sink_name
    }
}

/// Resolve the effective PipeWire output sinks for a fixed-output virtual sink.
/// When 5.1 Upmix (`Stereo_to_5.1`) is active, manual routes to the 5.1 sink transparently
/// target `Stereo_to_5.1` while keeping the underlying 5.1 sink configured in `config.json`.
#[must_use]
pub(super) fn resolve_fixed_output_sinks<'a>(
    outputs: &'a [String],
    upmix_active: bool,
) -> Vec<&'a str> {
    let mut resolved: Vec<&'a str> = Vec::with_capacity(outputs.len());
    for output_sink in outputs {
        let effective = resolve_effective_sink(output_sink.as_str(), upmix_active);
        if !resolved.iter().any(|s| s.eq_ignore_ascii_case(effective)) {
            resolved.push(effective);
        }
    }
    resolved
}

#[must_use]
pub(super) fn resolve_fixed_output_sinks_live<'a>(
    outputs: &'a [String],
    upmix_active: bool,
    sink_ids: &'a HashMap<String, u32>,
) -> Vec<&'a str> {
    let mut resolved: Vec<&'a str> = Vec::with_capacity(outputs.len());
    for effective in resolve_fixed_output_sinks(outputs, upmix_active) {
        let live = resolve_live_sink_name(effective, sink_ids);
        if !resolved.iter().any(|s| s.eq_ignore_ascii_case(live)) {
            resolved.push(live);
        }
    }
    resolved
}

/// Detect whether any existing MidiKontrol loopback is currently routed through `Stereo_to_5.1`,
/// checking both the static module arguments and the live sink-input assignment (which changes
/// independently when moved via `pactl move-sink-input`).
#[must_use]
pub(super) fn detect_upmix_from_loopbacks(
    modules: &[ModuleInfo],
    sink_inputs: &[SinkInputInfo],
    sink_ids: &HashMap<String, u32>,
) -> bool {
    let upmix_sink_id = sink_ids
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(UPMIX_SINK_NAME))
        .map(|(_, &id)| id);

    let loopback_ids: HashSet<u32> = modules
        .iter()
        .filter(|m| m.name == "module-loopback" && m.args.contains(PROP_LOOPBACK_PREFIX))
        .map(|m| m.id)
        .collect();

    if let Some(upmix_id) = upmix_sink_id
        && sink_inputs.iter().any(|si| {
            si.owner_module
                .is_some_and(|mid| loopback_ids.contains(&mid))
                && si.sink == Some(upmix_id)
        })
    {
        return true;
    }

    modules.iter().any(|m| {
        loopback_ids.contains(&m.id)
            && extract_arg_value(&m.args, "sink")
                .is_some_and(|s| s.eq_ignore_ascii_case(UPMIX_SINK_NAME))
    })
}

/// Toggle 5.1 Upmix (`Stereo_to_5.1`) for virtual sinks configured to output to the 5.1 sink,
/// without changing the system default sink.
/// Starts `pipewire-upmix.service` on demand if `Stereo_to_5.1` does not exist yet.
/// Returns `(upmix_now_active, target_sink_name)`.
pub fn toggle_upmix(virtual_sinks: &[VirtualSinkConfig]) -> (bool, String) {
    let mute_targets = vec![
        SURROUND_51_SINK_NAME.to_string(),
        UPMIX_SINK_NAME.to_string(),
    ];

    if is_upmix_active() {
        set_upmix_active(false);
        let reset_default_from_upmix = get_default_sink()
            .is_some_and(|s| s.eq_ignore_ascii_case(UPMIX_SINK_NAME))
            && get_sink_id_map().contains_key(SURROUND_51_SINK_NAME);
        with_soft_mute(&mute_targets, || {
            if reset_default_from_upmix {
                pactl_run(&["set-default-sink", SURROUND_51_SINK_NAME]);
            }
            reroute_dynamic_loopbacks_to_default(virtual_sinks);
        });
        return (false, SURROUND_51_SINK_NAME.to_string());
    }

    let mut upmix_ready = is_upmix_sink_available(&get_sink_id_map());
    if !upmix_ready {
        let _ = cmd_run("systemctl", &["--user", "start", UPMIX_SERVICE_NAME]);
        for _ in 0..UPMIX_READY_POLL_ATTEMPTS {
            std::thread::sleep(UPMIX_READY_POLL_INTERVAL);
            if is_upmix_sink_available(&get_sink_id_map()) {
                upmix_ready = true;
                break;
            }
        }
    }

    if upmix_ready {
        set_upmix_active(true);
        with_soft_mute(&mute_targets, || {
            reroute_dynamic_loopbacks_to_default(virtual_sinks);
        });
        return (true, UPMIX_SINK_NAME.to_string());
    }

    (false, SURROUND_51_SINK_NAME.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_fixed_output_sinks_with_upmix() {
        let only_51 = vec![SURROUND_51_SINK_NAME.to_string()];
        assert_eq!(
            resolve_fixed_output_sinks(&only_51, false),
            vec![SURROUND_51_SINK_NAME]
        );
        assert_eq!(
            resolve_fixed_output_sinks(&only_51, true),
            vec![UPMIX_SINK_NAME]
        );

        let mixed = vec![
            "alsa_output.usb.analog-stereo".to_string(),
            SURROUND_51_SINK_NAME.to_string(),
        ];
        assert_eq!(
            resolve_fixed_output_sinks(&mixed, false),
            vec!["alsa_output.usb.analog-stereo", SURROUND_51_SINK_NAME]
        );
        assert_eq!(
            resolve_fixed_output_sinks(&mixed, true),
            vec!["alsa_output.usb.analog-stereo", UPMIX_SINK_NAME]
        );

        let headphones_only = vec!["alsa_output.usb.analog-stereo".to_string()];
        assert_eq!(
            resolve_fixed_output_sinks(&headphones_only, true),
            vec!["alsa_output.usb.analog-stereo"]
        );

        let dedup = vec![
            SURROUND_51_SINK_NAME.to_string(),
            UPMIX_SINK_NAME.to_string(),
        ];
        assert_eq!(
            resolve_fixed_output_sinks(&dedup, true),
            vec![UPMIX_SINK_NAME]
        );
    }

    #[test]
    fn test_resolve_fixed_output_sinks_live_resolves_prefixes() {
        let mut sink_ids = HashMap::new();
        sink_ids.insert(
            "alsa_output.pci-0000_0b_00.1.hdmi-stereo-extra3".to_string(),
            10,
        );
        sink_ids.insert(UPMIX_SINK_NAME.to_string(), 35);

        let outputs = vec![
            "alsa_output.pci-0000_0b_00.1.hdmi-stereo".to_string(),
            SURROUND_51_SINK_NAME.to_string(),
        ];
        assert_eq!(
            resolve_fixed_output_sinks_live(&outputs, true, &sink_ids),
            vec![
                "alsa_output.pci-0000_0b_00.1.hdmi-stereo-extra3",
                UPMIX_SINK_NAME
            ]
        );
    }

    #[test]
    fn test_resolve_effective_sink_isolates_non_51_default_sinks() {
        let speakers = "alsa_output.pci-0000_0d_00.4.analog-stereo";
        // Dynamic virtual sink on Speakers stays on Speakers even when 5.1 Upmix is active
        assert_eq!(resolve_effective_sink(speakers, false), speakers);
        assert_eq!(resolve_effective_sink(speakers, true), speakers);

        // Dynamic or fixed virtual sink targeting 5.1 transparently routes via Stereo_to_5.1 when Upmix is active
        assert_eq!(
            resolve_effective_sink(SURROUND_51_SINK_NAME, false),
            SURROUND_51_SINK_NAME
        );
        assert_eq!(
            resolve_effective_sink(SURROUND_51_SINK_NAME, true),
            UPMIX_SINK_NAME
        );
    }

    #[test]
    fn test_detect_upmix_from_moved_loopback_sink_input() {
        let modules = vec![ModuleInfo {
            id: 536870927,
            name: "module-loopback".to_string(),
            args: format!(
                "source=mk_musik.monitor sink={SURROUND_51_SINK_NAME} midikontrol.loopback=mk_musik midikontrol.routing=fixed"
            ),
        }];
        let mut sink_ids = HashMap::new();
        sink_ids.insert(UPMIX_SINK_NAME.to_string(), 35);
        sink_ids.insert(SURROUND_51_SINK_NAME.to_string(), 74);

        let moved_inputs = vec![SinkInputInfo {
            id: 545116,
            sink: Some(35),
            owner_module: Some(536870927),
            corked: false,
            text: "application.name = \"midikontrol\"".to_string(),
        }];
        assert!(detect_upmix_from_loopbacks(
            &modules,
            &moved_inputs,
            &sink_ids
        ));

        let unmoved_inputs = vec![SinkInputInfo {
            id: 545116,
            sink: Some(74),
            owner_module: Some(536870927),
            corked: false,
            text: "application.name = \"midikontrol\"".to_string(),
        }];
        assert!(!detect_upmix_from_loopbacks(
            &modules,
            &unmoved_inputs,
            &sink_ids
        ));
    }

    #[test]
    fn test_detect_upmix_from_static_module_args() {
        let mk_upmix = vec![ModuleInfo {
            id: 10,
            name: "module-loopback".to_string(),
            args: format!(
                "source=mk_musik.monitor sink={UPMIX_SINK_NAME} midikontrol.loopback=mk_musik"
            ),
        }];
        assert!(detect_upmix_from_loopbacks(&mk_upmix, &[], &HashMap::new()));

        let foreign_upmix = vec![ModuleInfo {
            id: 11,
            name: "module-loopback".to_string(),
            args: format!("source=other.monitor sink={UPMIX_SINK_NAME}"),
        }];
        assert!(!detect_upmix_from_loopbacks(
            &foreign_upmix,
            &[],
            &HashMap::new()
        ));
    }

    #[test]
    fn test_is_surround_51_sink_and_availability() {
        assert!(is_surround_51_sink(SURROUND_51_SINK_NAME));
        assert!(is_surround_51_sink(
            "alsa_output.pci-0000_01_00.0.iec958-ac3-surround-51"
        ));
        assert!(!is_surround_51_sink("alsa_output.pci.analog-stereo"));

        let mut sinks = HashMap::new();
        assert!(!is_upmix_sink_available(&sinks));
        sinks.insert("stereo_to_5.1".to_string(), 9);
        assert!(is_upmix_sink_available(&sinks));
    }
}
