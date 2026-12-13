#!/usr/bin/env python3
"""Symlink-safe executable entrypoint for the MidiKontrol Visual Configurator."""

from __future__ import annotations

import sys
from pathlib import Path


def ensure_package_path(entry_file: str | Path = __file__) -> Path:
    """Resolve symlinks on `entry_file` and prepend its directory to `sys.path`."""
    repo_dir = Path(entry_file).resolve().parent
    repo_dir_str = str(repo_dir)
    if repo_dir_str not in sys.path:
        sys.path.insert(0, repo_dir_str)
    return repo_dir


ensure_package_path(__file__)

from midikontrol_gui import MidiConfigApp, get_config_path, main, slugify_sink_name  # noqa: E402

__all__ = [
    "MidiConfigApp",
    "ensure_package_path",
    "get_config_path",
    "main",
    "slugify_sink_name",
]


if __name__ == "__main__":
    main()
