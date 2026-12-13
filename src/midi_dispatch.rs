use std::collections::HashMap;
use std::thread;

use crate::audio;
use crate::config::{Mapping, MediaAction, VirtualSinkConfig};
use crate::midi::{self, midi_to_volume};
use crate::osd;
use crate::routing;
use crate::slider::SliderCommandParams;
use crate::state::{AppContext, spawn_shell_command};

pub fn volume_changed(last_vols: &mut HashMap<u8, i32>, id: u8, vol: i32) -> bool {
    if last_vols.get(&id) == Some(&vol) {
        return false;
    }
    last_vols.insert(id, vol);
    true
}

fn handle_media_action(
    id: u8,
    action: MediaAction,
    default_sink_ctx: Option<(Vec<VirtualSinkConfig>, Vec<String>)>,
    ctx: &AppContext,
) {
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
            let ctx_clone = ctx.clone();
            thread::spawn(move || {
                routing::reset_all_virtual_sinks_to_default(&ctx_clone);
            });
        }
        MediaAction::ToggleUpmix => {
            let ctx_clone = ctx.clone();
            thread::spawn(move || {
                let virtual_sinks = ctx_clone
                    .config
                    .read()
                    .map(|g| g.virtual_sinks.clone())
                    .unwrap_or_default();

                let (active, target_sink) = audio::toggle_upmix(&virtual_sinks);
                let label = if active {
                    "5.1 Upmix".to_string()
                } else {
                    ctx_clone
                        .config
                        .read()
                        .ok()
                        .and_then(|g| g.sink_label(&target_sink))
                        .unwrap_or_else(|| "5.1".to_string())
                };

                ctx_clone.set_led_if_not_overridden(id, active);
                osd::trigger_upmix_toggle(active, &target_sink, &label);
                ctx_clone.request_led_sync();
            });
        }
        _ => ctx.dbus.send_mpris_action(action),
    }
}

fn handle_command_mapping(
    id: u8,
    value: u8,
    target: String,
    release_target: Option<String>,
    label: Option<String>,
    ctx: &AppContext,
) {
    if value > 0 {
        if !target.trim().is_empty() {
            spawn_shell_command(target);
        }
        if release_target
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            ctx.set_led_if_not_overridden(id, true);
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
        if !ctx.led_overrides.is_overridden(id) {
            let is_static = ctx
                .config
                .read()
                .is_ok_and(|cfg| cfg.is_static_led(id));
            midi::with_midi_out(&ctx.midi_out, |out| midi::set_led(out, id, is_static));
        }
    }
}

pub fn handle_midi_cc(id: u8, value: u8, ctx: &AppContext, last_vols: &mut HashMap<u8, i32>) {
    if routing::handle_solo_button(id, value, ctx) {
        return;
    }

    let (mapping, label_for_vs, default_sink_ctx) = {
        let Ok(guard) = ctx.config.read() else {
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
        let sink_ctx = if matches!(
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
        (m, label, sink_ctx)
    };

    match mapping {
        Mapping::Sink { target, .. } => {
            if routing::try_handle_sink_knob(id, &target, ctx) {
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
            ctx.request_led_sync();
        }
        Mapping::MuteVirtualSink { target } if value > 0 => {
            audio::toggle_device_mute(false, &target);
            osd::trigger_virtual_sink(
                &target,
                label_for_vs.as_deref().unwrap_or(&target),
                -1,
            );
            ctx.request_led_sync();
        }
        Mapping::MuteSource { target } if value > 0 => {
            audio::toggle_device_mute(true, &target);
            let muted = audio::is_device_muted(true, &target);
            osd::trigger_source_mute(&target, muted);
            ctx.request_led_sync();
        }
        Mapping::MonitorSource {
            target,
            monitor_sink,
            label,
        } if value > 0 => {
            let virtual_sinks = ctx
                .config
                .read()
                .map(|g| g.virtual_sinks.clone())
                .unwrap_or_default();
            let active =
                audio::toggle_source_monitor(&target, monitor_sink.as_deref(), &virtual_sinks);
            ctx.set_led_if_not_overridden(id, midi::monitor_led_state(id, active));
            osd::trigger_source_monitor(
                &target,
                label.as_deref().unwrap_or(""),
                monitor_sink.as_deref(),
                active,
            );
            ctx.request_led_sync();
        }
        Mapping::Media { .. } if value > 0 => {
            if let Some(action) = mapping.media_action() {
                handle_media_action(id, action, default_sink_ctx, ctx);
            }
        }
        Mapping::Command {
            target,
            release_target,
            label,
        } => handle_command_mapping(id, value, target, release_target, label, ctx),
        Mapping::SliderCommand {
            target,
            min,
            max,
            debounce_ms,
            label,
            unit,
            show_osd,
        } => {
            ctx.slider.dispatch(&SliderCommandParams {
                cc_id: id,
                midi_val: value,
                target: &target,
                min,
                max,
                debounce_ms,
                label: label.as_deref(),
                unit: unit.as_deref(),
                show_osd,
            });
        }
        _ => {}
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
