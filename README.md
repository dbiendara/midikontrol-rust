# MidiKontrol-Rust

MidiKontrol-Rust is a specialized Rust daemon designed to interface a **KORG nanoKONTROL2** with a Linux desktop environment (Wayland + PipeWire/PulseAudio, tested on KDE Plasma). It turns your MIDI controller into a **Voicemeeter-style virtual audio mixer**: you define virtual PipeWire sinks (e.g. *Musik*, *Browser*, *Games*, *Voice*), bind applications to them manually or automatically, map the virtual sinks to your physical faders, control hardware output sinks via the upper rotary knobs, and get live LED feedback plus a custom **Quickshell** nanoKONTROL2-style OSD.

## Features

- **Voicemeeter-Style Virtual Sinks:**
  - Automatically creates and synchronizes PipeWire/PulseAudio virtual sinks (`module-null-sink` + `module-loopback`) on startup and wake from sleep.
  - **Flexible Bus Routing:** Each virtual sink either follows the system's **Default Sink dynamically** (live loopback rebinding whenever you switch outputs via nanoKONTROL2, StreamDeck, or Plasma — even while audio is playing) or locks onto one or more **fixed hardware outputs** (Voicemeeter A1/A2/A3 style).
  - **Live Hardware Multi-Output Routing via S-Buttons:** Short-press a virtual sink's Solo (`S`) button (CC `32`–`39`) to enter a 5-second routing-toggle mode, then turn any hardware knob(s) to toggle those outputs on/off live (timer extends per turn, saved to `config.json`, without changing knob volumes; press `S` again when done). Long-press `S` (~0.6 s) to reset the channel back to dynamic default (`→ STD`).
  - **Per-Sink Stereo / 5.1 Surround:** Each virtual sink supports `"channels": "stereo"` (default) or `"5.1"` (discrete 6-channel `front-left,front-right,rear-left,rear-right,front-center,lfe`), with a `5.1` badge in the OSD.
  - **Live Config Reload:** `midikontrol-rust` watches `~/.config/midicontrol/config.json` and applies edits from `config_gui.py` or a text editor live (virtual sinks, channel layouts, mappings, LEDs) without restarting the service.
  - **Manual + Optional Auto-Routing:** Bind any application (including Wine/Proton apps via `winepulse.drv` or `PULSE_SINK=mk_...`) to a virtual sink in KDE Audio Mixer / `pavucontrol` / Helvum, or define optional `apps` rules per virtual sink.
- **Volume & Media Control:**
  - Map faders to virtual sinks (`VirtualSink`) and inputs (`Source`), and upper knobs to hardware outputs (`Sink`), with optional custom OSD `label`s.
  - Dedicated mute buttons (`MuteVirtualSink`, `MuteSink`, `MuteSource` — all triggering the OSD) and media/routing buttons (`play`, `stop`, `prev`, `next`, `defaultsink`, `defaultsink_next`, `defaultsink_prev`, `reset_virtual_sinks`).
  - **Ordered Default-Sink Cycling:** `defaultsink_prev` / `defaultsink_next` (e.g. `Track <` / `Track >`) step backward/forward through connected hardware sinks in exact knob/OSD order.
  - **Shell Commands & Push-to-Talk Macros:** Map arbitrary shell commands (`Command`) to any button with an optional OSD `label` and optional `release_target` for hold-to-trigger Push-to-Talk workflows (e.g. `voxtype record start` on press / `voxtype record stop` on release with live hold-LED feedback).
- **LED Feedback:**
  - **Mute Sync:** LEDs reflect the current mute status of virtual sinks, hardware sinks, and sources.
  - **Static LEDs:** Keeps specific buttons illuminated for visibility.
  - **Activity, Hold & Routing Blinking:** LEDs blink when audio is actively playing through a mapped virtual sink, light up while holding a Push-to-Talk `Command` button (`release_target`), and fast-blink during S-button routing-pick mode.
  - **External LED Control API & CLI:** Control any nanoKONTROL2 LED from external applications or scripts (e.g. Voxtype recording hooks, OBS, Discord) via `$XDG_RUNTIME_DIR/midikontrol/control.sock` or the built-in `midikontrol-rust led` CLI (`on`, `off`, `blink`, `clear`, `clear-all`, `status`, `list`) with priority override, configurable blink interval, and optional TTL safety timeout.
  - **Startup Animation:** A randomized LED flash sequence on startup and wake from sleep.
