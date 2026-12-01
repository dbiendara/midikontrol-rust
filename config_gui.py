import json
import os
import re
import subprocess
import threading
import tkinter as tk
from pathlib import Path
from tkinter import messagebox, ttk

import mido

SERVICE_NAME = "midicontrol.service"
DEFAULT_APPS = ("spotify", "firefox", "vivaldi", "mpv", "discord", "steam", "obs")
MAPPING_TYPES = (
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
    "None",
)
MEDIA_TARGETS = (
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

COLORS = {
    "unassigned": ("#424242", "white"),
    "mapping": ("#2e7d32", "white"),
    "virtual": ("#00695c", "white"),
    "static": ("#1565c0", "white"),
    "both": ("#6a1b9a", "white"),
    "blink": ("#ff8f00", "black"),
}

# Mapping von MIDI-IDs zu lesbaren Namen
LED_NAMES = {
    32: "Ch 1 - Solo", 33: "Ch 2 - Solo", 34: "Ch 3 - Solo", 35: "Ch 4 - Solo",
    36: "Ch 5 - Solo", 37: "Ch 6 - Solo", 38: "Ch 7 - Solo", 39: "Ch 8 - Solo",
    48: "Ch 1 - Mute", 49: "Ch 2 - Mute", 50: "Ch 3 - Mute", 51: "Ch 4 - Mute",
    52: "Ch 5 - Mute", 53: "Ch 6 - Mute", 54: "Ch 7 - Mute", 55: "Ch 8 - Mute",
    64: "Ch 1 - Rec", 65: "Ch 2 - Rec", 66: "Ch 3 - Rec", 67: "Ch 4 - Rec",
    68: "Ch 5 - Rec", 69: "Ch 6 - Rec", 70: "Ch 7 - Rec", 71: "Ch 8 - Rec",
    41: "Play", 42: "Stop", 43: "Rewind", 44: "Fast Forward", 45: "Record", 46: "Cycle",
    58: "Track <", 59: "Track >",
    60: "Marker Set", 61: "Marker <", 62: "Marker >",
}

_APP_NAME_RE = re.compile(r'application\.name\s*=\s*"([^"]+)"')
_SLUG_RE = re.compile(r"[^a-z0-9]+")


def slugify_sink_name(label: str) -> str:
    slug = _SLUG_RE.sub("_", label.strip().lower()).strip("_")
    return f"mk_{slug}" if slug else "mk_kanal"


def get_config_path() -> Path:
    xdg = os.environ.get("XDG_CONFIG_HOME")
    base = Path(xdg) if xdg else Path.home() / ".config"
    return base / "midicontrol" / "config.json"


def _pactl_output(*args: str) -> str:
    return subprocess.check_output(["pactl", *args], text=True)


def _parse_short_device_names(output: str) -> list[str]:
    names = []
    for line in output.splitlines():
        parts = line.split("\t")
        if len(parts) >= 2 and parts[1].strip():
            names.append(parts[1].strip())
    return names


class MidiConfigApp:
    def __init__(self, root: tk.Tk):
        self.root = root
        self.root.title("nanoKONTROL2 Visual Configurator (Voicemeeter Edition)")
        self.root.geometry("1340x780")

        self.config_path = get_config_path()
        self.config: dict = {}
        self.system_sinks: list[str] = []
        self.system_sources: list[str] = []
        self.running_apps: list[str] = []

        self.load_config()
        self.refresh_system_audio()
        self.setup_ui()

    def load_config(self) -> None:
        try:
            with self.config_path.open("r", encoding="utf-8") as f:
                self.config = json.load(f)
            self.config.setdefault("enable_blinking", True)
            self.config.setdefault("static_leds", [])
            self.config.setdefault("virtual_sinks", [])
            self.config.setdefault("mappings", {})
        except (OSError, json.JSONDecodeError):
            self.config = {
                "enable_blinking": True,
                "static_leds": [],
                "virtual_sinks": [],
                "mappings": {},
            }

    def virtual_sink_names(self) -> set[str]:
        return {
            vs["name"]
            for vs in self.config.get("virtual_sinks", [])
            if isinstance(vs, dict) and vs.get("name")
        }

    def virtual_sink_label(self, name: str) -> str:
        for vs in self.config.get("virtual_sinks", []):
            if vs.get("name") == name:
                return vs.get("label") or name
        return name

    def hardware_sinks(self) -> list[str]:
        virt = self.virtual_sink_names()
        virt.add("mk_monitor")
        return [s for s in self.system_sinks if s not in virt]

    def hardware_sink_label(self, sink_name: str) -> str:
        for m in self.config.get("mappings", {}).values():
            if isinstance(m, dict) and m.get("type") == "Sink" and m.get("target") == sink_name:
                lbl = str(m.get("label", "")).strip()
                if lbl:
                    return lbl
        return sink_name

    def refresh_system_audio(self) -> None:
        try:
            self.system_sinks = _parse_short_device_names(_pactl_output("list", "sinks", "short"))
            self.system_sources = _parse_short_device_names(_pactl_output("list", "sources", "short"))
            clients_out = _pactl_output("list", "clients")
            apps = {m.group(1).strip() for m in _APP_NAME_RE.finditer(clients_out) if m.group(1).strip()}
            apps.update(DEFAULT_APPS)
            self.running_apps = sorted(apps)
        except (subprocess.SubprocessError, OSError):
            self.system_sinks = []
            self.system_sources = []
            self.running_apps = list(DEFAULT_APPS)

    def save_and_restart(self) -> None:
        try:
            self.config_path.parent.mkdir(parents=True, exist_ok=True)
            with self.config_path.open("w", encoding="utf-8") as f:
                json.dump(self.config, f, indent=2, ensure_ascii=False)
                f.write("\n")
            is_active = (
                subprocess.run(
                    ["systemctl", "--user", "is-active", "--quiet", SERVICE_NAME],
                    check=False,
                ).returncode
                == 0
            )
            if is_active:
                messagebox.showinfo(
                    "Erfolg",
                    "Konfiguration gespeichert.\n"
                    "MidiKontrol übernimmt die Änderungen direkt per Live-Reload (ohne Neustart).",
                )
            else:
                subprocess.run(["systemctl", "--user", "start", SERVICE_NAME], check=False)
                messagebox.showinfo(
                    "Erfolg",
                    "Konfiguration gespeichert und Dienst wieder gestartet.",
                )
        except OSError as err:
            messagebox.showerror("Fehler", f"Konfiguration konnte nicht gespeichert werden: {err}")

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

        ttk.Button(top, text="Anlern-Modus (Service STOP)", command=self.start_learn_mode).pack(side="left")
        ttk.Button(
            top,
            text=f"Virtuelle Sinks ({len(self.config.get('virtual_sinks', []))})",
            command=self.open_virtual_sinks_manager,
        ).pack(side="left", padx=(10, 0))

        legend = ttk.Frame(top)
        legend.pack(side="left", padx=20)
        legend_items = [
            ("Hardware/Media", *COLORS["mapping"]),
            ("Virtueller Sink", *COLORS["virtual"]),
            ("Statisch", *COLORS["static"]),
            ("Beides", *COLORS["both"]),
            ("Blink-Indikator", *COLORS["blink"]),
        ]
        for label, bg, fg in legend_items:
            tk.Label(legend, text=label, bg=bg, fg=fg, font=("Arial", 8), padx=5).pack(side="left", padx=2)

        self.blink_var = tk.BooleanVar(value=self.config.get("enable_blinking", True))
        ttk.Checkbutton(
            top,
            text="Globales Blinken",
            variable=self.blink_var,
            command=lambda: self.config.update({"enable_blinking": self.blink_var.get()}),
        ).pack(side="left", padx=10)

        ttk.Button(top, text="Speichern (Live-Reload)", command=self.save_and_restart).pack(side="right")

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
        for mid, name in ((60, "Set"), (61, "<"), (62, ">")):
            self.create_ctrl(mkr, mid, name, side="left", expand=True)

        tra = ttk.LabelFrame(left_side, text="Transport", padding=5)
        tra.pack(fill="x", pady=5, side="bottom")
        for mid, name in ((43, "<<"), (44, ">>"), (42, "Stop"), (41, "Play"), (45, "Rec")):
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

    def create_ctrl(self, parent: tk.Widget, midi_id: int, label: str, **pack_opts) -> None:
        mid_str = str(midi_id)
        mapping = self.config["mappings"].get(mid_str)
        has_map = mapping is not None
        is_virtual = has_map and mapping.get("type") in ("VirtualSink", "MuteVirtualSink")
        is_stat = midi_id in self.config["static_leds"]
        is_blink_target = any(m.get("blink_led") == midi_id for m in self.config["mappings"].values())

        if has_map and is_stat:
            color, fg_color = COLORS["both"]
        elif is_virtual:
            color, fg_color = COLORS["virtual"]
        elif has_map:
            color, fg_color = COLORS["mapping"]
        elif is_stat:
            color, fg_color = COLORS["static"]
        else:
            color, fg_color = COLORS["unassigned"]

        hl_color = None
        if is_blink_target:
            if color == COLORS["unassigned"][0]:
                color, fg_color = COLORS["blink"]
            else:
                hl_color = COLORS["blink"][0]

        subtitle = ""
        if is_virtual and mapping:
            subtitle = f"\n{self.virtual_sink_label(mapping.get('target', ''))[:12]}"
        elif has_map and mapping and mapping.get("type") == "MonitorSource":
            mon_sink = str(mapping.get("monitor_sink", "")).strip()
            mon_lbl = self.hardware_sink_label(mon_sink) if mon_sink else "STD"
            subtitle = f"\nMon:{mon_lbl[:8]}"
        elif has_map and mapping and mapping.get("type") == "MonitorVolume":
            subtitle = f"\n{str(mapping.get('label') or 'Monitor')[:12]}"
        elif has_map and mapping and mapping.get("label"):
            subtitle = f"\n{str(mapping.get('label', ''))[:12]}"
        elif has_map and mapping and mapping.get("type") == "Media":
            subtitle = f"\n{mapping.get('target', '')[:12]}"
        elif has_map and mapping and mapping.get("type") == "Command" and mapping.get("release_target"):
            subtitle = "\n[PTT]"

        display_text = f"{label}\n{midi_id}{subtitle}" + ("\n[B]" if is_blink_target else "")
        btn = tk.Button(
            parent,
            text=display_text,
            bg=color,
            fg=fg_color,
            font=("Arial", 8, "bold"),
            command=lambda m=midi_id: self.edit_mapping(m),
        )
        if hl_color:
            btn.config(highlightbackground=hl_color, highlightthickness=3)

        if not pack_opts:
            pack_opts = {"fill": "x", "padx": 1, "pady": 1}
        else:
            pack_opts.setdefault("padx", 1)
            pack_opts.setdefault("pady", 1)
        btn.pack(**pack_opts)

    # ------------------------------------------------------------------
    # Virtual Sinks Manager
    # ------------------------------------------------------------------
    def open_virtual_sinks_manager(self) -> None:
        win = tk.Toplevel(self.root)
        win.title("Virtuelle Sinks verwalten")
        win.geometry("680x440")
        win.transient(self.root)

        ttk.Label(
            win,
            text="Virtuelle Mixer-Kanäle (Voicemeeter-Stil)",
            font=("Arial", 11, "bold"),
        ).pack(pady=(10, 4))
        ttk.Label(
            win,
            text="Jeder virtuelle Sink erscheint in KDE / pavucontrol als eigener Ausgang und kann auf Fader gelegt werden.",
            font=("Arial", 9),
        ).pack(pady=(0, 8))

        cols = ("label", "name", "channels", "routing", "apps")
        tree = ttk.Treeview(win, columns=cols, show="headings", height=11)
        tree.heading("label", text="Anzeigename")
        tree.heading("name", text="Sink-ID")
        tree.heading("channels", text="Kanäle")
        tree.heading("routing", text="Ausgang (Routing)")
        tree.heading("apps", text="Auto-Routing Apps")
        tree.column("label", width=110)
        tree.column("name", width=110)
        tree.column("channels", width=70)
        tree.column("routing", width=180)
        tree.column("apps", width=180)
        tree.pack(fill="both", expand=True, padx=12, pady=5)

        def populate() -> None:
            tree.delete(*tree.get_children())
            for idx, vs in enumerate(self.config.get("virtual_sinks", [])):
                outputs = vs.get("outputs") or []
                channels = "5.1" if vs.get("channels") == "5.1" else "Stereo"
                routing = "Dynamisch (Standard-Ausgang)" if not outputs else f"Fest ({len(outputs)}): {', '.join(outputs)}"
                apps = ", ".join(vs.get("apps") or []) or "Manuell (KDE/pavucontrol)"
                tree.insert("", tk.END, iid=str(idx), values=(vs.get("label", ""), vs.get("name", ""), channels, routing, apps))

        def selected_index() -> int | None:
            sel = tree.selection()
            return int(sel[0]) if sel else None

        def add_sink() -> None:
            self._edit_virtual_sink_dialog(win, None, populate)

        def edit_sink() -> None:
            idx = selected_index()
            if idx is None:
                messagebox.showwarning("Hinweis", "Bitte zuerst einen virtuellen Sink auswählen.", parent=win)
                return
            self._edit_virtual_sink_dialog(win, idx, populate)

        def delete_sink() -> None:
            idx = selected_index()
            if idx is None:
                return
            vs = self.config["virtual_sinks"][idx]
            if not messagebox.askyesno(
                "Löschen",
                f"Virtuellen Sink '{vs.get('label')}' ({vs.get('name')}) wirklich löschen?",
                parent=win,
            ):
                return
            removed_name = vs.get("name")
            self.config["virtual_sinks"].pop(idx)
            # Remove orphaned mappings referencing this virtual sink
            to_remove = [
                k
                for k, m in self.config["mappings"].items()
                if m.get("type") in ("VirtualSink", "MuteVirtualSink") and m.get("target") == removed_name
            ]
            for k in to_remove:
                self.config["mappings"].pop(k, None)
            populate()
            self.setup_ui()

        btn_row = ttk.Frame(win, padding=10)
        btn_row.pack(fill="x")
        ttk.Button(btn_row, text="+ Neuer Virtueller Sink", command=add_sink).pack(side="left")
        ttk.Button(btn_row, text="Bearbeiten", command=edit_sink).pack(side="left", padx=8)
        ttk.Button(btn_row, text="Löschen", command=delete_sink).pack(side="left")
        ttk.Button(btn_row, text="Schließen", command=win.destroy).pack(side="right")

        tree.bind("<Double-1>", lambda _e: edit_sink())
        populate()

    def _edit_virtual_sink_dialog(self, parent: tk.Toplevel, edit_idx: int | None, on_done) -> None:
        existing = self.config["virtual_sinks"][edit_idx] if edit_idx is not None else None

        dlg = tk.Toplevel(parent)
        dlg.title("Virtueller Sink bearbeiten" if existing else "Neuer Virtueller Sink")
        dlg.geometry("520x680")
        dlg.transient(parent)

        ttk.Label(dlg, text="Anzeigename (z.B. Musik, Browser, Games, Voice):").pack(anchor="w", padx=16, pady=(12, 2))
        label_var = tk.StringVar(value=existing.get("label", "") if existing else "")
        label_entry = ttk.Entry(dlg, textvariable=label_var)
        label_entry.pack(fill="x", padx=16)

        ttk.Label(dlg, text="Interner PipeWire-Name (z.B. mk_musik):").pack(anchor="w", padx=16, pady=(10, 2))
        name_var = tk.StringVar(value=existing.get("name", "") if existing else "")
        name_entry = ttk.Entry(dlg, textvariable=name_var)
        name_entry.pack(fill="x", padx=16)

        auto_slug = existing is None

        def on_label_change(*_args) -> None:
            if auto_slug:
                name_var.set(slugify_sink_name(label_var.get()))

        label_var.trace_add("write", on_label_change)

        # Channel layout section (Stereo vs 5.1)
        ch_frame = ttk.Frame(dlg)
        ch_frame.pack(fill="x", padx=16, pady=(10, 0))
        ttk.Label(ch_frame, text="Kanal-Layout:", font=("Arial", 9, "bold")).pack(side="left", padx=(0, 12))
        channels_var = tk.StringVar(value=existing.get("channels", "stereo") if existing else "stereo")
        ttk.Radiobutton(ch_frame, text="Stereo (2.0)", variable=channels_var, value="stereo").pack(side="left", padx=4)
        ttk.Radiobutton(ch_frame, text="5.1 Surround (6-Kanal)", variable=channels_var, value="5.1").pack(side="left", padx=8)

        # Routing section
        ttk.Separator(dlg, orient="horizontal").pack(fill="x", padx=16, pady=12)
        ttk.Label(dlg, text="Audio-Routing (Ziel-Ausgang):", font=("Arial", 9, "bold")).pack(anchor="w", padx=16)

        existing_outputs = list(existing.get("outputs", [])) if existing else []
        routing_mode = tk.StringVar(value="fixed" if existing_outputs else "dynamic")

        ttk.Radiobutton(
            dlg,
            text="Dynamisch: Folgt automatisch dem Standard-Ausgang (Default Sink)",
            variable=routing_mode,
            value="dynamic",
        ).pack(anchor="w", padx=20, pady=2)
        ttk.Radiobutton(
            dlg,
            text="Fest (Voicemeeter A1/A2-Bus): An ausgewählte Hardware-Ausgänge senden",
            variable=routing_mode,
            value="fixed",
        ).pack(anchor="w", padx=20, pady=2)

        hw_frame = ttk.Frame(dlg)
        hw_frame.pack(fill="x", padx=24, pady=(4, 8))
        hw_list = tk.Listbox(hw_frame, selectmode="multiple", height=4, exportselection=False)
        hw_scroll = ttk.Scrollbar(hw_frame, orient="vertical", command=hw_list.yview)
        hw_list.config(yscrollcommand=hw_scroll.set)
        hw_list.pack(side="left", fill="x", expand=True)
        hw_scroll.pack(side="right", fill="y")

        all_hw = sorted(set(self.hardware_sinks()).union(existing_outputs))
        for idx, sink in enumerate(all_hw):
            hw_list.insert(tk.END, sink)
            if sink in existing_outputs:
                hw_list.select_set(idx)

        def update_hw_state(*_args) -> None:
            state = "normal" if routing_mode.get() == "fixed" else "disabled"
            hw_list.config(state=state)

        routing_mode.trace_add("write", update_hw_state)
        update_hw_state()

        # Optional Auto-Routing Apps section
        ttk.Separator(dlg, orient="horizontal").pack(fill="x", padx=16, pady=10)
        ttk.Label(
            dlg,
            text="Optionales Auto-Routing für Anwendungen (leer lassen = rein manuell):",
            font=("Arial", 9, "bold"),
        ).pack(anchor="w", padx=16)

        app_frame = ttk.Frame(dlg)
        app_frame.pack(fill="both", expand=True, padx=24, pady=(4, 6))
        app_list = tk.Listbox(app_frame, selectmode="multiple", height=6, exportselection=False)
        app_scroll = ttk.Scrollbar(app_frame, orient="vertical", command=app_list.yview)
        app_list.config(yscrollcommand=app_scroll.set)
        app_list.pack(side="left", fill="both", expand=True)
        app_scroll.pack(side="right", fill="y")

        existing_apps = list(existing.get("apps", [])) if existing else []
        all_apps = sorted(set(self.running_apps).union(existing_apps))
        for idx, app in enumerate(all_apps):
            app_list.insert(tk.END, app)
            if app in existing_apps:
                app_list.select_set(idx)

        ttk.Label(dlg, text="Weitere App-Namen (kommagetrennt, optional):").pack(anchor="w", padx=24)
        extra_apps_var = tk.StringVar()
        ttk.Entry(dlg, textvariable=extra_apps_var).pack(fill="x", padx=24, pady=(2, 10))

        def save_vs() -> None:
            lbl = label_var.get().strip()
            name = name_var.get().strip()
            if not lbl or not name:
                messagebox.showerror("Fehler", "Anzeigename und interner Name dürfen nicht leer sein.", parent=dlg)
                return

            # Check duplicate names
            for i, vs in enumerate(self.config["virtual_sinks"]):
                if i != edit_idx and vs.get("name") == name:
                    messagebox.showerror("Fehler", f"Ein virtueller Sink mit dem Namen '{name}' existiert bereits.", parent=dlg)
                    return

            outputs = [hw_list.get(i) for i in hw_list.curselection()] if routing_mode.get() == "fixed" else []
            apps = [app_list.get(i) for i in app_list.curselection()]
            for extra in extra_apps_var.get().split(","):
                cleaned = extra.strip()
                if cleaned and cleaned not in apps:
                    apps.append(cleaned)

            entry: dict = {"name": name, "label": lbl, "outputs": outputs, "apps": apps}
            if channels_var.get() == "5.1":
                entry["channels"] = "5.1"
            if edit_idx is None:
                self.config["virtual_sinks"].append(entry)
            else:
                old_name = self.config["virtual_sinks"][edit_idx].get("name")
                self.config["virtual_sinks"][edit_idx] = entry
                if old_name and old_name != name:
                    for m in self.config["mappings"].values():
                        if m.get("type") in ("VirtualSink", "MuteVirtualSink") and m.get("target") == old_name:
                            m["target"] = name

            dlg.destroy()
            on_done()
            self.setup_ui()

        ttk.Button(dlg, text="Speichern", command=save_vs).pack(pady=(4, 14))

    # ------------------------------------------------------------------
    # MIDI Control Mapping Editor
    # ------------------------------------------------------------------
    def edit_mapping(self, midi_id: int) -> None:
        mid_str = str(midi_id)
        current = self.config["mappings"].get(mid_str, {"type": "None", "target": ""})

        win = tk.Toplevel(self.root)
        win.title(f"Konfig ID {midi_id}")
        win.geometry("520x670")
        win.transient(self.root)

        ttk.Label(
            win,
            text=f"ID {midi_id} ({LED_NAMES.get(midi_id, 'Control')})",
            font=("Arial", 10, "bold"),
        ).pack(pady=10)

        static_var = tk.BooleanVar(value=midi_id in self.config["static_leds"])
        ttk.Checkbutton(win, text="Statisch leuchten (Dauerlicht)", variable=static_var).pack(pady=5)
        ttk.Separator(win, orient="horizontal").pack(fill="x", padx=20, pady=10)

        ttk.Label(win, text="Funktion (Typ):").pack()
        type_var = tk.StringVar(value=current["type"])
        type_cb = ttk.Combobox(win, textvariable=type_var, values=MAPPING_TYPES, state="readonly")
        type_cb.pack(pady=5)

        ttk.Label(win, text="Ziel (Target):").pack(pady=(8, 2))
        target_var = tk.StringVar(value=current["target"])
        target_cb = ttk.Combobox(win, textvariable=target_var, width=48)
        target_cb.pack(padx=30, pady=5)

        default_monitor_label = "Standard-Ausgang (Default Sink)"
        ttk.Label(win, text="Monitor-Ausgabegerät (nur für MonitorSource):").pack(pady=(8, 2))
        monitor_sink_var = tk.StringVar(value=current.get("monitor_sink", ""))
        monitor_sink_cb = ttk.Combobox(win, textvariable=monitor_sink_var, width=48)
        monitor_sink_cb.pack(padx=30, pady=4)

        ttk.Label(win, text="Release-Befehl beim Loslassen (optional, Push-to-Talk für Command):").pack(pady=(8, 2))
        release_target_var = tk.StringVar(value=current.get("release_target", ""))
        release_target_entry = ttk.Entry(win, textvariable=release_target_var, width=48)
        release_target_entry.pack(padx=30, pady=4)

        ttk.Label(win, text="Anzeigename im OSD (optional, für Sink / Source / MonitorSource / Command):").pack(pady=(10, 2))
        label_var = tk.StringVar(value=current.get("label", ""))
        label_entry = ttk.Entry(win, textvariable=label_var, width=40)
        label_entry.pack(padx=30, pady=4)

        ttk.Label(win, text="Blink-LED (optional, für VirtualSink / MonitorVolume):").pack(pady=(12, 0))
        blink_opts = ["Keine"] + [f"{name} (ID {led_id})" for led_id, name in LED_NAMES.items() if led_id != midi_id]
        blink_var = tk.StringVar()
        curr_blink = current.get("blink_led")
        blink_var.set(f"{LED_NAMES[curr_blink]} (ID {curr_blink})" if curr_blink in LED_NAMES else "Keine")
        blink_cb = ttk.Combobox(win, textvariable=blink_var, values=blink_opts, state="readonly", width=32)
        blink_cb.pack(pady=5)

        virtual_display_to_name: dict[str, str] = {}
        monitor_display_to_name: dict[str, str] = {}

        def update_ui_elements(_event=None) -> None:
            mapping_type = type_var.get()
            blink_cb.config(
                state="readonly" if mapping_type in ("VirtualSink", "MonitorVolume") else "disabled"
            )
            label_entry.config(
                state="normal"
                if mapping_type in ("Sink", "Source", "MonitorSource", "MonitorVolume", "Command")
                else "disabled"
            )
            release_target_entry.config(state="normal" if mapping_type == "Command" else "disabled")
            virtual_display_to_name.clear()
            monitor_display_to_name.clear()

            if mapping_type == "MonitorSource":
                all_sinks = list(self.hardware_sinks())
                for m in self.config.get("mappings", {}).values():
                    if isinstance(m, dict) and m.get("type") == "Sink" and m.get("target"):
                        if m["target"] not in all_sinks:
                            all_sinks.append(m["target"])
                curr_mon = str(current.get("monitor_sink", "")).strip()
                if curr_mon and curr_mon not in all_sinks:
                    all_sinks.append(curr_mon)

                mon_opts = [default_monitor_label]
                monitor_display_to_name[default_monitor_label] = ""
                selected_mon = default_monitor_label
                for sink in all_sinks:
                    lbl = self.hardware_sink_label(sink)
                    disp = f"{lbl} ({sink})" if lbl != sink else sink
                    monitor_display_to_name[disp] = sink
                    mon_opts.append(disp)
                    if sink == curr_mon:
                        selected_mon = disp
                monitor_sink_cb["values"] = mon_opts
                monitor_sink_cb.config(state="normal")
                if not monitor_sink_var.get().strip() or monitor_sink_var.get().strip() == curr_mon:
                    monitor_sink_var.set(selected_mon)
            else:
                monitor_sink_cb.config(state="disabled")
                monitor_sink_cb["values"] = []

            if mapping_type in ("VirtualSink", "MuteVirtualSink"):
                opts = []
                selected_display = current["target"]
                for vs in self.config.get("virtual_sinks", []):
                    disp = f"{vs.get('label', vs['name'])} ({vs['name']})"
                    virtual_display_to_name[disp] = vs["name"]
                    opts.append(disp)
                    if vs["name"] == current["target"]:
                        selected_display = disp
                target_cb["values"] = opts
                target_cb.config(state="readonly" if opts else "normal")
                if selected_display in virtual_display_to_name:
                    target_var.set(selected_display)
            elif mapping_type in ("Sink", "MuteSink"):
                target_cb.config(state="normal")
                target_cb["values"] = self.hardware_sinks()
            elif mapping_type in ("Source", "MuteSource", "MonitorSource"):
                target_cb.config(state="normal")
                target_cb["values"] = self.system_sources
                if mapping_type == "MonitorSource" and not target_var.get().strip() and 64 <= midi_id <= 71:
                    fader_map = self.config.get("mappings", {}).get(str(midi_id - 64))
                    if isinstance(fader_map, dict) and fader_map.get("type") == "Source" and fader_map.get("target"):
                        target_var.set(fader_map["target"])
            elif mapping_type == "MonitorVolume":
                target_cb.config(state="readonly")
                target_cb["values"] = ("mk_monitor",)
                target_var.set("mk_monitor")
                if not label_var.get().strip():
                    label_var.set("Monitor")
            elif mapping_type == "Media":
                target_cb.config(state="readonly")
                target_cb["values"] = MEDIA_TARGETS
            elif mapping_type == "Command":
                target_cb.config(state="normal")
                target_cb["values"] = ()
            else:
                target_cb.config(state="disabled")
                target_cb["values"] = []

        type_cb.bind("<<ComboboxSelected>>", update_ui_elements)
        update_ui_elements()

        def save() -> None:
            if static_var.get():
                if midi_id not in self.config["static_leds"]:
                    self.config["static_leds"].append(midi_id)
            elif midi_id in self.config["static_leds"]:
                self.config["static_leds"].remove(midi_id)

            mapping_type = type_var.get()
            if mapping_type == "None":
                self.config["mappings"].pop(mid_str, None)
            else:
                raw_target = target_var.get().strip()
                final_target = virtual_display_to_name.get(raw_target, raw_target)
                new_map: dict = {"type": mapping_type, "target": final_target}
                if mapping_type == "MonitorSource":
                    raw_mon = monitor_sink_var.get().strip()
                    final_mon = monitor_display_to_name.get(raw_mon, raw_mon)
                    if final_mon:
                        new_map["monitor_sink"] = final_mon
                release_target = release_target_var.get().strip()
                if mapping_type == "Command" and release_target:
                    new_map["release_target"] = release_target
                custom_label = label_var.get().strip()
                if mapping_type in ("Sink", "Source", "MonitorSource", "MonitorVolume", "Command") and custom_label:
                    new_map["label"] = custom_label
                sel_blink = blink_var.get()
                if mapping_type in ("VirtualSink", "MonitorVolume") and sel_blink != "Keine":
                    new_map["blink_led"] = int(sel_blink.split("ID ")[1].replace(")", ""))
                self.config["mappings"][mid_str] = new_map

            win.destroy()
            self.setup_ui()

        ttk.Button(win, text="Übernehmen", command=save).pack(pady=20)

    def start_learn_mode(self) -> None:
        subprocess.run(["systemctl", "--user", "stop", SERVICE_NAME], check=False)
        threading.Thread(target=self.midi_listener, daemon=True).start()
        messagebox.showinfo("Anlern-Modus", "Bewege einen Regler oder drücke eine Taste am Gerät.")

    def midi_listener(self) -> None:
        try:
            port = next(n for n in mido.get_input_names() if "nanoKONTROL2" in n)
            with mido.open_input(port) as inport:
                for msg in inport:
                    if msg.type == "control_change":
                        self.root.after(0, lambda ctrl=msg.control: self.edit_mapping(ctrl))
                        break
        except Exception as err:
            self.root.after(0, lambda e=err: messagebox.showerror("Fehler", f"MIDI Fehler: {e}"))


if __name__ == "__main__":
    tk_root = tk.Tk()
    MidiConfigApp(tk_root)
    tk_root.mainloop()
