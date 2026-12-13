"""Configuration loading, saving, normalization, validation, and view helpers."""

from __future__ import annotations

import json
import os
import re
import subprocess
from collections.abc import Iterable, Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .constants import (
    BLINK_CAPABLE_TYPES,
    COLORS,
    LABEL_CAPABLE_TYPES,
    LED_NAMES,
    MONITOR_SINK_NAME,
    NO_BLINK_OPTION,
    SERVICE_NAME,
    VIRTUAL_MAPPING_TYPES,
)

ConfigDict = dict[str, Any]
MappingDict = dict[str, Any]
VirtualSinkDict = dict[str, Any]

_SLUG_RE = re.compile(r"[^a-z0-9]+")
_BLINK_ID_RE = re.compile(r"\(ID\s+(\d+)\)\s*$")


@dataclass(frozen=True)
class ControlButtonSpec:
    bg: str
    fg: str
    highlight_color: str | None
    display_text: str


def slugify_sink_name(label: str) -> str:
    """Convert a display label into a PipeWire-safe `mk_<slug>` identifier."""
    slug = _SLUG_RE.sub("_", label.strip().lower()).strip("_")
    return f"mk_{slug}" if slug else "mk_kanal"


def get_config_path(env: Mapping[str, str] | None = None) -> Path:
    """Resolve `$XDG_CONFIG_HOME/midicontrol/config.json` with `~/.config` fallback."""
    environ = os.environ if env is None else env
    xdg = environ.get("XDG_CONFIG_HOME")
    base = Path(xdg) if xdg else Path.home() / ".config"
    return base / "midicontrol" / "config.json"


def default_config() -> ConfigDict:
    return {
        "enable_blinking": True,
        "static_leds": [],
        "virtual_sinks": [],
        "mappings": {},
    }


def normalize_config(raw: Any) -> ConfigDict:
    """Ensure required top-level keys and container types exist while preserving extras."""
    if not isinstance(raw, dict):
        return default_config()

    cfg: ConfigDict = dict(raw)
    if not isinstance(cfg.get("enable_blinking"), bool):
        cfg["enable_blinking"] = bool(cfg.get("enable_blinking", True))
    if not isinstance(cfg.get("static_leds"), list):
        cfg["static_leds"] = []
    if not isinstance(cfg.get("virtual_sinks"), list):
        cfg["virtual_sinks"] = []
    if not isinstance(cfg.get("mappings"), dict):
        cfg["mappings"] = {}
    return cfg


def load_config(path: Path) -> ConfigDict:
    """Load and normalize `config.json`, falling back to defaults on missing/invalid JSON."""
    try:
        with path.open("r", encoding="utf-8") as handle:
            raw = json.load(handle)
        return normalize_config(raw)
    except (OSError, json.JSONDecodeError):
        return default_config()


def save_config(path: Path, config: Mapping[str, Any]) -> None:
    """Persist configuration JSON atomically enough for live-reload with trailing newline."""
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8") as handle:
        json.dump(config, handle, indent=2, ensure_ascii=False)
        handle.write("\n")


def ensure_service_running(service_name: str = SERVICE_NAME) -> bool:
    """Return True if the user service is already active (live-reload), else start it."""
    is_active = (
        subprocess.run(
            ["systemctl", "--user", "is-active", "--quiet", service_name],
            check=False,
        ).returncode
        == 0
    )
    if not is_active:
        subprocess.run(["systemctl", "--user", "start", service_name], check=False)
    return is_active


def virtual_sink_names(config: Mapping[str, Any]) -> set[str]:
    return {
        str(vs["name"])
        for vs in config.get("virtual_sinks", [])
        if isinstance(vs, dict) and vs.get("name")
    }


def virtual_sink_label(config: Mapping[str, Any], name: str) -> str:
    for vs in config.get("virtual_sinks", []):
        if isinstance(vs, dict) and vs.get("name") == name:
            return str(vs.get("label") or name)
    return name


def hardware_sinks(config: Mapping[str, Any], system_sinks: Iterable[str]) -> list[str]:
    virt = virtual_sink_names(config)
    virt.add(MONITOR_SINK_NAME)
    return [sink for sink in system_sinks if sink not in virt]


def hardware_sink_label(config: Mapping[str, Any], sink_name: str) -> str:
    mappings = config.get("mappings", {})
    if isinstance(mappings, dict):
        for mapping in mappings.values():
            if (
                isinstance(mapping, dict)
                and mapping.get("type") == "Sink"
                and mapping.get("target") == sink_name
            ):
                label = str(mapping.get("label", "")).strip()
                if label:
                    return label
    return sink_name


