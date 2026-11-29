use zbus::blocking::Connection;
use zbus::zvariant::Value;

use crate::config::{MediaAction, matches_target};

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
pub trait LoginManager {
    #[zbus(signal)]
    fn prepare_for_sleep(sleep: bool);
}

#[derive(Clone)]
pub struct DbusClient {
    session: Connection,
}

impl DbusClient {
    pub fn new() -> zbus::Result<Self> {
        let session = Connection::session()?;
        Ok(Self { session })
    }

    /// List all currently active MPRIS media players on the session bus.
    #[must_use]
    pub fn list_mpris_players(&self) -> Vec<String> {
        let reply: Result<Vec<String>, _> = self
            .session
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "ListNames",
                &(),
            )
            .and_then(|msg| msg.body().deserialize());

        match reply {
            Ok(names) => names
                .into_iter()
                .filter(|name| name.starts_with("org.mpris.MediaPlayer2."))
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Send media control commands (`PlayPause`, `Stop`, `Next`, `Previous`) to all running MPRIS players.
    pub fn send_mpris_action(&self, action: MediaAction) {
        let method = match action {
            MediaAction::PlayPause => "PlayPause",
            MediaAction::Stop => "Stop",
            MediaAction::Previous => "Previous",
            MediaAction::Next => "Next",
            MediaAction::DefaultSink | MediaAction::Unknown => return,
        };

        for player in self.list_mpris_players() {
            let _ = self.session.call_method(
                Some(player.as_str()),
                "/org/mpris/MediaPlayer2",
                Some("org.mpris.MediaPlayer2.Player"),
                method,
                &(),
            );
        }
    }

    /// Set volume for specific MPRIS player(s) matching `target_query` (supports `|` delimiter).
    pub fn set_mpris_volume(&self, target_query: &str, percent: i32) {
        let mpris_vol = f64::from(percent) / 100.0;

        for player in self.list_mpris_players() {
            let player_lower = player.to_lowercase();
            if matches_target(&player_lower, target_query) {
                let _ = self.session.call_method(
                    Some(player.as_str()),
                    "/org/mpris/MediaPlayer2",
                    Some("org.freedesktop.DBus.Properties"),
                    "Set",
                    &(
                        "org.mpris.MediaPlayer2.Player",
                        "Volume",
                        Value::from(mpris_vol),
                    ),
                );
            }
        }
    }
}
