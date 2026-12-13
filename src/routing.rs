use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::audio;
use crate::config::SoloTarget;
use crate::midi;
use crate::osd;
use crate::state::AppContext;

pub const ROUTING_PICK_TIMEOUT: Duration = Duration::from_secs(5);
const SOLO_LONG_PRESS: Duration = Duration::from_millis(600);
const KNOB_PICK_COOLDOWN: Duration = Duration::from_millis(500);
const ROUTING_BLINK_INTERVAL: Duration = Duration::from_millis(140);

pub type SharedRouting = Arc<Mutex<RoutingState>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingPick {
    pub id: u64,
    pub solo_cc: u8,
    pub target: SoloTarget,
    pub label: String,
    pub expires_at: Instant,
}

#[derive(Debug)]
struct SoloPress {
    id: u64,
    cc: u8,
    target: SoloTarget,
    label: String,
    long_press_handled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoloReleaseAction {
    None,
    Finish,
    StartPick(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnobTurnDecision {
    CooldownIgnored,
    TogglePick(RoutingPick),
    NormalVolume,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlinkTick {
    Continue,
    Expired,
    Replaced,
}

#[derive(Default)]
pub struct RoutingState {
    next_id: u64,
    pressed_solo: Option<SoloPress>,
    active_pick: Option<RoutingPick>,
    knob_cooldowns: HashMap<u8, Instant>,
}

impl RoutingState {
    fn next_token(&mut self) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        self.next_id
    }

    #[must_use]
    pub fn active_pick_led(&self) -> Option<u8> {
        self.active_pick_led_at(Instant::now())
    }

    #[must_use]
    pub fn active_pick_led_at(&self, now: Instant) -> Option<u8> {
        self.active_pick
            .as_ref()
            .filter(|p| now < p.expires_at)
            .map(|p| p.solo_cc)
    }

    pub fn on_solo_press(&mut self, cc: u8, target: SoloTarget, label: String) -> u64 {
        let press_id = self.next_token();
        self.pressed_solo = Some(SoloPress {
            id: press_id,
            cc,
            target,
            label,
            long_press_handled: false,
        });
        press_id
    }

    pub fn on_solo_long_press(&mut self, press_id: u64) -> Option<(SoloTarget, String)> {
        let triggered = if let Some(ref mut press) = self.pressed_solo
            && press.id == press_id
            && !press.long_press_handled
        {
            press.long_press_handled = true;
            Some((press.target.clone(), press.label.clone()))
        } else {
            None
        };
        if triggered.is_some() {
            self.active_pick = None;
        }
        triggered
    }

    pub fn on_solo_release(&mut self, cc: u8, now: Instant) -> SoloReleaseAction {
        let Some(press) = self.pressed_solo.take() else {
            return SoloReleaseAction::None;
        };
        if press.cc != cc || press.long_press_handled {
            return SoloReleaseAction::None;
        }
        if self
            .active_pick
            .as_ref()
            .is_some_and(|p| p.solo_cc == cc && now < p.expires_at)
        {
            self.active_pick = None;
            SoloReleaseAction::Finish
        } else {
            let pick_id = self.next_token();
            self.active_pick = Some(RoutingPick {
                id: pick_id,
                solo_cc: cc,
                target: press.target,
                label: press.label,
                expires_at: now + ROUTING_PICK_TIMEOUT,
            });
            SoloReleaseAction::StartPick(pick_id)
        }
    }

    pub fn on_sink_knob_turn(&mut self, cc: u8, now: Instant) -> KnobTurnDecision {
        if self
            .knob_cooldowns
            .get(&cc)
            .is_some_and(|&until| now < until)
        {
            return KnobTurnDecision::CooldownIgnored;
        }
        if let Some(pick) = self.active_pick.as_mut() {
            if now < pick.expires_at {
                pick.expires_at = now + ROUTING_PICK_TIMEOUT;
                let cloned = pick.clone();
                self.knob_cooldowns.insert(cc, now + KNOB_PICK_COOLDOWN);
                return KnobTurnDecision::TogglePick(cloned);
            }
            self.active_pick = None;
        }
        KnobTurnDecision::NormalVolume
    }

    pub fn tick_routing_blink(&mut self, pick_id: u64, now: Instant) -> BlinkTick {
        match self.active_pick.as_ref() {
            Some(p) if p.id == pick_id => {
                if now >= p.expires_at {
                    self.active_pick = None;
                    BlinkTick::Expired
                } else {
                    BlinkTick::Continue
                }
            }
            _ => BlinkTick::Replaced,
        }
    }
}

#[allow(clippy::cast_possible_truncation)]
fn routing_pick_timeout_ms() -> u32 {
    ROUTING_PICK_TIMEOUT.as_millis() as u32
}

fn apply_solo_routing_reset(ctx: &AppContext, target: &SoloTarget, label: &str) {
    match target {
        SoloTarget::VirtualSink(virtual_sink) => {
            let updated = {
                let Ok(mut guard) = ctx.config.write() else {
                    return;
                };
                if !guard.set_virtual_sink_outputs(virtual_sink, Vec::new()) {
                    return;
                }
                ctx.save_config_recorded(&guard);
                let vs = guard
                    .virtual_sinks
                    .iter()
                    .find(|v| v.name == *virtual_sink)
                    .cloned();
                let all_vs = guard.virtual_sinks.clone();
                (vs, all_vs)
            };

            if let (Some(vs), all_vs) = updated {
                audio::update_virtual_sink_routing(&vs, &all_vs);
            }
            osd::trigger_routing_applied(virtual_sink, label, &[]);
            ctx.request_led_sync();
        }
        SoloTarget::MonitorBus(bus_name) => {
            let updated = {
                let Ok(mut guard) = ctx.config.write() else {
                    return;
                };
                if !guard.set_monitor_sink(None) {
                    return;
                }
                ctx.save_config_recorded(&guard);
                (
                    guard.configured_source_monitors(),
                    guard.virtual_sinks.clone(),
                )
            };

            audio::sync_active_source_monitors(&updated.0, &updated.1);
            osd::trigger_routing_applied(bus_name, label, &[]);
            ctx.request_led_sync();
        }
    }
}

fn toggle_solo_routing(ctx: &AppContext, target: &SoloTarget, label: &str, output_sink: &str) {
    let timeout_ms = routing_pick_timeout_ms();

    match target {
        SoloTarget::VirtualSink(virtual_sink) => {
            let updated = {
                let Ok(mut guard) = ctx.config.write() else {
                    return;
                };
                let Some(new_outputs) = guard.toggle_virtual_sink_output(virtual_sink, output_sink)
                else {
                    return;
                };
                ctx.save_config_recorded(&guard);
                let vs = guard
                    .virtual_sinks
                    .iter()
                    .find(|v| v.name == *virtual_sink)
                    .cloned();
                let all_vs = guard.virtual_sinks.clone();
                (vs, all_vs, new_outputs)
            };

            if let (Some(vs), all_vs, new_outputs) = updated {
                audio::update_virtual_sink_routing(&vs, &all_vs);
                osd::trigger_routing_pick(virtual_sink, label, &new_outputs, timeout_ms);
            }
            ctx.request_led_sync();
        }
        SoloTarget::MonitorBus(bus_name) => {
            let updated = {
                let Ok(mut guard) = ctx.config.write() else {
                    return;
                };
                let Some(new_outputs) = guard.toggle_monitor_sink(output_sink) else {
                    return;
                };
                ctx.save_config_recorded(&guard);
                (
                    guard.configured_source_monitors(),
                    guard.virtual_sinks.clone(),
                    new_outputs,
                )
            };

            audio::sync_active_source_monitors(&updated.0, &updated.1);
            osd::trigger_routing_pick(bus_name, label, &updated.2, timeout_ms);
            ctx.request_led_sync();
        }
    }
}

pub fn reset_all_virtual_sinks_to_default(ctx: &AppContext) {
    let all_vs = {
        let Ok(mut guard) = ctx.config.write() else {
            return;
        };
        if guard.reset_all_virtual_sink_outputs() {
            ctx.save_config_recorded(&guard);
        }
        guard.virtual_sinks.clone()
    };

    audio::sync_virtual_sinks(&all_vs);
    osd::trigger_routing_applied("", "Alle Kanäle", &[]);
    ctx.request_led_sync();
}

fn spawn_routing_blink(ctx: AppContext, pick_id: u64, solo_cc: u8) {
    thread::spawn(move || {
        let mut on = true;
        loop {
            let tick = {
                let Ok(mut guard) = ctx.routing.lock() else {
                    break;
                };
                guard.tick_routing_blink(pick_id, Instant::now())
            };

            match tick {
                BlinkTick::Continue => {}
                BlinkTick::Expired => {
                    ctx.request_led_sync();
                    break;
                }
                BlinkTick::Replaced => break,
            }

            midi::with_midi_out(&ctx.midi_out, |out| {
                midi::apply_led_states(out, &[(solo_cc, on)]);
            });
            on = !on;
            thread::sleep(ROUTING_BLINK_INTERVAL);
        }
    });
}

/// Handle a nanoKONTROL2 Solo (S) button if it belongs to a `VirtualSink` or `MonitorVolume` channel.
/// Returns `true` if the CC event was consumed by live routing.
pub fn handle_solo_button(id: u8, value: u8, ctx: &AppContext) -> bool {
    let target_info = ctx.config.read().ok().and_then(|cfg| {
        let solo_target = cfg.solo_target_for_cc(id)?;
        let (target_name, label, outputs) = match &solo_target {
            SoloTarget::VirtualSink(name) => (
                name.clone(),
                cfg.virtual_sink_label(name).to_string(),
                cfg.virtual_sink_outputs(name),
            ),
            SoloTarget::MonitorBus(name) => (
                name.clone(),
                cfg.monitor_volume_label(name),
                cfg.primary_monitor_outputs(),
            ),
        };
        Some((solo_target, target_name, label, outputs))
    });

    let Some((solo_target, target_name, label, current_outputs)) = target_info else {
        return false;
    };

    if value > 0 {
        let press_id = {
            let Ok(mut state) = ctx.routing.lock() else {
                return true;
            };
            state.on_solo_press(id, solo_target, label)
        };

        // Long press (>= 600ms) resets routing back to dynamic default (STD)
        let ctx_clone = ctx.clone();
        thread::spawn(move || {
            thread::sleep(SOLO_LONG_PRESS);
            let triggered = ctx_clone
                .routing
                .lock()
                .ok()
                .and_then(|mut state| state.on_solo_long_press(press_id));

            if let Some((target, target_label)) = triggered {
                apply_solo_routing_reset(&ctx_clone, &target, &target_label);
            }
        });
    } else {
        let action = ctx
            .routing
            .lock()
            .ok()
            .map_or(SoloReleaseAction::None, |mut state| {
                state.on_solo_release(id, Instant::now())
            });

        match action {
            SoloReleaseAction::None => {}
            SoloReleaseAction::Finish => {
                osd::trigger_routing_applied(&target_name, &label, &current_outputs);
                ctx.request_led_sync();
            }
            SoloReleaseAction::StartPick(pick_id) => {
                let timeout_ms = routing_pick_timeout_ms();
                osd::trigger_routing_pick(&target_name, &label, &current_outputs, timeout_ms);
                spawn_routing_blink(ctx.clone(), pick_id, id);
            }
        }
    }

    true
}

/// If routing-pick mode is active (or knob is in post-pick cooldown), consume the hardware sink
/// knob turn to toggle routing instead of changing volume. Returns `true` if consumed.
pub fn try_handle_sink_knob(id: u8, target: &str, ctx: &AppContext) -> bool {
    let decision = {
        let Ok(mut state) = ctx.routing.lock() else {
            return true;
        };
        state.on_sink_knob_turn(id, Instant::now())
    };

    match decision {
        KnobTurnDecision::CooldownIgnored => true,
        KnobTurnDecision::TogglePick(pick) => {
            let ctx_clone = ctx.clone();
            let target_clone = target.to_string();
            thread::spawn(move || {
                toggle_solo_routing(&ctx_clone, &pick.target, &pick.label, &target_clone);
            });
            true
        }
        KnobTurnDecision::NormalVolume => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vs_target(name: &str) -> SoloTarget {
        SoloTarget::VirtualSink(name.to_string())
    }

    #[test]
    fn test_short_press_starts_and_finishes_routing_pick() {
        let mut state = RoutingState::default();
        let t0 = Instant::now();

        state.on_solo_press(38, vs_target("mk_musik"), "Musik".to_string());
        let action = state.on_solo_release(38, t0);
        let pick_id = match action {
            SoloReleaseAction::StartPick(id) => id,
            other => panic!("expected StartPick, got {other:?}"),
        };
        assert_eq!(state.active_pick_led_at(t0), Some(38));
        assert_eq!(
            state.tick_routing_blink(pick_id, t0 + Duration::from_secs(1)),
            BlinkTick::Continue
        );

        // Second short press on same Solo button finishes pick mode
        state.on_solo_press(38, vs_target("mk_musik"), "Musik".to_string());
        assert_eq!(
            state.on_solo_release(38, t0 + Duration::from_secs(2)),
            SoloReleaseAction::Finish
        );
        assert_eq!(state.active_pick_led_at(t0 + Duration::from_secs(2)), None);
        assert_eq!(
            state.tick_routing_blink(pick_id, t0 + Duration::from_secs(2)),
            BlinkTick::Replaced
        );
    }

    #[test]
    fn test_long_press_resets_and_suppresses_release() {
        let mut state = RoutingState::default();
        let t0 = Instant::now();

        // Start a pick first so we verify long-press clears it
        state.on_solo_press(38, vs_target("mk_musik"), "Musik".to_string());
        assert!(matches!(
            state.on_solo_release(38, t0),
            SoloReleaseAction::StartPick(_)
        ));

        let pid = state.on_solo_press(38, vs_target("mk_musik"), "Musik".to_string());
        // Wrong press ID does nothing
        assert_eq!(state.on_solo_long_press(pid.wrapping_add(99)), None);

        let triggered = state.on_solo_long_press(pid);
        assert_eq!(triggered, Some((vs_target("mk_musik"), "Musik".to_string())));
        assert_eq!(state.active_pick_led_at(t0), None);
        // Second firing for same press_id is ignored
        assert_eq!(state.on_solo_long_press(pid), None);

        // Release after long press is a no-op
        assert_eq!(
            state.on_solo_release(38, t0 + Duration::from_secs(1)),
            SoloReleaseAction::None
        );
    }

    #[test]
    fn test_knob_turn_toggles_pick_extends_timeout_and_enforces_cooldown() {
        let mut state = RoutingState::default();
        let t0 = Instant::now();

        state.on_solo_press(34, vs_target("mk_media"), "Media".to_string());
        let SoloReleaseAction::StartPick(pick_id) = state.on_solo_release(34, t0) else {
            panic!("expected StartPick");
        };

        let t1 = t0 + Duration::from_secs(4);
        match state.on_sink_knob_turn(16, t1) {
            KnobTurnDecision::TogglePick(pick) => {
                assert_eq!(pick.id, pick_id);
                assert_eq!(pick.target, vs_target("mk_media"));
                assert_eq!(pick.expires_at, t1 + ROUTING_PICK_TIMEOUT);
            }
            other => panic!("expected TogglePick, got {other:?}"),
        }

        // Immediate subsequent turn on same knob is suppressed by cooldown
        assert_eq!(
            state.on_sink_knob_turn(16, t1 + Duration::from_millis(100)),
            KnobTurnDecision::CooldownIgnored
        );

        // After cooldown expires (but still inside extended pick window), knob toggles again
        let t2 = t1 + KNOB_PICK_COOLDOWN + Duration::from_millis(1);
        assert!(matches!(
            state.on_sink_knob_turn(16, t2),
            KnobTurnDecision::TogglePick(_)
        ));

        // After pick window expires, knob returns to normal volume control
        let t3 = t2 + ROUTING_PICK_TIMEOUT + Duration::from_millis(1);
        assert_eq!(state.on_sink_knob_turn(16, t3), KnobTurnDecision::NormalVolume);
        assert_eq!(state.active_pick_led_at(t3), None);
    }

    #[test]
    fn test_routing_blink_expiration_clears_pick() {
        let mut state = RoutingState::default();
        let t0 = Instant::now();

        state.on_solo_press(33, SoloTarget::MonitorBus("mk_monitor".to_string()), "Monitor".to_string());
        let SoloReleaseAction::StartPick(pick_id) = state.on_solo_release(33, t0) else {
            panic!("expected StartPick");
        };

        let expired_at = t0 + ROUTING_PICK_TIMEOUT;
        assert_eq!(state.active_pick_led_at(expired_at), None);
        assert_eq!(state.tick_routing_blink(pick_id, expired_at), BlinkTick::Expired);
        assert_eq!(state.tick_routing_blink(pick_id, expired_at), BlinkTick::Replaced);
    }
}