- **Quickshell nanoKONTROL2 OSD:**
  - Mirrors the physical layout of the KORG nanoKONTROL2 in the lower third of **every connected monitor**:
    - **Top Row (Rotary Knobs):** Hardware output sinks rendered as 270° rotary dials with live VU activity rings, `★ STD` default badge, custom labels, and mute indicators.
    - **Bottom Row (Vertical Faders):** Configured microphones (`Source`, including PipeWire `Audio/Source/Virtual` like `easyeffects_source`) and virtual sinks (`VirtualSink`) rendered as vertical faders with tactile fader caps, smooth analog-style VU meters, live routing tags (`→ STD` / `→ <Target Name>` / `→ N× BUS`), and activity/mute badges.
  - **Dynamic Ordering:** Automatically reads `~/.config/midicontrol/config.json` and sorts knobs and faders by their MIDI CC IDs.
  - **Auto-Hide:** Smoothly fades out after 3.2 seconds (5 seconds during routing-pick mode) and is completely click-through.
- **System Integration:**
  - **Sleep/Wake & USB Hotplug Reconnect:** Automatically rebuilds MIDI Input/Output connections and re-syncs virtual sinks, monitor routes, and LED states on wake from sleep (`login1`) as well as whenever ALSA sequencer subscriptions drop after a USB reset or disconnect.
  - **Real-time Monitoring:** Listens via `pactl subscribe` for mute changes, default sink switches, and newly spawned app streams.

## Prerequisites

- **Hardware:** KORG nanoKONTROL2
- **Software:**
  - `pactl` (PipeWire `pipewire-pulse` / PulseAudio)
  - `quickshell` (for the Wayland OSD)
  - Rust toolchain (for building)

## Configuration

The application expects a configuration file at `~/.config/midicontrol/config.json`.

### Example `config.json`

```json
{
  "enable_blinking": true,
  "static_leds": [41, 42, 43, 44, 46],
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
      "outputs": ["alsa_output.usb-Burr-Brown_from_TI_USB_audio_CODEC-00.analog-stereo"],
      "apps": ["discord"]
    }
  ],
  "mappings": {
    "0": { "type": "Source", "target": "easyeffects_source" },
    "6": { "type": "VirtualSink", "target": "mk_musik", "blink_led": 38 },
    "7": { "type": "VirtualSink", "target": "mk_voice" },
    "16": { "type": "Sink", "target": "alsa_output.pci-0000_0d_00.4.analog-stereo" },
    "41": { "type": "Media", "target": "play" },
    "45": { "type": "Command", "target": "voxtype record start", "release_target": "voxtype record stop" },
    "46": { "type": "Media", "target": "defaultsink" },
    "48": { "type": "MuteSource", "target": "easyeffects_source" },
    "54": { "type": "MuteVirtualSink", "target": "mk_musik" }
  }
}
```

### Virtual Sink Fields

| Field | Description |
| :--- | :--- |
| `name` | Internal PipeWire/PulseAudio sink name (e.g. `mk_musik`). |
| `label` | Friendly name shown in KDE Audio Mixer, `pavucontrol`, and the OSD (e.g. `Musik`). |
| `outputs` | Optional list of hardware sink names. Empty `[]` = dynamically follows the current Default Sink. Non-empty = fixed bus routing (supports multiple outputs like Voicemeeter A1/A2). |
| `apps` | Optional list of app name matchers (supports `\|`-separated patterns). Matching streams are auto-routed once on creation; you can still move any app manually at any time. |

### Mapping Types

