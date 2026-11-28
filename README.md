# MidiKontrol-Rust

MidiKontrol-Rust is a specialized Rust daemon designed to interface a **KORG nanoKONTROL2** with a Linux desktop environment (Wayland + PipeWire/PulseAudio, tested on KDE Plasma). It maps physical MIDI controls to system volume, application-specific volume, and media controls while providing real-time LED feedback on the controller and a custom **Quickshell** multi-sink OSD.

## Features

- **Volume Control:** Map faders and knobs to PipeWire/PulseAudio sinks, sources, or individual application streams.
- **Media Controls:** Dedicated buttons for Play/Pause, Stop, Previous, and Next track using MPRIS (D-Bus), plus cycling the default output sink.
- **LED Feedback:**
  - **Mute Sync:** LEDs reflect the current mute status of sinks/sources/apps.
  - **Static LEDs:** Keeps specific buttons illuminated for visibility.
  - **Activity Blinking:** LEDs can blink when a specific application is actively emitting audio (e.g., Spotify).
  - **Startup Animation:** A "Knight Rider" style flash sequence on startup and wake from sleep.
- **Quickshell Multi-Sink OSD:**
  - Displays all available PipeWire output sinks side by side as vertical faders in the lower third of **every connected monitor**.
  - **Dynamic Knob Ordering:** Automatically reads `~/.config/midicontrol/config.json` and sorts sinks to match the order of the upper knobs (by MIDI CC ID).
  - **Live Indicators:** Shows the active default sink (`★ STD`), muted state (`🔇 STUMM`), and real-time audio output activity via PipeWire `PwNodePeakMonitor` VU meters (only active while the OSD is visible).
  - **App & Microphone Strip:** Shows a compact bar below the sinks whenever a mapped app or microphone volume is adjusted.
  - **Auto-Hide:** Smoothly fades out after 2 seconds and is completely click-through.
- **System Integration:**
  - **Sleep/Wake Support:** Automatically resyncs LED states when the system wakes from sleep using `zbus` (`login1`).
  - **Real-time Monitoring:** Listens for external volume changes (via `pactl subscribe`) and updates LEDs accordingly.

## Prerequisites

- **Hardware:** KORG nanoKONTROL2
- **Software:**
  - `pactl` (PipeWire / PulseAudio)
  - `quickshell` (for the Wayland multi-sink OSD)
  - Rust toolchain (for building)
  - *Note: `qdbus6` and `dbus-send` are no longer required by the Rust daemon since v0.2.0 (native D-Bus communication via `zbus`).*

## Configuration

The application expects a configuration file at `~/.config/midicontrol/config.json`.

### Example `config.json`

```json
{
  "enable_blinking": true,
  "static_leds": [41, 42, 43, 44, 46],
  "mappings": {
    "0": { "type": "Source", "target": "easyeffects_source" },
    "16": { "type": "Sink", "target": "alsa_output.pci-0000_0d_00.4.analog-stereo" },
    "6": { "type": "App", "target": "spotify", "blink_led": 38 },
    "41": { "type": "Media", "target": "play" },
    "48": { "type": "MuteSource", "target": "easyeffects_source" }
  }
}
```

### Mapping Types

| Type | Target | Description |
| :--- | :--- | :--- |
| `Sink` | Sink Name | Sets volume for a specific output device. |
| `Source` | Source Name | Sets volume for a specific input device. |
| `App` | App Name | Sets volume for a specific application (supports `\|`-separated matching). |
| `MuteSink` | Sink Name | Toggles mute for an output. |
| `MuteSource`| Source Name | Toggles mute for an input. |
| `MuteApp` | App Name | Toggles mute for an application. |
| `Media` | `play`, `stop`, `prev`, `next`, `defaultsink` | Controls media players or switches the default sink. |

### Visual Configuration Tool (GUI)

A graphical configuration tool (`config_gui.py`) is included to visually inspect and map knobs, faders, and buttons:

```bash
# Requirements: python3-tk, mido
python3 config_gui.py
```

It displays the physical layout of the KORG nanoKONTROL2, provides a MIDI learn mode, detects active audio devices and running applications, and can save and restart `midicontrol.service` directly.

## Quickshell OSD

The OSD lives in `quickshell/shell.qml` and is installed as the named Quickshell configuration `midikontrol-osd` (`~/.config/quickshell/midikontrol-osd/shell.qml`).

- **Zero-spawn Triggering:** `midikontrol-rust` writes a lightweight JSON payload to `$XDG_RUNTIME_DIR/midikontrol-osd/trigger.json`, which Quickshell watches via `FileView`.
- **Manual Testing via IPC:**
  ```bash
  quickshell ipc -c midikontrol-osd call osd test
  ```
- **Disabling KDE Plasma's built-in Volume OSD (optional):**
  ```bash
  kwriteconfig6 --file plasmaparc --group General --key VolumeOsd false
  kwriteconfig6 --file plasmaparc --group General --key MicrophoneSensitivityOsd false
  kwriteconfig6 --file plasmaparc --group General --key MuteOsd false
  kwriteconfig6 --file plasmaparc --group General --key DefaultOutputDeviceOsd false
  qdbus6 org.kde.kded6 /kded unloadModule audioshortcutsservice && qdbus6 org.kde.kded6 /kded loadModule audioshortcutsservice
  ```

## Installation

The included `install.sh` script handles everything automatically:
1. Builds `midikontrol-rust` in release mode.
2. Installs the binary to `~/.local/bin/midikontrol-rust` (and symlinks `midicontrol-rust`).
3. Links `quickshell/shell.qml` to `~/.config/quickshell/midikontrol-osd/shell.qml`.
4. Installs, enables, and restarts `midicontrol-osd.service` (`graphical-session.target`).
5. Restarts `midicontrol.service` if present.

```bash
./install.sh
```

## Systemd Integration

`midicontrol-osd.service` is installed automatically by `./install.sh` from `quickshell/midicontrol-osd.service`.

For the MIDI daemon itself, create `~/.config/systemd/user/midicontrol.service`:

```ini
[Unit]
Description=MidiControl Rust Backend für Korg nanoKONTROL2
After=sound.target network.target

[Service]
ExecStart=%h/.local/bin/midicontrol-rust
WorkingDirectory=%h/.config/midicontrol
Restart=always
RestartSec=5

[Install]
WantedBy=default.target
```

## License

This project is licensed under the MIT License.
