use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    PlayPause,
    Stop,
    Previous,
    Next,
    DefaultSink,
    DefaultSinkPrev,
    ResetVirtualSinks,
    ToggleUpmix,
    Unknown,
}

impl MediaAction {
    #[must_use]
    pub fn from_target(target: &str) -> Self {
        match target.trim().to_ascii_lowercase().as_str() {
            "play" | "playpause" => Self::PlayPause,
            "stop" => Self::Stop,
            "prev" | "previous" => Self::Previous,
            "next" => Self::Next,
            "defaultsink" | "defaultsink_next" => Self::DefaultSink,
            "defaultsink_prev" => Self::DefaultSinkPrev,
            "reset_virtual_sinks" => Self::ResetVirtualSinks,
            "toggle_upmix" | "upmix" => Self::ToggleUpmix,
            _ => Self::Unknown,
        }
    }
}

#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChannelLayout {
    #[default]
    #[serde(rename = "stereo")]
    Stereo,
    #[serde(rename = "5.1")]
    Surround51,
}

impl ChannelLayout {
    #[must_use]
    pub const fn is_stereo(&self) -> bool {
        matches!(self, Self::Stereo)
    }

    #[must_use]
    pub const fn channel_map(self) -> &'static str {
        match self {
            Self::Stereo => "front-left,front-right",
            Self::Surround51 => "front-left,front-right,rear-left,rear-right,front-center,lfe",
        }
    }
}

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
pub struct VirtualSinkConfig {
    /// PipeWire/PulseAudio sink name (e.g. `mk_musik`).
    pub name: String,
    /// Human-readable description shown in KDE/pavucontrol and the OSD (e.g. `Musik`).
    pub label: String,
    /// Audio channel layout (`"stereo"` default, or `"5.1"` for discrete 6-channel surround).
    #[serde(default, skip_serializing_if = "ChannelLayout::is_stereo")]
    pub channels: ChannelLayout,
    /// Optional fixed hardware output sink names (Voicemeeter A1/A2 style).
    /// When empty, audio routes dynamically to the current system default sink.
    #[serde(default)]
    pub outputs: Vec<String>,
    /// Optional app name matchers (e.g. `["spotify", "mpv"]`) for automatic routing.
    #[serde(default)]
    pub apps: Vec<String>,
}

impl VirtualSinkConfig {
    /// Check whether a pre-lowercased sink-input text matches any configured auto-routing rule.
    #[must_use]
    pub fn matches_app(&self, haystack_lower: &str) -> bool {
        self.apps
            .iter()
            .any(|pattern| matches_target(haystack_lower, pattern))
    }

    #[must_use]
    pub fn is_dynamic(&self) -> bool {
        self.outputs.is_empty()
    }
}

pub const DEFAULT_MONITOR_BUS_SINK: &str = "mk_monitor";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoloTarget {
    VirtualSink(String),
    MonitorBus(String),
}

fn default_monitor_bus_sink() -> String {
    DEFAULT_MONITOR_BUS_SINK.to_string()
}

const fn default_slider_max() -> i32 {
    100
}

