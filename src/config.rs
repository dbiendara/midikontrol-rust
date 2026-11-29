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
#[serde(tag = "type")]
pub enum Mapping {
    Sink {
        target: String,
    },
    Source {
        target: String,
    },
    App {
        target: String,
        blink_led: Option<u8>,
    },
    MuteSink {
        target: String,
    },
    MuteSource {
        target: String,
    },
    MuteApp {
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
    pub enable_blinking: bool,
    pub static_leds: Vec<u8>,
    pub mappings: HashMap<u8, Mapping>,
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
    pub fn has_mute_app_mappings(&self) -> bool {
        self.mappings
            .values()
            .any(|m| matches!(m, Mapping::MuteApp { .. }))
    }

    #[must_use]
    pub fn has_blink_mappings(&self) -> bool {
        self.mappings
            .values()
            .any(|m| matches!(m, Mapping::App { blink_led: Some(_), .. }))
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
    fn test_deserialize_existing_config() {
        let json = r#"{
            "enable_blinking": true,
            "static_leds": [41, 42],
            "mappings": {
                "0": { "type": "Source", "target": "easyeffects_source" },
                "6": { "type": "App", "target": "spotify", "blink_led": 38 },
                "16": { "type": "Sink", "target": "alsa_output.pci" },
                "41": { "type": "Media", "target": "play" },
                "46": { "type": "Media", "target": "defaultsink" },
                "48": { "type": "MuteSource", "target": "easyeffects_source" },
                "54": { "type": "MuteApp", "target": "spotify" }
            }
        }"#;

        let cfg: Config = serde_json::from_str(json).expect("Failed to parse config");
        assert!(cfg.enable_blinking);
        assert_eq!(cfg.static_leds, vec![41, 42]);
        assert!(cfg.is_static_led(41));
        assert!(!cfg.is_static_led(99));
        assert!(cfg.has_mute_app_mappings());
        assert!(cfg.has_blink_mappings());
        assert_eq!(cfg.mappings.len(), 7);

        let media = cfg.mappings.get(&41).unwrap();
        assert_eq!(media.media_action(), Some(MediaAction::PlayPause));

        let defsink = cfg.mappings.get(&46).unwrap();
        assert_eq!(defsink.media_action(), Some(MediaAction::DefaultSink));

        let non_media = cfg.mappings.get(&0).unwrap();
        assert_eq!(non_media.media_action(), None);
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
