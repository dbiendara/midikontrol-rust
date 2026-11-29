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
DEFAULT_APPS = ("spotify", "firefox", "vivaldi", "mpv", "discord")
MAPPING_TYPES = ("App", "MuteApp", "Sink", "Source", "MuteSink", "MuteSource", "Media", "None")
MEDIA_TARGETS = ("play", "stop", "prev", "next", "defaultsink")

COLORS = {
    "unassigned": ("#424242", "white"),
    "mapping": ("#2e7d32", "white"),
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
        self.root.title("nanoKONTROL2 Visual Configurator")
        self.root.geometry("1300x750")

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
            self.config.setdefault("mappings", {})
        except (OSError, json.JSONDecodeError):
            self.config = {"enable_blinking": True, "static_leds": [], "mappings": {}}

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
                json.dump(self.config, f, indent=2)
                f.write("\n")
            subprocess.run(["systemctl", "--user", "restart", SERVICE_NAME], check=False)
            messagebox.showinfo("Erfolg", "Konfiguration gespeichert und Dienst neu gestartet.")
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

        legend = ttk.Frame(top)
        legend.pack(side="left", padx=20)
        legend_items = [
            ("Mapping", *COLORS["mapping"]),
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

        ttk.Button(top, text="Speichern & Dienst START", command=self.save_and_restart).pack(side="right")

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
            self.create_ctrl(col, 16 + i, "Knob")
            self.create_ctrl(col, i, "Fader")
            self.create_ctrl(col, 32 + i, "S")
            self.create_ctrl(col, 48 + i, "M")
            self.create_ctrl(col, 64 + i, "R")

    def create_ctrl(self, parent: tk.Widget, midi_id: int, label: str, **pack_opts) -> None:
        mid_str = str(midi_id)
        has_map = mid_str in self.config["mappings"]
        is_stat = midi_id in self.config["static_leds"]
        is_blink_target = any(m.get("blink_led") == midi_id for m in self.config["mappings"].values())

        if has_map and is_stat:
            color, fg_color = COLORS["both"]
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

        display_text = f"{label}\n{midi_id}" + ("\n[B]" if is_blink_target else "")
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

    def edit_mapping(self, midi_id: int) -> None:
        mid_str = str(midi_id)
        current = self.config["mappings"].get(mid_str, {"type": "None", "target": ""})

        win = tk.Toplevel(self.root)
        win.title(f"Konfig ID {midi_id}")
        win.geometry("500x650")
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

        ttk.Label(win, text="Ziel (Target):").pack()
        container = ttk.Frame(win)
        container.pack(fill="both", expand=True, padx=40, pady=5)
        target_var = tk.StringVar(value=current["target"])
        target_cb = ttk.Combobox(container, textvariable=target_var)

        list_frame = ttk.Frame(container)
        scroll = ttk.Scrollbar(list_frame, orient="vertical")
        app_listbox = tk.Listbox(list_frame, selectmode="multiple", yscrollcommand=scroll.set, height=8)
        scroll.config(command=app_listbox.yview)

        ttk.Label(win, text="Blink-LED (optional, nur für App):").pack(pady=(10, 0))
        blink_opts = ["Keine"] + [f"{name} (ID {led_id})" for led_id, name in LED_NAMES.items() if led_id != midi_id]
        blink_var = tk.StringVar()
        curr_blink = current.get("blink_led")
        blink_var.set(f"{LED_NAMES[curr_blink]} (ID {curr_blink})" if curr_blink in LED_NAMES else "Keine")
        blink_cb = ttk.Combobox(win, textvariable=blink_var, values=blink_opts, state="readonly")
        blink_cb.pack(pady=5)

        def update_ui_elements(_event=None) -> None:
            mapping_type = type_var.get()
            target_cb.pack_forget()
            list_frame.pack_forget()

            blink_cb.config(state="readonly" if mapping_type == "App" else "disabled")

            if mapping_type in ("App", "MuteApp"):
                list_frame.pack(fill="both", expand=True)
                app_listbox.pack(side="left", fill="both", expand=True)
                scroll.pack(side="right", fill="y")
                app_listbox.delete(0, tk.END)

                current_targets = [t.strip() for t in current["target"].split("|") if t.strip()]
                all_apps = sorted(set(self.running_apps).union(current_targets))
                for idx, app in enumerate(all_apps):
                    app_listbox.insert(tk.END, app)
                    if app in current_targets:
                        app_listbox.select_set(idx)
            else:
                target_cb.pack(fill="x")
                if mapping_type in ("Sink", "MuteSink"):
                    target_cb["values"] = self.system_sinks
                elif mapping_type in ("Source", "MuteSource"):
                    target_cb["values"] = self.system_sources
                elif mapping_type == "Media":
                    target_cb["values"] = MEDIA_TARGETS
                else:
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
                if mapping_type in ("App", "MuteApp"):
                    final_target = "|".join(app_listbox.get(i) for i in app_listbox.curselection())
                else:
                    final_target = target_var.get()

                new_map: dict = {"type": mapping_type, "target": final_target}
                sel_blink = blink_var.get()
                if mapping_type == "App" and sel_blink != "Keine":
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
