use serde::Deserialize;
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
            "defaultsink" => Self::DefaultSink,
            _ => Self::Unknown,
        }
    }
}

#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct VirtualSinkConfig {
    /// PipeWire/PulseAudio sink name (e.g. `mk_musik`).
    pub name: String,
    /// Human-readable description shown in KDE/pavucontrol and the OSD (e.g. `Musik`).
    pub label: String,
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

#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "type")]
pub enum Mapping {
    Sink {
        target: String,
    },
    VirtualSink {
        target: String,
        #[serde(default)]
        blink_led: Option<u8>,
    },
    Source {
        target: String,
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
    Media {
        target: String,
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

#[derive(Deserialize, Debug, Clone)]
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

    #[must_use]
    pub fn is_static_led(&self, led_id: u8) -> bool {
        self.static_leds.contains(&led_id)
    }

    #[must_use]
    pub fn has_blink_mappings(&self) -> bool {
        self.mappings
            .values()
            .any(|m| matches!(m, Mapping::VirtualSink { blink_led: Some(_), .. }))
    }

    #[must_use]
    pub fn has_auto_route_apps(&self) -> bool {
        self.virtual_sinks.iter().any(|vs| !vs.apps.is_empty())
    }

    #[must_use]
    pub fn virtual_sink_label<'a>(&'a self, name: &'a str) -> &'a str {
        self.virtual_sinks
            .iter()
            .find(|vs| vs.name == name)
            .map_or(name, |vs| vs.label.as_str())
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
        assert_eq!(MediaAction::from_target("bogus"), MediaAction::Unknown);
    }

    #[test]
    fn test_matches_target() {
        assert!(matches_target("application.name = \"vivaldi\"", "vivaldi|firefox"));
        assert!(matches_target("org.mpris.mediaplayer2.firefox", " vivaldi | Firefox "));
        assert!(!matches_target("application.name = \"mpv\"", "vivaldi|firefox"));
        assert!(!matches_target("anything", " | | "));
    }

    #[test]
    fn test_load_repo_config_json() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("config.json");
        let cfg = Config::load_from_path(&path).expect("Repository config.json should deserialize");
        assert!(!cfg.mappings.is_empty());
    }
}