const fn default_slider_debounce_ms() -> u64 {
    80
}

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "type")]
pub enum Mapping {
    Sink {
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    VirtualSink {
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blink_led: Option<u8>,
    },
    Source {
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    MuteSink {
        target: String,
    },
    MuteVirtualSink {
        target: String,
    },
    MuteSource {
        target: String,
    },
    MonitorSource {
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        monitor_sink: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    MonitorVolume {
        #[serde(default = "default_monitor_bus_sink")]
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blink_led: Option<u8>,
    },
    Media {
        target: String,
    },
    Command {
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        release_target: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    SliderCommand {
        target: String,
        #[serde(default)]
        min: i32,
        #[serde(default = "default_slider_max")]
        max: i32,
        #[serde(default = "default_slider_debounce_ms")]
        debounce_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
        #[serde(default = "default_true")]
        show_osd: bool,
    },
}

impl Mapping {
    #[must_use]
    pub fn media_action(&self) -> Option<MediaAction> {
        if let Self::Media { target } = self {
            Some(MediaAction::from_target(target))
        } else {
            None
        }
    }
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct Config {
    #[serde(default = "default_true")]
    pub enable_blinking: bool,
    #[serde(default)]
    pub static_leds: Vec<u8>,
    #[serde(default)]
    pub virtual_sinks: Vec<VirtualSinkConfig>,
    #[serde(default)]
    pub mappings: HashMap<u8, Mapping>,
}

const fn default_true() -> bool {
    true
}

const SOLO_CC_BASE: u8 = 32;
const SOLO_CC_END: u8 = 39;

impl Config {
    #[must_use]
    pub fn find_config_path() -> Option<PathBuf> {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            let p = Path::new(&xdg).join("midicontrol").join("config.json");
            if p.exists() {
                return Some(p);
            }
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.is_empty()
        {
            let p = Path::new(&home)
                .join(".config")
                .join("midicontrol")
                .join("config.json");
            if p.exists() {
                return Some(p);
            }
        }
        let local = Path::new("config.json");
        if local.exists() {
            return Some(local.to_path_buf());
        }
        None
    }

    pub fn load_from_path(path: &Path) -> Result<Self, Box<dyn Error>> {
        let content = fs::read_to_string(path)?;
        let config: Self = serde_json::from_str(&content)?;
        Ok(config)
    }

    pub fn load() -> Result<Self, Box<dyn Error>> {
        let path = Self::find_config_path().ok_or(
            "Konfigurationsdatei (config.json) konnte in ~/.config/midicontrol/ nicht gefunden werden.",
        )?;
        Self::load_from_path(&path)
    }

    pub fn save(&self) -> Result<(), Box<dyn Error>> {
        let path = Self::find_config_path().ok_or(
            "Konfigurationsdatei (config.json) konnte zum Speichern nicht gefunden werden.",
        )?;
        let mut json = serde_json::to_string_pretty(self)?;
        json.push('\n');
        fs::write(&path, json)?;
        Ok(())
    }

    pub fn toggle_virtual_sink_output(&mut self, sink_name: &str, output_sink: &str) -> Option<Vec<String>> {
        let vs = self.virtual_sinks.iter_mut().find(|vs| vs.name == sink_name)?;
        if let Some(pos) = vs.outputs.iter().position(|o| o == output_sink) {
            vs.outputs.remove(pos);
        } else {
            vs.outputs.push(output_sink.to_string());
        }
        Some(vs.outputs.clone())
    }

    #[must_use]
    pub fn virtual_sink_outputs(&self, sink_name: &str) -> Vec<String> {
        self.virtual_sinks
            .iter()
            .find(|vs| vs.name == sink_name)
            .map(|vs| vs.outputs.clone())
            .unwrap_or_default()
    }

    pub fn set_virtual_sink_outputs(&mut self, sink_name: &str, outputs: Vec<String>) -> bool {
        if let Some(vs) = self.virtual_sinks.iter_mut().find(|vs| vs.name == sink_name) {
            vs.outputs = outputs;
            true
        } else {
            false
        }
    }

    pub fn reset_all_virtual_sink_outputs(&mut self) -> bool {
        let mut changed = false;
        for vs in &mut self.virtual_sinks {
            if !vs.outputs.is_empty() {
                vs.outputs.clear();
                changed = true;
            }
        }
        changed
    }

    /// Map a nanoKONTROL2 Solo (S) button (CC 32..=39) to the `VirtualSink` on the corresponding
    /// channel fader (CC 0..=7), unless the S button has an explicit mapping of its own.
    #[cfg(test)]
    #[must_use]
    pub fn virtual_sink_for_solo_cc(&self, cc: u8) -> Option<&str> {
        let fader_cc = self.unmapped_solo_fader_cc(cc)?;
        match self.mappings.get(&fader_cc) {
            Some(Mapping::VirtualSink { target, .. }) => Some(target.as_str()),
            _ => None,
        }
    }

    fn unmapped_solo_fader_cc(&self, cc: u8) -> Option<u8> {
        if !(SOLO_CC_BASE..=SOLO_CC_END).contains(&cc) || self.mappings.contains_key(&cc) {
            return None;
        }
        Some(cc - SOLO_CC_BASE)
    }

    /// Map a nanoKONTROL2 Solo (S) button (CC 32..=39) to either a `VirtualSink` or a `MonitorVolume`
    /// bus on the corresponding channel fader (CC 0..=7), unless the S button has an explicit mapping.
    #[must_use]
    pub fn solo_target_for_cc(&self, cc: u8) -> Option<SoloTarget> {
        let fader_cc = self.unmapped_solo_fader_cc(cc)?;
        match self.mappings.get(&fader_cc) {
            Some(Mapping::VirtualSink { target, .. }) => {
                Some(SoloTarget::VirtualSink(target.clone()))
            }
            Some(Mapping::MonitorVolume { target, .. }) => {
                Some(SoloTarget::MonitorBus(target.clone()))
            }
            _ => None,
        }
    }

    #[must_use]
    pub fn sink_label(&self, target_sink: &str) -> Option<String> {
        self.mappings.values().find_map(|m| match m {
            Mapping::Sink { target, label } if target == target_sink => label.clone(),
            _ => None,
        })
    }

    #[must_use]
    pub fn monitor_volume_label(&self, target: &str) -> String {
        self.mappings
            .values()
            .find_map(|m| match m {
                Mapping::MonitorVolume {
                    target: t,
                    label: Some(lbl),
                    ..
                } if t == target && !lbl.trim().is_empty() => Some(lbl.trim().to_string()),
                _ => None,
            })
            .unwrap_or_else(|| "Monitor".to_string())
    }

    #[must_use]
    pub fn primary_monitor_outputs(&self) -> Vec<String> {
        self.mappings
            .values()
            .find_map(|m| match m {
                Mapping::MonitorSource {
                    monitor_sink: Some(sink),
                    ..
                } if !sink.trim().is_empty() => Some(vec![sink.clone()]),
                _ => None,
            })
            .unwrap_or_default()
    }

    pub fn set_monitor_sink(&mut self, sink: Option<String>) -> bool {
        let mut updated = false;
        for mapping in self.mappings.values_mut() {
            if let Mapping::MonitorSource { monitor_sink, .. } = mapping {
                monitor_sink.clone_from(&sink);
                updated = true;
            }
        }
        updated
    }

    pub fn toggle_monitor_sink(&mut self, output_sink: &str) -> Option<Vec<String>> {
        let current = self.primary_monitor_outputs();
        let next = if current.first().map(String::as_str) == Some(output_sink) {
            None
        } else {
            Some(output_sink.to_string())
        };
        if !self.set_monitor_sink(next.clone()) {
            return None;
        }
        Some(next.into_iter().collect())
    }

    #[must_use]
    pub fn is_static_led(&self, led_id: u8) -> bool {
        self.static_leds.contains(&led_id)
    }

    #[must_use]
    pub fn has_blink_mappings(&self) -> bool {
        self.mappings.values().any(|m| {
            matches!(
                m,
                Mapping::VirtualSink {
                    blink_led: Some(_),
                    ..
                } | Mapping::MonitorVolume {
                    blink_led: Some(_),
                    ..
                }
            )
        })
    }

    #[must_use]
    pub fn has_auto_route_apps(&self) -> bool {
        self.virtual_sinks.iter().any(|vs| !vs.apps.is_empty())
    }

    /// Return configured hardware `Sink` targets sorted by their MIDI CC ID (matching knob & OSD order).
    #[must_use]
    pub fn configured_hardware_sinks_ordered(&self) -> Vec<String> {
        let mut entries: Vec<(u8, &str)> = self
            .mappings
            .iter()
            .filter_map(|(&cc, m)| match m {
                Mapping::Sink { target, .. } => Some((cc, target.as_str())),
                _ => None,
            })
            .collect();
        entries.sort_by_key(|(cc, _)| *cc);
        entries.into_iter().map(|(_, t)| t.to_string()).collect()
    }

    #[must_use]
    pub fn virtual_sink_label<'a>(&'a self, name: &'a str) -> &'a str {
        self.virtual_sinks
            .iter()
            .find(|vs| vs.name == name)
            .map_or(name, |vs| vs.label.as_str())
    }

    #[must_use]
    pub fn configured_source_monitors(&self) -> Vec<(String, Option<String>)> {
        self.mappings
            .values()
            .filter_map(|m| match m {
                Mapping::MonitorSource {
                    target,
                    monitor_sink,
                    ..
                } => Some((target.clone(), monitor_sink.clone())),
                _ => None,
            })
            .collect()
    }

    #[must_use]
    pub fn has_monitor_mappings(&self) -> bool {
        self.mappings.values().any(|m| {
            matches!(
                m,
                Mapping::MonitorSource { .. } | Mapping::MonitorVolume { .. }
            )
        })
    }
}

/// Check whether a pre-lowercased string matches any `|`-separated token in `pattern`.
#[must_use]
pub fn matches_target(haystack_lower: &str, pattern: &str) -> bool {
    pattern
        .split('|')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .any(|token| haystack_lower.contains(&token.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deserialize_virtual_sink_config() {
        let json = r#"{
            "enable_blinking": true,
            "static_leds": [41, 42],
            "virtual_sinks": [
                {
                    "name": "mk_musik",
                    "label": "Musik",
                    "outputs": [],
                    "apps": ["spotify", "mpv"]
                },
                {
                    "name": "mk_voice",
                    "label": "Voice",
                    "outputs": ["alsa_output.usb.analog-stereo"]
                }
            ],
            "mappings": {
                "0": { "type": "Source", "target": "easyeffects_source" },
                "2": { "type": "VirtualSink", "target": "mk_musik", "blink_led": 34 },
                "3": { "type": "VirtualSink", "target": "mk_voice" },
                "16": { "type": "Sink", "target": "alsa_output.pci" },
                "41": { "type": "Media", "target": "play" },
                "46": { "type": "Media", "target": "defaultsink" },
                "48": { "type": "MuteSource", "target": "easyeffects_source" },
                "50": { "type": "MuteVirtualSink", "target": "mk_musik" }
            }
        }"#;

        let cfg: Config = serde_json::from_str(json).expect("Failed to parse config");
        assert!(cfg.enable_blinking);
        assert_eq!(cfg.static_leds, vec![41, 42]);
        assert_eq!(cfg.virtual_sinks.len(), 2);
        assert!(cfg.virtual_sinks[0].is_dynamic());
        assert!(!cfg.virtual_sinks[1].is_dynamic());
        assert!(cfg.virtual_sinks[0].matches_app("application.name = \"spotify\""));
        assert!(!cfg.virtual_sinks[1].matches_app("application.name = \"spotify\""));
        assert_eq!(cfg.virtual_sink_label("mk_musik"), "Musik");
        assert_eq!(cfg.virtual_sink_label("unknown"), "unknown");
        assert!(cfg.has_blink_mappings());
        assert!(cfg.has_auto_route_apps());
        assert_eq!(cfg.mappings.len(), 8);

        let media = cfg.mappings.get(&41).unwrap();
        assert_eq!(media.media_action(), Some(MediaAction::PlayPause));

        let defsink = cfg.mappings.get(&46).unwrap();
        assert_eq!(defsink.media_action(), Some(MediaAction::DefaultSink));
    }

    #[test]
    fn test_media_action_variants() {
        assert_eq!(MediaAction::from_target("play"), MediaAction::PlayPause);
        assert_eq!(MediaAction::from_target("PlayPause"), MediaAction::PlayPause);
        assert_eq!(MediaAction::from_target("STOP"), MediaAction::Stop);
        assert_eq!(MediaAction::from_target("prev"), MediaAction::Previous);
        assert_eq!(MediaAction::from_target("previous"), MediaAction::Previous);
        assert_eq!(MediaAction::from_target("next"), MediaAction::Next);
        assert_eq!(MediaAction::from_target("defaultsink"), MediaAction::DefaultSink);
        assert_eq!(MediaAction::from_target("defaultsink_next"), MediaAction::DefaultSink);
        assert_eq!(MediaAction::from_target("defaultsink_prev"), MediaAction::DefaultSinkPrev);
        assert_eq!(
            MediaAction::from_target("reset_virtual_sinks"),
            MediaAction::ResetVirtualSinks
        );
        assert_eq!(MediaAction::from_target("toggle_upmix"), MediaAction::ToggleUpmix);
        assert_eq!(MediaAction::from_target("upmix"), MediaAction::ToggleUpmix);
        assert_eq!(MediaAction::from_target("bogus"), MediaAction::Unknown);
    }

    #[test]
    fn test_channel_layout_and_slider_command_defaults() {
        assert!(ChannelLayout::Stereo.is_stereo());
        assert!(!ChannelLayout::Surround51.is_stereo());
        assert_eq!(ChannelLayout::Stereo.channel_map(), "front-left,front-right");
        assert!(ChannelLayout::Surround51.channel_map().contains("lfe"));

        let json = r#"{
            "mappings": {
                "20": { "type": "SliderCommand", "target": "ddcutil setvcp 10 {value}" },
                "21": {
                    "type": "SliderCommand",
                    "target": "hyprsunset -t {value}",
                    "min": 2700,
                    "max": 6500,
                    "debounce_ms": 150,
                    "label": "Farbtemp",
                    "unit": "K",
                    "show_osd": false
                }
            }
        }"#;
        let cfg: Config = serde_json::from_str(json).expect("SliderCommand should deserialize");
        assert_eq!(
            cfg.mappings.get(&20),
            Some(&Mapping::SliderCommand {
                target: "ddcutil setvcp 10 {value}".to_string(),
                min: 0,
                max: 100,
                debounce_ms: 80,
                label: None,
                unit: None,
                show_osd: true,
            })
        );
        assert_eq!(
            cfg.mappings.get(&21),
            Some(&Mapping::SliderCommand {
                target: "hyprsunset -t {value}".to_string(),
                min: 2700,
                max: 6500,
                debounce_ms: 150,
                label: Some("Farbtemp".to_string()),
                unit: Some("K".to_string()),
                show_osd: false,
            })
        );
    }

    #[test]
    fn test_config_routing_and_lookup_helpers() {
        let mut cfg = Config {
            enable_blinking: true,
            static_leds: vec![41],
            virtual_sinks: vec![
                VirtualSinkConfig {
                    name: "mk_a".to_string(),
                    label: "A".to_string(),
                    channels: ChannelLayout::Stereo,
                    outputs: Vec::new(),
                    apps: Vec::new(),
                },
                VirtualSinkConfig {
                    name: "mk_b".to_string(),
                    label: "B".to_string(),
                    channels: ChannelLayout::Surround51,
                    outputs: vec!["sink_2".to_string()],
                    apps: Vec::new(),
                },
            ],
            mappings: HashMap::from([
                (
                    18,
                    Mapping::Sink {
                        target: "sink_2".to_string(),
                        label: Some("5.1 Anlage".to_string()),
                    },
                ),
                (
                    16,
                    Mapping::Sink {
                        target: "sink_1".to_string(),
                        label: Some("Kopfhörer".to_string()),
                    },
                ),
                (
                    1,
                    Mapping::MonitorVolume {
                        target: DEFAULT_MONITOR_BUS_SINK.to_string(),
                        label: Some("  Mic Mon ".to_string()),
                        blink_led: None,
                    },
                ),
            ]),
        };

        assert_eq!(
            cfg.configured_hardware_sinks_ordered(),
            vec!["sink_1".to_string(), "sink_2".to_string()]
        );
        assert_eq!(cfg.sink_label("sink_2").as_deref(), Some("5.1 Anlage"));
        assert_eq!(cfg.sink_label("missing"), None);
        assert_eq!(cfg.monitor_volume_label(DEFAULT_MONITOR_BUS_SINK), "Mic Mon");
        assert_eq!(cfg.monitor_volume_label("other"), "Monitor");

        assert_eq!(
            cfg.toggle_virtual_sink_output("mk_a", "sink_1"),
            Some(vec!["sink_1".to_string()])
        );
        assert_eq!(
            cfg.toggle_virtual_sink_output("mk_a", "sink_2"),
            Some(vec!["sink_1".to_string(), "sink_2".to_string()])
        );
        assert_eq!(
            cfg.toggle_virtual_sink_output("mk_a", "sink_1"),
            Some(vec!["sink_2".to_string()])
        );
        assert_eq!(cfg.toggle_virtual_sink_output("missing", "sink_1"), None);

        assert!(cfg.reset_all_virtual_sink_outputs());
        assert!(!cfg.reset_all_virtual_sink_outputs());
        assert!(cfg.virtual_sink_outputs("mk_a").is_empty());
        assert!(cfg.virtual_sink_outputs("mk_b").is_empty());
    }

    #[test]
    fn test_matches_target() {
        assert!(matches_target("application.name = \"vivaldi\"", "vivaldi|firefox"));
        assert!(matches_target("org.mpris.mediaplayer2.firefox", " vivaldi | Firefox "));
        assert!(!matches_target("application.name = \"mpv\"", "vivaldi|firefox"));
        assert!(!matches_target("anything", " | | "));
    }

    #[test]
    fn test_command_mapping_with_and_without_release_target() {
        let json = r#"{
            "mappings": {
                "60": { "type": "Command", "target": "systemctl suspend", "label": "Standby" },
                "45": { "type": "Command", "target": "voxtype record start", "release_target": "voxtype record stop" }
            }
        }"#;

        let cfg: Config = serde_json::from_str(json).expect("Failed to parse command mappings");
        assert_eq!(
            cfg.mappings.get(&60),
            Some(&Mapping::Command {
                target: "systemctl suspend".to_string(),
                release_target: None,
                label: Some("Standby".to_string()),
            })
        );
        assert_eq!(
            cfg.mappings.get(&45),
            Some(&Mapping::Command {
                target: "voxtype record start".to_string(),
                release_target: Some("voxtype record stop".to_string()),
                label: None,
            })
        );
    }

    #[test]
    fn test_monitor_source_mapping() {
        let json = r#"{
            "mappings": {
                "64": {
                    "type": "MonitorSource",
                    "target": "easyeffects_source",
                    "monitor_sink": "alsa_output.usb-Burr-Brown_from_TI_USB_audio_CODEC-00.analog-stereo",
                    "label": "Mikrofon"
                },
                "65": {
                    "type": "MonitorSource",
                    "target": "alsa_input.usb"
                }
            }
        }"#;

        let cfg: Config = serde_json::from_str(json).expect("Failed to parse monitor mappings");
        assert_eq!(
            cfg.mappings.get(&64),
            Some(&Mapping::MonitorSource {
                target: "easyeffects_source".to_string(),
                monitor_sink: Some(
                    "alsa_output.usb-Burr-Brown_from_TI_USB_audio_CODEC-00.analog-stereo"
                        .to_string()
                ),
                label: Some("Mikrofon".to_string()),
            })
        );
        assert_eq!(
            cfg.mappings.get(&65),
            Some(&Mapping::MonitorSource {
                target: "alsa_input.usb".to_string(),
                monitor_sink: None,
                label: None,
            })
        );
        assert!(cfg.has_monitor_mappings());

        let vol_json = r#"{
            "mappings": {
                "1": { "type": "MonitorVolume", "label": "Monitor", "blink_led": 33 }
            }
        }"#;
        let vol_cfg: Config =
            serde_json::from_str(vol_json).expect("Failed to parse MonitorVolume mapping");
        assert_eq!(
            vol_cfg.mappings.get(&1),
            Some(&Mapping::MonitorVolume {
                target: DEFAULT_MONITOR_BUS_SINK.to_string(),
                label: Some("Monitor".to_string()),
                blink_led: Some(33),
            })
        );
        assert!(vol_cfg.has_monitor_mappings());
        assert!(vol_cfg.has_blink_mappings());
    }

    #[test]
    fn test_load_repo_config_json() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("config.json");
        let mut cfg = Config::load_from_path(&path).expect("Repository config.json should deserialize");
        assert!(!cfg.mappings.is_empty());
        assert_eq!(cfg.virtual_sink_for_solo_cc(34), Some("mk_media"));
        assert_eq!(cfg.virtual_sink_for_solo_cc(38), Some("mk_musik"));
        assert_eq!(cfg.virtual_sink_for_solo_cc(39), Some("mk_browser"));
        assert_eq!(cfg.virtual_sink_for_solo_cc(32), None); // Ch 1 is Source, not VirtualSink
        assert_eq!(
            cfg.solo_target_for_cc(33),
            Some(SoloTarget::MonitorBus("mk_monitor".to_string()))
        );
        assert_eq!(
            cfg.toggle_monitor_sink("alsa_output.pci-0000_0d_00.4.analog-stereo"),
            Some(vec![
                "alsa_output.pci-0000_0d_00.4.analog-stereo".to_string()
            ])
        );
        assert_eq!(
            cfg.toggle_monitor_sink("alsa_output.pci-0000_0d_00.4.analog-stereo"),
            Some(Vec::new())
        );
        assert!(cfg.set_virtual_sink_outputs("mk_musik", vec!["alsa_output.test".to_string()]));
        assert_eq!(
            cfg.virtual_sinks.iter().find(|v| v.name == "mk_musik").unwrap().outputs,
            vec!["alsa_output.test".to_string()]
        );
    }
}
