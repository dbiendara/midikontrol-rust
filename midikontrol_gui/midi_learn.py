"""MIDI learn helper for capturing nanoKONTROL2 control_change messages."""

from __future__ import annotations

import subprocess
import threading
from collections.abc import Callable, Iterable

from .constants import NANOKONTROL_PORT_SUBSTRING, SERVICE_NAME


class MidiLearnError(RuntimeError):
    """Raised when MIDI learn cannot open or locate the controller."""


def _backend_error_types() -> tuple[type[BaseException], ...]:
    errors: list[type[BaseException]] = [
        MidiLearnError,
        OSError,
        RuntimeError,
        ValueError,
        ImportError,
    ]
    try:
        import rtmidi  # type: ignore[import-not-found]

        rtmidi_err = getattr(rtmidi, "RtMidiError", None)
        if isinstance(rtmidi_err, type) and issubclass(rtmidi_err, BaseException):
            errors.append(rtmidi_err)
    except ImportError:
        pass
    return tuple(errors)


def find_nanokontrol_port(
    input_names: Iterable[str],
    matcher: str = NANOKONTROL_PORT_SUBSTRING,
) -> str:
    """Find the first MIDI input port matching `matcher` or raise `MidiLearnError`."""
    for name in input_names:
        if matcher in name:
            return name
    raise MidiLearnError(f"Kein {matcher} MIDI-Eingang gefunden.")


def stop_service(service_name: str = SERVICE_NAME) -> None:
    """Stop the systemd user service so the configurator can open the MIDI device."""
    subprocess.run(["systemctl", "--user", "stop", service_name], check=False)


def listen_for_control_change(
    on_control: Callable[[int], None],
    on_error: Callable[[str], None],
    *,
    matcher: str = NANOKONTROL_PORT_SUBSTRING,
) -> None:
    """Block until a `control_change` event arrives and invoke `on_control`."""
    try:
        import mido

        port = find_nanokontrol_port(mido.get_input_names(), matcher=matcher)
        with mido.open_input(port) as inport:
            for msg in inport:
                if msg.type == "control_change":
                    on_control(int(msg.control))
                    break
    except _backend_error_types() as err:
        on_error(str(err))


def start_midi_learn_thread(
    on_control: Callable[[int], None],
    on_error: Callable[[str], None],
    *,
    service_name: str = SERVICE_NAME,
    matcher: str = NANOKONTROL_PORT_SUBSTRING,
) -> threading.Thread:
    """Stop the daemon and launch a daemon thread listening for one MIDI CC."""
    stop_service(service_name)
    thread = threading.Thread(
        target=listen_for_control_change,
        args=(on_control, on_error),
        kwargs={"matcher": matcher},
        daemon=True,
    )
    thread.start()
    return thread
