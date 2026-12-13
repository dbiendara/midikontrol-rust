"""Modular Tkinter visual configurator package for MidiKontrol."""

from .app import MidiConfigApp, main
from .config_store import get_config_path, slugify_sink_name

__all__ = [
    "MidiConfigApp",
    "get_config_path",
    "main",
    "slugify_sink_name",
]