def monitor_sink_candidates(
    config: Mapping[str, Any],
    system_sinks: Iterable[str],
    current_monitor_sink: str = "",
) -> list[str]:
    """Collect ordered output sink options for `MonitorSource` mappings."""
    candidates = list(hardware_sinks(config, system_sinks))
    mappings = config.get("mappings", {})
    if isinstance(mappings, dict):
        for mapping in mappings.values():
            if isinstance(mapping, dict) and mapping.get("type") == "Sink":
                target = mapping.get("target")
                if target and target not in candidates:
                    candidates.append(str(target))
    curr = current_monitor_sink.strip()
    if curr and curr not in candidates:
        candidates.append(curr)
    return candidates


def validate_virtual_sink(
    config: Mapping[str, Any],
    label: str,
    name: str,
    edit_idx: int | None = None,
) -> str | None:
    """Validate virtual sink inputs and return a user-facing error message or None."""
    clean_label = label.strip()
    clean_name = name.strip()
    if not clean_label or not clean_name:
        return "Anzeigename und interner Name dürfen nicht leer sein."

    for idx, vs in enumerate(config.get("virtual_sinks", [])):
        if idx != edit_idx and isinstance(vs, dict) and vs.get("name") == clean_name:
            return f"Ein virtueller Sink mit dem Namen '{clean_name}' existiert bereits."

    return None


def build_virtual_sink_entry(
    *,
    label: str,
    name: str,
    channels: str,
    routing_mode: str,
    selected_outputs: Iterable[str],
    selected_apps: Iterable[str],
    extra_apps_csv: str = "",
) -> VirtualSinkDict:
    """Normalize form values into a virtual sink config dictionary."""
    outputs = list(selected_outputs) if routing_mode == "fixed" else []
    apps = list(selected_apps)
    for extra in extra_apps_csv.split(","):
        cleaned = extra.strip()
        if cleaned and cleaned not in apps:
            apps.append(cleaned)

    entry: VirtualSinkDict = {
        "name": name.strip(),
        "label": label.strip(),
        "outputs": outputs,
        "apps": apps,
    }
    if channels == "5.1":
        entry["channels"] = "5.1"
    return entry


def upsert_virtual_sink(
    config: ConfigDict,
    entry: VirtualSinkDict,
    edit_idx: int | None = None,
) -> None:
    """Insert or update a virtual sink and update dependent mappings on rename."""
    virtual_sinks: list[VirtualSinkDict] = config.setdefault("virtual_sinks", [])
    if edit_idx is None:
        virtual_sinks.append(entry)
        return

    old_name = virtual_sinks[edit_idx].get("name")
    new_name = entry["name"]
    virtual_sinks[edit_idx] = entry
    if old_name and old_name != new_name:
        for mapping in config.get("mappings", {}).values():
            if (
                isinstance(mapping, dict)
                and mapping.get("type") in VIRTUAL_MAPPING_TYPES
                and mapping.get("target") == old_name
            ):
                mapping["target"] = new_name


def delete_virtual_sink(config: ConfigDict, idx: int) -> VirtualSinkDict:
    """Delete a virtual sink by index and prune orphaned virtual sink mappings."""
    removed = config["virtual_sinks"].pop(idx)
    removed_name = removed.get("name")
    mappings = config.get("mappings", {})
    to_remove = [
        key
        for key, mapping in mappings.items()
        if isinstance(mapping, dict)
        and mapping.get("type") in VIRTUAL_MAPPING_TYPES
        and mapping.get("target") == removed_name
    ]
    for key in to_remove:
        mappings.pop(key, None)
    return removed


def parse_int_field(raw: str, default: int, *, minimum: int | None = None) -> int:
    """Parse an integer text field with fallback default and optional lower bound."""
    try:
        value = int(raw.strip())
    except ValueError:
        return default
    if minimum is not None:
        return max(minimum, value)
    return value


def format_blink_option(led_id: Any) -> str:
    if isinstance(led_id, int) and led_id in LED_NAMES:
        return f"{LED_NAMES[led_id]} (ID {led_id})"
    return NO_BLINK_OPTION


def parse_blink_option(selection: str) -> int | None:
    if not selection or selection == NO_BLINK_OPTION:
        return None
    match = _BLINK_ID_RE.search(selection.strip())
    return int(match.group(1)) if match else None