| Type | Target | Description |
| :--- | :--- | :--- |
| `VirtualSink` | Virtual Sink `name` | Sets volume for a virtual mixer channel (optional `blink_led`). |
| `MuteVirtualSink` | Virtual Sink `name` | Toggles mute for a virtual mixer channel. |
| `Sink` | Hardware Sink Name | Sets volume for a physical output device (upper knobs; optional custom OSD `label`). |
| `MuteSink` | Hardware Sink Name | Toggles mute for a physical output device. |
| `Source` | Source Name | Sets volume for an input device / microphone (optional custom OSD `label`). |
| `MuteSource` | Source Name | Toggles mute for an input device and shows the OSD. |
| `MonitorSource` | Source Name | Toggles ultra-low-latency live microphone monitoring via direct native PipeWire port linking (`pw-link`, zero loopback buffer overhead) through the inline `mk_monitor` gain bus and temporarily lowers PipeWire's clock quantum to `128` samples (~2.7 ms) onto a configurable `monitor_sink` (e.g. headphones, or empty for the current Default Sink). On Mute buttons (`CC 48`–`55`, e.g. `M2` = `CC 49`), the LED follows mute semantics (lit when Monitor is OFF/muted, dark when ON); on other buttons (e.g. Rec `CC 64`–`71`), the LED lights up while ON. Displays a Monitor status banner in the OSD. |
| `MonitorVolume` | `mk_monitor` | Dedicated zero-latency fader for independent microphone monitor volume (appears in the OSD fader row with `🎧 → <Target>` badge and live VU meter; supports optional `blink_led` and `S`-button live output-device switching via upper hardware knobs). |
| `Media` | `play`, `stop`, `prev`, `next`, `defaultsink`, `defaultsink_next`, `defaultsink_prev`, `reset_virtual_sinks` | Controls MPRIS media players, cycles the default hardware sink in knob order, or resets all virtual sinks back to dynamic default routing (`→ STD`). |
| `Command` | Any shell command / macro | Runs an arbitrary command or script via `sh -c` in the background (non-blocking) on button press (`value > 0`). Optional `release_target` runs a second command on button release (`value == 0`) for Push-to-Talk workflows (e.g. `voxtype record start` / `voxtype record stop`) and illuminates the button LED while held. Optional `label` displays an `⚡ Aktion:` confirmation banner in the OSD. |

### Visual Configuration Tool (GUI)

A graphical configuration tool (`config_gui.py`) is included to manage virtual sinks and visually map knobs, faders, and buttons:

```bash
# Requirements: python3-tk, mido
python3 config_gui.py
```

It displays the physical layout of the KORG nanoKONTROL2, provides a **Virtual Sinks Manager** (create/edit/delete virtual channels, dynamic vs. fixed A1/A2 routing, optional auto-routing apps), a MIDI learn mode, and can save and restart `midicontrol.service` directly.

## External LED Control API

While running, `midikontrol-rust` exposes a local Unix domain socket at `$XDG_RUNTIME_DIR/midikontrol/control.sock` so external tools can temporarily override any LED on the KORG nanoKONTROL2 (taking priority over `static_leds`, mute sync, and activity blinking until cleared or expired).

### Built-in CLI

```bash
# Fast-blink the Record LED (with 65s safety timeout)
midikontrol-rust led blink rec --interval 120 --ttl 65000

# Turn an LED solid on or off (by name or MIDI CC ID)
midikontrol-rust led on play
midikontrol-rust led off 45

# Restore normal LED state
midikontrol-rust led clear rec
midikontrol-rust led clear-all

# Inspect active overrides or list all LED names/CC IDs
midikontrol-rust led status [--json]
midikontrol-rust led list
```

### Direct Socket JSON Protocol

Send a single newline-terminated JSON object to `$XDG_RUNTIME_DIR/midikontrol/control.sock`:

```json
{"cmd": "set", "led": "rec", "mode": "blink", "interval_ms": 120, "ttl_ms": 65000}
{"cmd": "clear", "led": "rec"}
{"cmd": "clear_all"}
{"cmd": "status"}
```

## Quickshell OSD

The OSD lives in `quickshell/shell.qml` and is installed as the named Quickshell configuration `midikontrol-osd` (`~/.config/quickshell/midikontrol-osd/shell.qml`).

- **Zero-spawn Triggering:** `midikontrol-rust` writes a lightweight JSON payload to `$XDG_RUNTIME_DIR/midikontrol-osd/trigger.json`, which Quickshell watches via `FileView`.
- **Manual Testing via IPC:**
  ```bash
  quickshell ipc -c midikontrol-osd call osd test
  ```

## Installation

The included `install.sh` script builds and installs everything automatically:

```bash
./install.sh
```

## License

This project is licensed under the MIT License.
