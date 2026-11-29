use std::process::Command;

use crate::config::matches_target;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkInputInfo {
    pub id: u32,
    pub corked: bool,
    pub muted: bool,
    pub text: String,
}

impl SinkInputInfo {
    #[must_use]
    pub fn matches(&self, target: &str) -> bool {
        matches_target(&self.text, target)
    }
}

fn pactl_output(args: &[&str]) -> Option<String> {
    let out = Command::new("pactl").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn pactl_run(args: &[&str]) {
    let _ = Command::new("pactl").args(args).status();
}

/// Parse `pactl list sink-inputs` output into structured entries.
#[must_use]
pub fn parse_sink_inputs(output: &str) -> Vec<SinkInputInfo> {
    let mut result = Vec::new();
    let mut current_id: Option<u32> = None;
    let mut current_corked = false;
    let mut current_muted = false;
    let mut current_text = String::new();

    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(id_str) = trimmed.strip_prefix("Sink Input #") {
            if let Some(id) = current_id {
                result.push(SinkInputInfo {
                    id,
                    corked: current_corked,
                    muted: current_muted,
                    text: current_text.to_lowercase(),
                });
            }
            current_id = id_str.parse().ok();
            current_corked = false;
            current_muted = false;
            current_text.clear();
        } else if current_id.is_some() {
            if trimmed.starts_with("Corked:") {
                current_corked = trimmed.contains("yes");
            } else if trimmed.starts_with("Mute:") {
                current_muted = trimmed.contains("yes");
            }
            current_text.push_str(line);
            current_text.push('\n');
        }
    }

    if let Some(id) = current_id {
        result.push(SinkInputInfo {
            id,
            corked: current_corked,
            muted: current_muted,
            text: current_text.to_lowercase(),
        });
    }

    result
}

/// Fetch and parse all current sink inputs from `pactl`.
#[must_use]
pub fn get_sink_inputs() -> Vec<SinkInputInfo> {
    pactl_output(&["list", "sink-inputs"])
        .map(|out| parse_sink_inputs(&out))
        .unwrap_or_default()
}

/// Check if an app is emitting audio using a pre-fetched slice of sink inputs.
#[must_use]
pub fn is_app_emitting_audio_in(inputs: &[SinkInputInfo], target: &str) -> bool {
    inputs
        .iter()
        .any(|input| !input.corked && input.matches(target))
}

/// Check if an app is muted using a pre-fetched slice of sink inputs.
#[must_use]
pub fn is_app_muted_in(inputs: &[SinkInputInfo], target: &str) -> bool {
    inputs
        .iter()
        .find(|input| input.matches(target))
        .is_some_and(|input| input.muted)
}

/// Set volume for all sink-inputs matching `target`.
pub fn set_app_volume(target: &str, percent: i32) {
    let pct = format!("{percent}%");
    for input in get_sink_inputs() {
        if input.matches(target) {
            let id_str = input.id.to_string();
            pactl_run(&["set-sink-input-volume", &id_str, &pct]);
        }
    }
}

/// Toggle mute for the first sink-input matching `target`.
pub fn toggle_app_mute(target: &str) {
    let inputs = get_sink_inputs();
    if let Some(matching) = inputs.iter().find(|input| input.matches(target)) {
        let id_str = matching.id.to_string();
        pactl_run(&["set-sink-input-mute", &id_str, "toggle"]);
    }
}

/// Set volume of a sink (output) or source (input/mic).
pub fn set_device_volume(is_source: bool, target: &str, percent: i32) {
    let cmd = if is_source {
        "set-source-volume"
    } else {
        "set-sink-volume"
    };
    let pct = format!("{percent}%");
    pactl_run(&[cmd, target, &pct]);
}

/// Check if a sink or source is muted.
#[must_use]
pub fn is_device_muted(is_source: bool, target: &str) -> bool {
    let cmd = if is_source {
        "get-source-mute"
    } else {
        "get-sink-mute"
    };
    pactl_output(&[cmd, target]).is_some_and(|out| out.contains("yes"))
}

