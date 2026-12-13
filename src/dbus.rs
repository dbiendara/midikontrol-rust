use zbus::blocking::Connection;

use crate::config::MediaAction;

const MPRIS_BUS_PREFIX: &str = "org.mpris.MediaPlayer2.";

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

#[must_use]
const fn mpris_method(action: MediaAction) -> Option<&'static str> {
    match action {
        MediaAction::PlayPause => Some("PlayPause"),
        MediaAction::Stop => Some("Stop"),
        MediaAction::Previous => Some("Previous"),
        MediaAction::Next => Some("Next"),
        MediaAction::DefaultSink
        | MediaAction::DefaultSinkPrev
        | MediaAction::ResetVirtualSinks
        | MediaAction::ToggleUpmix
        | MediaAction::Unknown => None,
    }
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
                .filter(|name| name.starts_with(MPRIS_BUS_PREFIX))
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Send media control commands (`PlayPause`, `Stop`, `Next`, `Previous`) to all running MPRIS players.
    pub fn send_mpris_action(&self, action: MediaAction) {
        let Some(method) = mpris_method(action) else {
            return;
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mpris_method_mapping() {
        assert_eq!(mpris_method(MediaAction::PlayPause), Some("PlayPause"));
        assert_eq!(mpris_method(MediaAction::Stop), Some("Stop"));
        assert_eq!(mpris_method(MediaAction::Previous), Some("Previous"));
        assert_eq!(mpris_method(MediaAction::Next), Some("Next"));
        assert_eq!(mpris_method(MediaAction::DefaultSink), None);
        assert_eq!(mpris_method(MediaAction::DefaultSinkPrev), None);
        assert_eq!(mpris_method(MediaAction::ResetVirtualSinks), None);
        assert_eq!(mpris_method(MediaAction::ToggleUpmix), None);
        assert_eq!(mpris_method(MediaAction::Unknown), None);
    }
}
