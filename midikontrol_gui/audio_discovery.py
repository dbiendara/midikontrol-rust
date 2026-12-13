"""PulseAudio / PipeWire device and running-client discovery via `pactl`."""

from __future__ import annotations

import re
import subprocess
from collections.abc import Callable, Iterable
from dataclasses import dataclass

from .constants import DEFAULT_APPS

_APP_NAME_RE = re.compile(r'application\.name\s*=\s*"([^"]+)"')


@dataclass(frozen=True)
class AudioSnapshot:
    system_sinks: list[str]
    system_sources: list[str]
    running_apps: list[str]


def pactl_output(*args: str) -> str:
    """Run `pactl` with the given arguments and return stdout as text."""
    return subprocess.check_output(["pactl", *args], text=True)


def parse_short_device_names(output: str) -> list[str]:
    """Parse `pactl list <sinks|sources> short` output into device names."""
    names: list[str] = []
    for line in output.splitlines():
        parts = line.split("\t")
        if len(parts) >= 2:
            name = parts[1].strip()
            if name:
                names.append(name)
    return names


def parse_client_apps(output: str, defaults: Iterable[str] = DEFAULT_APPS) -> list[str]:
    """Extract sorted unique application names from `pactl list clients` output."""
    apps = {
        match.group(1).strip()
        for match in _APP_NAME_RE.finditer(output)
        if match.group(1).strip()
    }
    apps.update(defaults)
    return sorted(apps)


def discover_system_audio(runner: Callable[..., str] = pactl_output) -> AudioSnapshot:
    """Query sinks, sources, and client applications with safe fallback on error."""
    try:
        sinks = parse_short_device_names(runner("list", "sinks", "short"))
        sources = parse_short_device_names(runner("list", "sources", "short"))
        clients_out = runner("list", "clients")
        apps = parse_client_apps(clients_out)
        return AudioSnapshot(system_sinks=sinks, system_sources=sources, running_apps=apps)
    except (subprocess.SubprocessError, OSError):
        return AudioSnapshot(
            system_sinks=[],
            system_sources=[],
            running_apps=list(DEFAULT_APPS),
        )