/// Toggle mute for a sink or source.
pub fn toggle_device_mute(is_source: bool, target: &str) {
    let cmd = if is_source {
        "set-source-mute"
    } else {
        "set-sink-mute"
    };
    pactl_run(&[cmd, target, "toggle"]);
}

/// Choose the next candidate sink from `pactl list short sinks` output (excluding HDMI and `EasyEffects`).
#[must_use]
pub fn select_next_default_sink(current_sink: &str, sinks_output: &str) -> Option<String> {
    let candidate_sinks: Vec<&str> = sinks_output
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            !lower.contains("hdmi") && !lower.contains("easyeffects")
        })
        .collect();

    if candidate_sinks.is_empty() {
        return None;
    }

    let current_idx = candidate_sinks
        .iter()
        .position(|&s| s == current_sink)
        .unwrap_or(0);
    let next_sink = candidate_sinks[(current_idx + 1) % candidate_sinks.len()];
    Some(next_sink.to_string())
}

/// Cycle to the next default audio sink (excluding HDMI and `EasyEffects`).
pub fn switch_next_default_sink() {
    let current_sink = pactl_output(&["get-default-sink"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let sinks_output = pactl_output(&["list", "short", "sinks"]).unwrap_or_default();

    if let Some(next_sink) = select_next_default_sink(&current_sink, &sinks_output) {
        pactl_run(&["set-default-sink", &next_sink]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_SINK_INPUTS: &str = "\
Sink Input #42
\tDriver: PipeWire
\tCorked: no
\tMute: yes
\tProperties:
\t\tapplication.name = \"Spotify\"

Sink Input #99
\tDriver: PipeWire
\tCorked: yes
\tMute: no
\tProperties:
\t\tapplication.name = \"Vivaldi\"
";

    #[test]
    fn test_parse_sink_inputs() {
        let inputs = parse_sink_inputs(SAMPLE_SINK_INPUTS);
        assert_eq!(inputs.len(), 2);

        assert_eq!(inputs[0].id, 42);
        assert!(!inputs[0].corked);
        assert!(inputs[0].muted);
        assert!(inputs[0].matches("spotify"));

        assert_eq!(inputs[1].id, 99);
        assert!(inputs[1].corked);
        assert!(!inputs[1].muted);
        assert!(inputs[1].matches("vivaldi|firefox"));
    }

    #[test]
    fn test_app_state_queries() {
        let inputs = parse_sink_inputs(SAMPLE_SINK_INPUTS);
        assert!(is_app_emitting_audio_in(&inputs, "spotify"));
        assert!(!is_app_emitting_audio_in(&inputs, "vivaldi|firefox"));
        assert!(is_app_muted_in(&inputs, "spotify"));
        assert!(!is_app_muted_in(&inputs, "vivaldi"));
        assert!(!is_app_muted_in(&inputs, "nonexistent"));
    }

    #[test]
    fn test_select_next_default_sink() {
        let sinks = "\
1\talsa_output.pci.analog-stereo\tPipeWire\ts32le 2ch 48000Hz\tRUNNING
2\talsa_output.pci.hdmi-stereo\tPipeWire\ts32le 2ch 48000Hz\tSUSPENDED
3\teasyeffects_sink\tPipeWire\tfloat32le 2ch 48000Hz\tIDLE
4\talsa_output.usb.analog-stereo\tPipeWire\ts16le 2ch 48000Hz\tIDLE
";

        assert_eq!(
            select_next_default_sink("alsa_output.pci.analog-stereo", sinks),
            Some("alsa_output.usb.analog-stereo".to_string())
        );
        assert_eq!(
            select_next_default_sink("alsa_output.usb.analog-stereo", sinks),
            Some("alsa_output.pci.analog-stereo".to_string())
        );
        assert_eq!(
            select_next_default_sink("unknown_sink", sinks),
            Some("alsa_output.usb.analog-stereo".to_string())
        );
        assert_eq!(select_next_default_sink("anything", ""), None);
    }
}
