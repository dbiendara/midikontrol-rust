"""Main Tkinter window for the nanoKONTROL2 Visual Configurator."""

from __future__ import annotations

import tkinter as tk
from pathlib import Path
from tkinter import messagebox, ttk
from typing import Any

from .audio_discovery import discover_system_audio
from .config_store import (
    ConfigDict,
    control_button_spec,
    ensure_service_running,
    get_config_path,
    hardware_sink_label,
    hardware_sinks,
    load_config,
    save_config,
    virtual_sink_label,
    virtual_sink_names,
)
from .constants import COLORS, LEGEND_ITEMS, MARKER_CONTROLS, TRANSPORT_CONTROLS
from .dialogs import open_mapping_editor, open_virtual_sinks_manager
from .midi_learn import start_midi_learn_thread


class MidiConfigApp:
    """Visual configurator GUI for MidiKontrol (nanoKONTROL2)."""

    def __init__(self, root: tk.Tk, *, config_path: Path | None = None) -> None:
        self.root = root
        self.root.title("nanoKONTROL2 Visual Configurator (Voicemeeter Edition)")
        self.root.geometry("1340x780")

        self.config_path: Path = config_path if config_path is not None else get_config_path()
        self.config: ConfigDict = {}
        self.system_sinks: list[str] = []
        self.system_sources: list[str] = []
        self.running_apps: list[str] = []
        self.blink_var: tk.BooleanVar | None = None

        self.load_config()
        self.refresh_system_audio()
        self.setup_ui()

    def load_config(self) -> None:
        self.config = load_config(self.config_path)

    def virtual_sink_names(self) -> set[str]:
        return virtual_sink_names(self.config)

    def virtual_sink_label(self, name: str) -> str:
        return virtual_sink_label(self.config, name)

    def hardware_sinks(self) -> list[str]:
        return hardware_sinks(self.config, self.system_sinks)

    def hardware_sink_label(self, sink_name: str) -> str:
        return hardware_sink_label(self.config, sink_name)

    def refresh_system_audio(self) -> None:
        snapshot = discover_system_audio()
        self.system_sinks = snapshot.system_sinks
        self.system_sources = snapshot.system_sources
        self.running_apps = snapshot.running_apps

    def save_and_restart(self) -> None:
        try:
            save_config(self.config_path, self.config)
            is_active = ensure_service_running()
            if is_active:
                messagebox.showinfo(
                    "Erfolg",
                    "Konfiguration gespeichert.\n"
                    "MidiKontrol übernimmt die Änderungen direkt per Live-Reload (ohne Neustart).",
                )
            else:
                messagebox.showinfo(
                    "Erfolg",
                    "Konfiguration gespeichert und Dienst wieder gestartet.",
                )
        except OSError as err:
            messagebox.showerror(
                "Fehler", f"Konfiguration konnte nicht gespeichert werden: {err}"
            )

    def setup_ui(self) -> None:
        for widget in self.root.winfo_children():
            widget.destroy()

        self._build_toolbar()

        main_container = ttk.Frame(self.root, padding=10)
        main_container.pack(fill="both", expand=True)

        self._build_left_controls(main_container)
        self._build_channels(main_container)

    def _build_toolbar(self) -> None:
        top = ttk.Frame(self.root, padding=10)
        top.pack(fill="x")

        ttk.Button(
            top, text="Anlern-Modus (Service STOP)", command=self.start_learn_mode
        ).pack(side="left")
        ttk.Button(
            top,
            text=f"Virtuelle Sinks ({len(self.config.get('virtual_sinks', []))})",
            command=self.open_virtual_sinks_manager,
        ).pack(side="left", padx=(10, 0))

        legend = ttk.Frame(top)
        legend.pack(side="left", padx=20)
        for label, color_key in LEGEND_ITEMS:
            bg, fg = COLORS[color_key]
            tk.Label(legend, text=label, bg=bg, fg=fg, font=("Arial", 8), padx=5).pack(
                side="left", padx=2
            )

        self.blink_var = tk.BooleanVar(value=bool(self.config.get("enable_blinking", True)))
        ttk.Checkbutton(
            top,
            text="Globales Blinken",
            variable=self.blink_var,
            command=self._on_toggle_blinking,
        ).pack(side="left", padx=10)

        ttk.Button(top, text="Speichern (Live-Reload)", command=self.save_and_restart).pack(
            side="right"
        )

    def _on_toggle_blinking(self) -> None:
        if self.blink_var is not None:
            self.config["enable_blinking"] = self.blink_var.get()

    def _build_left_controls(self, parent: ttk.Frame) -> None:
        left_side = ttk.Frame(parent)
        left_side.pack(side="left", fill="y", padx=(0, 15))

        tc_frame = ttk.LabelFrame(left_side, text="Track / Cycle", padding=5)
        tc_frame.pack(fill="x", pady=(0, 10))
        track_row = ttk.Frame(tc_frame)
        track_row.pack(fill="x")
        self.create_ctrl(track_row, 58, "Track <", side="left", expand=True)
        self.create_ctrl(track_row, 59, "Track >", side="left", expand=True)
        self.create_ctrl(tc_frame, 46, "Cycle", fill="x")

        mkr = ttk.LabelFrame(left_side, text="Marker", padding=5)
        mkr.pack(fill="x", pady=5)
        for mid, name in MARKER_CONTROLS:
            self.create_ctrl(mkr, mid, name, side="left", expand=True)

        tra = ttk.LabelFrame(left_side, text="Transport", padding=5)
        tra.pack(fill="x", pady=5, side="bottom")
        for mid, name in TRANSPORT_CONTROLS:
            self.create_ctrl(tra, mid, name, side="left", expand=True)

    def _build_channels(self, parent: ttk.Frame) -> None:
        chan_frame = ttk.Frame(parent)
        chan_frame.pack(side="left", fill="both", expand=True)
        for i in range(8):
            col = ttk.LabelFrame(chan_frame, text=f"Ch {i + 1}", padding=5)
            col.grid(row=0, column=i, padx=3, sticky="nsew")
            chan_frame.columnconfigure(i, weight=1)
            self.create_ctrl(col, 16 + i, "Knob")
            self.create_ctrl(col, i, "Fader")
            self.create_ctrl(col, 32 + i, "S")
            self.create_ctrl(col, 48 + i, "M")
            self.create_ctrl(col, 64 + i, "R")

    def create_ctrl(
        self, parent: tk.Widget, midi_id: int, label: str, **pack_opts: Any
    ) -> tk.Button:
        spec = control_button_spec(self.config, midi_id, label)
        btn = tk.Button(
            parent,
            text=spec.display_text,
            bg=spec.bg,
            fg=spec.fg,
            font=("Arial", 8, "bold"),
            command=lambda m=midi_id: self.edit_mapping(m),
        )
        if spec.highlight_color:
            btn.config(highlightbackground=spec.highlight_color, highlightthickness=3)

        opts: dict[str, Any] = dict(pack_opts) if pack_opts else {"fill": "x"}
        opts.setdefault("padx", 1)
        opts.setdefault("pady", 1)
        btn.pack(**opts)
        return btn

    def open_virtual_sinks_manager(self) -> None:
        open_virtual_sinks_manager(
            self.root,
            self.config,
            self.hardware_sinks,
            self.running_apps,
            on_changed=self.setup_ui,
        )

    def edit_mapping(self, midi_id: int) -> None:
        open_mapping_editor(
            self.root,
            self.config,
            self.system_sinks,
            self.hardware_sinks,
            self.system_sources,
            midi_id,
            on_changed=self.setup_ui,
        )

    def start_learn_mode(self) -> None:
        start_midi_learn_thread(
            on_control=lambda ctrl: self.root.after(0, lambda c=ctrl: self.edit_mapping(c)),
            on_error=lambda err: self.root.after(
                0, lambda e=err: messagebox.showerror("Fehler", f"MIDI Fehler: {e}")
            ),
        )
        messagebox.showinfo(
            "Anlern-Modus", "Bewege einen Regler oder drücke eine Taste am Gerät."
        )


def main() -> None:
    tk_root = tk.Tk()
    MidiConfigApp(tk_root)
    tk_root.mainloop()
