"""Shared constants, presets, colors, and hardware control metadata."""

from __future__ import annotations

from typing import TypedDict


class SliderPreset(TypedDict):
    target: str
    min: int
    max: int
    debounce_ms: int
    label: str
    unit: str


SERVICE_NAME: str = "midicontrol.service"
MONITOR_SINK_NAME: str = "mk_monitor"
DEFAULT_MONITOR_LABEL: str = "Standard-Ausgang (Default Sink)"
NO_BLINK_OPTION: str = "Keine"
NANOKONTROL_PORT_SUBSTRING: str = "nanoKONTROL2"

DEFAULT_APPS: tuple[str, ...] = (
    "spotify",
    "firefox",
    "vivaldi",
    "mpv",
    "discord",
    "steam",
    "obs",
)

MAPPING_TYPES: tuple[str, ...] = (
    "VirtualSink",
    "MuteVirtualSink",
    "Sink",
    "MuteSink",
    "Source",
    "MuteSource",
    "MonitorSource",
    "MonitorVolume",
    "Media",
    "Command",
    "SliderCommand",
    "None",
)

VIRTUAL_MAPPING_TYPES: frozenset[str] = frozenset({"VirtualSink", "MuteVirtualSink"})
LABEL_CAPABLE_TYPES: frozenset[str] = frozenset(
    {"Sink", "Source", "MonitorSource", "MonitorVolume", "Command", "SliderCommand"}
)
BLINK_CAPABLE_TYPES: frozenset[str] = frozenset({"VirtualSink", "MonitorVolume"})

SLIDER_PRESETS: tuple[tuple[str, SliderPreset], ...] = (
    (
        "KDE Blur",
        {
            "target": "/home/dennis/scripts/kwin-effect-slider.sh blur {value}",
            "min": 0,
            "max": 15,
            "debounce_ms": 80,
            "label": "Blur",
            "unit": "",
        },
    ),
    (
        "KDE Abdunkeln",
        {
            "target": "/home/dennis/scripts/kwin-effect-slider.sh dim {value}",
            "min": 0,
            "max": 80,
            "debounce_ms": 80,
            "label": "Abdunkeln",
            "unit": "%",
        },
    ),
    (
        "KDE Transparenz",
        {
            "target": "/home/dennis/scripts/kwin-effect-slider.sh opacity {value}",
            "min": 40,
            "max": 100,
            "debounce_ms": 180,
            "label": "Transparenz",
            "unit": "%",
        },
    ),
)

MEDIA_TARGETS: tuple[str, ...] = (
    "play",
    "stop",
    "prev",
    "next",
    "defaultsink",
    "defaultsink_next",
    "defaultsink_prev",
    "reset_virtual_sinks",
    "toggle_upmix",
)

COLORS: dict[str, tuple[str, str]] = {
    "unassigned": ("#424242", "white"),
    "mapping": ("#2e7d32", "white"),
    "virtual": ("#00695c", "white"),
    "static": ("#1565c0", "white"),
    "both": ("#6a1b9a", "white"),
    "blink": ("#ff8f00", "black"),
}

LEGEND_ITEMS: tuple[tuple[str, str], ...] = (
    ("Hardware/Media", "mapping"),
    ("Virtueller Sink", "virtual"),
    ("Statisch", "static"),
    ("Beides", "both"),
    ("Blink-Indikator", "blink"),
)

# Mapping von MIDI-IDs zu lesbaren Namen
LED_NAMES: dict[int, str] = {
    32: "Ch 1 - Solo",
    33: "Ch 2 - Solo",
    34: "Ch 3 - Solo",
    35: "Ch 4 - Solo",
    36: "Ch 5 - Solo",
    37: "Ch 6 - Solo",
    38: "Ch 7 - Solo",
    39: "Ch 8 - Solo",
    48: "Ch 1 - Mute",
    49: "Ch 2 - Mute",
    50: "Ch 3 - Mute",
    51: "Ch 4 - Mute",
    52: "Ch 5 - Mute",
    53: "Ch 6 - Mute",
    54: "Ch 7 - Mute",
    55: "Ch 8 - Mute",
    64: "Ch 1 - Rec",
    65: "Ch 2 - Rec",
    66: "Ch 3 - Rec",
    67: "Ch 4 - Rec",
    68: "Ch 5 - Rec",
    69: "Ch 6 - Rec",
    70: "Ch 7 - Rec",
    71: "Ch 8 - Rec",
    41: "Play",
    42: "Stop",
    43: "Rewind",
    44: "Fast Forward",
    45: "Record",
    46: "Cycle",
    58: "Track <",
    59: "Track >",
    60: "Marker Set",
    61: "Marker <",
    62: "Marker >",
}

MARKER_CONTROLS: tuple[tuple[int, str], ...] = ((60, "Set"), (61, "<"), (62, ">"))
TRANSPORT_CONTROLS: tuple[tuple[int, str], ...] = (
    (43, "<<"),
    (44, ">>"),
    (42, "Stop"),
    (41, "Play"),
    (45, "Rec"),
)