def build_mapping_entry(
    *,
    mapping_type: str,
    raw_target: str,
    virtual_display_to_name: Mapping[str, str] | None = None,
    raw_monitor_sink: str = "",
    monitor_display_to_name: Mapping[str, str] | None = None,
    release_target: str = "",
    label: str = "",
    slider_min: str = "0",
    slider_max: str = "100",
    slider_debounce: str = "80",
    slider_unit: str = "",
    blink_selection: str = NO_BLINK_OPTION,
) -> MappingDict | None:
    """Build a normalized mapping dictionary, or None when mapping type is `None`."""
    if mapping_type == "None":
        return None

    clean_target = raw_target.strip()
    final_target = (
        virtual_display_to_name.get(clean_target, clean_target)
        if virtual_display_to_name
        else clean_target
    )
    entry: MappingDict = {"type": mapping_type, "target": final_target}

    if mapping_type == "MonitorSource":
        clean_mon = raw_monitor_sink.strip()
        final_mon = (
            monitor_display_to_name.get(clean_mon, clean_mon)
            if monitor_display_to_name
            else clean_mon
        )
        if final_mon:
            entry["monitor_sink"] = final_mon

    clean_release = release_target.strip()
    if mapping_type == "Command" and clean_release:
        entry["release_target"] = clean_release

    clean_label = label.strip()
    if mapping_type in LABEL_CAPABLE_TYPES and clean_label:
        entry["label"] = clean_label

    if mapping_type == "SliderCommand":
        entry["min"] = parse_int_field(slider_min, 0)
        entry["max"] = parse_int_field(slider_max, 100)
        entry["debounce_ms"] = parse_int_field(slider_debounce, 80, minimum=0)
        clean_unit = slider_unit.strip()
        if clean_unit:
            entry["unit"] = clean_unit

    if mapping_type in BLINK_CAPABLE_TYPES:
        blink_led = parse_blink_option(blink_selection)
        if blink_led is not None:
            entry["blink_led"] = blink_led

    return entry


def apply_mapping_update(
    config: ConfigDict,
    midi_id: int,
    *,
    is_static: bool,
    mapping: MappingDict | None,
) -> None:
    """Apply static LED state and mapping entry update to `config`."""
    static_leds: list[int] = config.setdefault("static_leds", [])
    if is_static:
        if midi_id not in static_leds:
            static_leds.append(midi_id)
    elif midi_id in static_leds:
        static_leds.remove(midi_id)

    mid_str = str(midi_id)
    mappings: dict[str, MappingDict] = config.setdefault("mappings", {})
    if mapping is None:
        mappings.pop(mid_str, None)
    else:
        mappings[mid_str] = mapping


def infer_monitor_source_target(config: Mapping[str, Any], midi_id: int) -> str | None:
    """For Rec buttons (64..71), infer the Source target from the matching channel fader."""
    if not (64 <= midi_id <= 71):
        return None
    fader_map = config.get("mappings", {}).get(str(midi_id - 64))
    if isinstance(fader_map, dict) and fader_map.get("type") == "Source" and fader_map.get("target"):
        return str(fader_map["target"])
    return None


def control_button_spec(
    config: Mapping[str, Any],
    midi_id: int,
    label: str,
) -> ControlButtonSpec:
    """Compute button colors, highlight border, and display text for a MIDI control."""
    mappings = config.get("mappings", {})
    raw_mapping = mappings.get(str(midi_id)) if isinstance(mappings, dict) else None
    mapping = raw_mapping if isinstance(raw_mapping, dict) else None
    has_map = mapping is not None
    mapping_type = mapping.get("type") if mapping else None
    is_virtual = has_map and mapping_type in VIRTUAL_MAPPING_TYPES
    is_stat = midi_id in config.get("static_leds", [])
    is_blink_target = isinstance(mappings, dict) and any(
        isinstance(item, dict) and item.get("blink_led") == midi_id
        for item in mappings.values()
    )

    if has_map and is_stat:
        bg, fg = COLORS["both"]
    elif is_virtual:
        bg, fg = COLORS["virtual"]
    elif has_map:
        bg, fg = COLORS["mapping"]
    elif is_stat:
        bg, fg = COLORS["static"]
    else:
        bg, fg = COLORS["unassigned"]

    highlight_color: str | None = None
    if is_blink_target:
        if bg == COLORS["unassigned"][0]:
            bg, fg = COLORS["blink"]
        else:
            highlight_color = COLORS["blink"][0]

    subtitle = ""
    if is_virtual and mapping:
        subtitle = f"\n{virtual_sink_label(config, str(mapping.get('target', '')))[:12]}"
    elif mapping and mapping_type == "MonitorSource":
        mon_sink = str(mapping.get("monitor_sink", "")).strip()
        mon_lbl = hardware_sink_label(config, mon_sink) if mon_sink else "STD"
        subtitle = f"\nMon:{mon_lbl[:8]}"
    elif mapping and mapping_type == "MonitorVolume":
        subtitle = f"\n{str(mapping.get('label') or 'Monitor')[:12]}"
    elif mapping and mapping.get("label"):
        subtitle = f"\n{str(mapping.get('label', ''))[:12]}"
    elif mapping and mapping_type == "Media":
        subtitle = f"\n{str(mapping.get('target', ''))[:12]}"
    elif mapping and mapping_type == "Command" and mapping.get("release_target"):
        subtitle = "\n[PTT]"

    blink_suffix = "\n[B]" if is_blink_target else ""
    display_text = f"{label}\n{midi_id}{subtitle}{blink_suffix}"
    return ControlButtonSpec(
        bg=bg,
        fg=fg,
        highlight_color=highlight_color,
        display_text=display_text,
    )
