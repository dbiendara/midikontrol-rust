"""Tkinter dialog windows for virtual sinks and MIDI control mappings."""

from __future__ import annotations

import tkinter as tk
from collections.abc import Callable, Sequence
from tkinter import messagebox, ttk
from typing import Any

from .config_store import (
    ConfigDict,
    apply_mapping_update,
    build_mapping_entry,
    build_virtual_sink_entry,
    delete_virtual_sink,
    format_blink_option,
    hardware_sink_label,
    infer_monitor_source_target,
    monitor_sink_candidates,
    slugify_sink_name,
    upsert_virtual_sink,
    validate_virtual_sink,
)
from .constants import (
    BLINK_CAPABLE_TYPES,
    DEFAULT_MONITOR_LABEL,
    LABEL_CAPABLE_TYPES,
    LED_NAMES,
    MAPPING_TYPES,
    MEDIA_TARGETS,
    MONITOR_SINK_NAME,
    NO_BLINK_OPTION,
    SLIDER_PRESETS,
    VIRTUAL_MAPPING_TYPES,
    SliderPreset,
)


def _create_scrollable_listbox(
    parent: tk.Misc,
    *,
    height: int,
    items: Sequence[str],
    selected_items: set[str],
    expand: bool = False,
    padx: int = 24,
    pady: tuple[int, int] = (4, 8),
) -> tk.Listbox:
    """Create a multi-select Listbox paired with a vertical scrollbar."""
    frame = ttk.Frame(parent)
    fill = "both" if expand else "x"
    frame.pack(fill=fill, expand=expand, padx=padx, pady=pady)

    listbox = tk.Listbox(frame, selectmode="multiple", height=height, exportselection=False)
    scrollbar = ttk.Scrollbar(frame, orient="vertical", command=listbox.yview)
    listbox.config(yscrollcommand=scrollbar.set)
    listbox.pack(side="left", fill=fill, expand=True)
    scrollbar.pack(side="right", fill="y")

    for idx, item in enumerate(items):
        listbox.insert(tk.END, item)
        if item in selected_items:
            listbox.select_set(idx)

    return listbox


def _create_labeled_entry(
    parent: tk.Misc,
    label_text: str,
    initial_value: str,
    *,
    width: int,
    entry_padx: tuple[int, int] = (4, 10),
) -> tuple[tk.StringVar, ttk.Entry]:
    """Pack a horizontal label + entry pair inside a row frame."""
    ttk.Label(parent, text=label_text).pack(side="left")
    var = tk.StringVar(value=initial_value)
    entry = ttk.Entry(parent, textvariable=var, width=width)
    entry.pack(side="left", padx=entry_padx)
    return var, entry


def open_virtual_sinks_manager(
    root: tk.Tk,
    config: ConfigDict,
    hardware_sinks_fn: Callable[[], list[str]],
    running_apps: Sequence[str],
    on_changed: Callable[[], None],
) -> tk.Toplevel:
    """Open the Voicemeeter-style virtual sinks management dialog."""
    win = tk.Toplevel(root)
    win.title("Virtuelle Sinks verwalten")
    win.geometry("680x440")
    win.transient(root)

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

    columns: tuple[tuple[str, str, int], ...] = (
        ("label", "Anzeigename", 110),
        ("name", "Sink-ID", 110),
        ("channels", "Kanäle", 70),
        ("routing", "Ausgang (Routing)", 180),
        ("apps", "Auto-Routing Apps", 180),
    )
    tree = ttk.Treeview(win, columns=[c[0] for c in columns], show="headings", height=11)
    for col_id, heading, width in columns:
        tree.heading(col_id, text=heading)
        tree.column(col_id, width=width)
    tree.pack(fill="both", expand=True, padx=12, pady=5)

    def populate() -> None:
        tree.delete(*tree.get_children())
        for idx, vs in enumerate(config.get("virtual_sinks", [])):
            outputs = vs.get("outputs") or []
            channels = "5.1" if vs.get("channels") == "5.1" else "Stereo"
            routing = (
                "Dynamisch (Standard-Ausgang)"
                if not outputs
                else f"Fest ({len(outputs)}): {', '.join(outputs)}"
            )
            apps = ", ".join(vs.get("apps") or []) or "Manuell (KDE/pavucontrol)"
            tree.insert(
                "",
                tk.END,
                iid=str(idx),
                values=(vs.get("label", ""), vs.get("name", ""), channels, routing, apps),
            )

    def selected_index() -> int | None:
        sel = tree.selection()
        return int(sel[0]) if sel else None

    def add_sink() -> None:
        open_virtual_sink_editor(
            win,
            config,
            hardware_sinks_fn,
            running_apps,
            edit_idx=None,
            on_done=populate,
            on_changed=on_changed,
        )

    def edit_sink() -> None:
        idx = selected_index()
        if idx is None:
            messagebox.showwarning(
                "Hinweis", "Bitte zuerst einen virtuellen Sink auswählen.", parent=win
            )
            return
        open_virtual_sink_editor(
            win,
            config,
            hardware_sinks_fn,
            running_apps,
            edit_idx=idx,
            on_done=populate,
            on_changed=on_changed,
        )

    def remove_sink() -> None:
        idx = selected_index()
        if idx is None:
            return
        vs = config["virtual_sinks"][idx]
        if not messagebox.askyesno(
            "Löschen",
            f"Virtuellen Sink '{vs.get('label')}' ({vs.get('name')}) wirklich löschen?",
            parent=win,
        ):
            return
        delete_virtual_sink(config, idx)
        populate()
        on_changed()

    btn_row = ttk.Frame(win, padding=10)
    btn_row.pack(fill="x")
    ttk.Button(btn_row, text="+ Neuer Virtueller Sink", command=add_sink).pack(side="left")
    ttk.Button(btn_row, text="Bearbeiten", command=edit_sink).pack(side="left", padx=8)
    ttk.Button(btn_row, text="Löschen", command=remove_sink).pack(side="left")
    ttk.Button(btn_row, text="Schließen", command=win.destroy).pack(side="right")

    tree.bind("<Double-1>", lambda _event: edit_sink())
    populate()
    return win


def open_virtual_sink_editor(
    parent: tk.Toplevel,
    config: ConfigDict,
    hardware_sinks_fn: Callable[[], list[str]],
    running_apps: Sequence[str],
    *,
    edit_idx: int | None,
    on_done: Callable[[], None],
    on_changed: Callable[[], None],
) -> tk.Toplevel:
    """Open the create/edit dialog for a single virtual sink."""
    existing = config["virtual_sinks"][edit_idx] if edit_idx is not None else None

    dlg = tk.Toplevel(parent)
    dlg.title("Virtueller Sink bearbeiten" if existing else "Neuer Virtueller Sink")
    dlg.geometry("520x680")
    dlg.transient(parent)

    ttk.Label(dlg, text="Anzeigename (z.B. Musik, Browser, Games, Voice):").pack(
        anchor="w", padx=16, pady=(12, 2)
    )
    label_var = tk.StringVar(value=existing.get("label", "") if existing else "")
    ttk.Entry(dlg, textvariable=label_var).pack(fill="x", padx=16)

    ttk.Label(dlg, text="Interner PipeWire-Name (z.B. mk_musik):").pack(
        anchor="w", padx=16, pady=(10, 2)
    )
    name_var = tk.StringVar(value=existing.get("name", "") if existing else "")
    ttk.Entry(dlg, textvariable=name_var).pack(fill="x", padx=16)

    auto_slug = existing is None

    def on_label_change(*_args: Any) -> None:
        if auto_slug:
            name_var.set(slugify_sink_name(label_var.get()))

    label_var.trace_add("write", on_label_change)

    ch_frame = ttk.Frame(dlg)
    ch_frame.pack(fill="x", padx=16, pady=(10, 0))
    ttk.Label(ch_frame, text="Kanal-Layout:", font=("Arial", 9, "bold")).pack(
        side="left", padx=(0, 12)
    )
    channels_var = tk.StringVar(value=existing.get("channels", "stereo") if existing else "stereo")
    ttk.Radiobutton(ch_frame, text="Stereo (2.0)", variable=channels_var, value="stereo").pack(
        side="left", padx=4
    )
    ttk.Radiobutton(
        ch_frame, text="5.1 Surround (6-Kanal)", variable=channels_var, value="5.1"
    ).pack(side="left", padx=8)

    ttk.Separator(dlg, orient="horizontal").pack(fill="x", padx=16, pady=12)
    ttk.Label(dlg, text="Audio-Routing (Ziel-Ausgang):", font=("Arial", 9, "bold")).pack(
        anchor="w", padx=16
    )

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

    all_hw = sorted(set(hardware_sinks_fn()).union(existing_outputs))
    hw_list = _create_scrollable_listbox(
        dlg,
        height=4,
        items=all_hw,
        selected_items=set(existing_outputs),
        expand=False,
        pady=(4, 8),
    )

    def update_hw_state(*_args: Any) -> None:
        hw_list.config(state="normal" if routing_mode.get() == "fixed" else "disabled")

    routing_mode.trace_add("write", update_hw_state)
    update_hw_state()

    ttk.Separator(dlg, orient="horizontal").pack(fill="x", padx=16, pady=10)
    ttk.Label(
        dlg,
        text="Optionales Auto-Routing für Anwendungen (leer lassen = rein manuell):",
        font=("Arial", 9, "bold"),
    ).pack(anchor="w", padx=16)

    existing_apps = list(existing.get("apps", [])) if existing else []
    all_apps = sorted(set(running_apps).union(existing_apps))
    app_list = _create_scrollable_listbox(
        dlg,
        height=6,
        items=all_apps,
        selected_items=set(existing_apps),
        expand=True,
        pady=(4, 6),
    )

    ttk.Label(dlg, text="Weitere App-Namen (kommagetrennt, optional):").pack(anchor="w", padx=24)
    extra_apps_var = tk.StringVar()
    ttk.Entry(dlg, textvariable=extra_apps_var).pack(fill="x", padx=24, pady=(2, 10))

    def save_vs() -> None:
        error = validate_virtual_sink(config, label_var.get(), name_var.get(), edit_idx=edit_idx)
        if error is not None:
            messagebox.showerror("Fehler", error, parent=dlg)
            return

        selected_outputs = [str(hw_list.get(i)) for i in hw_list.curselection()]
        selected_apps = [str(app_list.get(i)) for i in app_list.curselection()]
        entry = build_virtual_sink_entry(
            label=label_var.get(),
            name=name_var.get(),
            channels=channels_var.get(),
            routing_mode=routing_mode.get(),
            selected_outputs=selected_outputs,
            selected_apps=selected_apps,
            extra_apps_csv=extra_apps_var.get(),
        )
        upsert_virtual_sink(config, entry, edit_idx=edit_idx)
        dlg.destroy()
        on_done()
        on_changed()

    ttk.Button(dlg, text="Speichern", command=save_vs).pack(pady=(4, 14))
    return dlg


def open_mapping_editor(
    root: tk.Tk,
    config: ConfigDict,
    system_sinks: Sequence[str],
    hardware_sinks_fn: Callable[[], list[str]],
    system_sources: Sequence[str],
    midi_id: int,
    on_changed: Callable[[], None],
) -> tk.Toplevel:
    """Open the MIDI control mapping configuration dialog for `midi_id`."""
    raw_current = config.get("mappings", {}).get(str(midi_id))
    current: dict[str, Any] = (
        raw_current if isinstance(raw_current, dict) else {"type": "None", "target": ""}
    )

    win = tk.Toplevel(root)
    win.title(f"Konfig ID {midi_id}")
    win.geometry("540x790")
    win.transient(root)

    ttk.Label(
        win,
        text=f"ID {midi_id} ({LED_NAMES.get(midi_id, 'Control')})",
        font=("Arial", 10, "bold"),
    ).pack(pady=10)

    static_var = tk.BooleanVar(value=midi_id in config.get("static_leds", []))
    ttk.Checkbutton(win, text="Statisch leuchten (Dauerlicht)", variable=static_var).pack(pady=5)
    ttk.Separator(win, orient="horizontal").pack(fill="x", padx=20, pady=10)

    ttk.Label(win, text="Funktion (Typ):").pack()
    type_var = tk.StringVar(value=str(current.get("type", "None")))
    type_cb = ttk.Combobox(win, textvariable=type_var, values=MAPPING_TYPES, state="readonly")
    type_cb.pack(pady=5)

    ttk.Label(win, text="Ziel (Target):").pack(pady=(8, 2))
    target_var = tk.StringVar(value=str(current.get("target", "")))
    target_cb = ttk.Combobox(win, textvariable=target_var, width=48)
    target_cb.pack(padx=30, pady=5)

    ttk.Label(win, text="Monitor-Ausgabegerät (nur für MonitorSource):").pack(pady=(8, 2))
    monitor_sink_var = tk.StringVar(value=str(current.get("monitor_sink", "")))
    monitor_sink_cb = ttk.Combobox(win, textvariable=monitor_sink_var, width=48)
    monitor_sink_cb.pack(padx=30, pady=4)

    ttk.Label(
        win, text="Release-Befehl beim Loslassen (optional, Push-to-Talk für Command):"
    ).pack(pady=(8, 2))
    release_target_var = tk.StringVar(value=str(current.get("release_target", "")))
    release_target_entry = ttk.Entry(win, textvariable=release_target_var, width=48)
    release_target_entry.pack(padx=30, pady=4)

    ttk.Label(
        win,
        text="Anzeigename im OSD (optional, für Sink / Source / MonitorSource / Command / SliderCommand):",
    ).pack(pady=(10, 2))
    label_var = tk.StringVar(value=str(current.get("label", "")))
    label_entry = ttk.Entry(win, textvariable=label_var, width=40)
    label_entry.pack(padx=30, pady=4)

    # SliderCommand-Parameter + 1-Klick-Presets
    slider_frame = ttk.LabelFrame(
        win, text="SliderCommand (Wert {value} im Ziel-Befehl)", padding=8
    )
    slider_frame.pack(fill="x", padx=26, pady=(8, 4))

    row_vals = ttk.Frame(slider_frame)
    row_vals.pack(fill="x", pady=2)
    slider_min_var, slider_min_entry = _create_labeled_entry(
        row_vals, "Min:", str(current.get("min", 0)), width=6
    )
    slider_max_var, slider_max_entry = _create_labeled_entry(
        row_vals, "Max:", str(current.get("max", 100)), width=6
    )
    slider_debounce_var, slider_debounce_entry = _create_labeled_entry(
        row_vals, "Debounce (ms):", str(current.get("debounce_ms", 80)), width=6
    )
    slider_unit_var, slider_unit_entry = _create_labeled_entry(
        row_vals, "Einheit:", str(current.get("unit", "")), width=5, entry_padx=(4, 0)
    )
    slider_entries = (
        slider_min_entry,
        slider_max_entry,
        slider_debounce_entry,
        slider_unit_entry,
    )

    row_presets = ttk.Frame(slider_frame)
    row_presets.pack(fill="x", pady=(6, 0))
    ttk.Label(row_presets, text="Presets:").pack(side="left", padx=(0, 6))

    ttk.Label(win, text="Blink-LED (optional, für VirtualSink / MonitorVolume):").pack(
        pady=(12, 0)
    )
    blink_opts = [NO_BLINK_OPTION] + [
        f"{name} (ID {led_id})" for led_id, name in LED_NAMES.items() if led_id != midi_id
    ]
    blink_var = tk.StringVar(value=format_blink_option(current.get("blink_led")))
    blink_cb = ttk.Combobox(
        win, textvariable=blink_var, values=blink_opts, state="readonly", width=32
    )
    blink_cb.pack(pady=5)

    virtual_display_to_name: dict[str, str] = {}
    monitor_display_to_name: dict[str, str] = {}

    def update_ui_elements(_event: Any = None) -> None:
        mapping_type = type_var.get()
        blink_cb.config(state="readonly" if mapping_type in BLINK_CAPABLE_TYPES else "disabled")
        label_entry.config(state="normal" if mapping_type in LABEL_CAPABLE_TYPES else "disabled")
        release_target_entry.config(state="normal" if mapping_type == "Command" else "disabled")
        slider_state = "normal" if mapping_type == "SliderCommand" else "disabled"
        for entry in slider_entries:
            entry.config(state=slider_state)

        virtual_display_to_name.clear()
        monitor_display_to_name.clear()

        if mapping_type == "MonitorSource":
            curr_mon = str(current.get("monitor_sink", "")).strip()
            all_sinks = monitor_sink_candidates(config, system_sinks, curr_mon)
            mon_opts = [DEFAULT_MONITOR_LABEL]
            monitor_display_to_name[DEFAULT_MONITOR_LABEL] = ""
            selected_mon = DEFAULT_MONITOR_LABEL
            for sink in all_sinks:
                lbl = hardware_sink_label(config, sink)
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

        if mapping_type in VIRTUAL_MAPPING_TYPES:
            opts: list[str] = []
            current_target = str(current.get("target", ""))
            selected_display = current_target
            for vs in config.get("virtual_sinks", []):
                if not isinstance(vs, dict) or not vs.get("name"):
                    continue
                vs_name = str(vs["name"])
                disp = f"{vs.get('label', vs_name)} ({vs_name})"
                virtual_display_to_name[disp] = vs_name
                opts.append(disp)
                if vs_name == current_target:
                    selected_display = disp
            target_cb["values"] = opts
            target_cb.config(state="readonly" if opts else "normal")
            if selected_display in virtual_display_to_name:
                target_var.set(selected_display)
        elif mapping_type in ("Sink", "MuteSink"):
            target_cb.config(state="normal")
            target_cb["values"] = hardware_sinks_fn()
        elif mapping_type in ("Source", "MuteSource", "MonitorSource"):
            target_cb.config(state="normal")
            target_cb["values"] = list(system_sources)
            if mapping_type == "MonitorSource" and not target_var.get().strip():
                inferred = infer_monitor_source_target(config, midi_id)
                if inferred:
                    target_var.set(inferred)
        elif mapping_type == "MonitorVolume":
            target_cb.config(state="readonly")
            target_cb["values"] = (MONITOR_SINK_NAME,)
            target_var.set(MONITOR_SINK_NAME)
            if not label_var.get().strip():
                label_var.set("Monitor")
        elif mapping_type == "Media":
            target_cb.config(state="readonly")
            target_cb["values"] = MEDIA_TARGETS
        elif mapping_type in ("Command", "SliderCommand"):
            target_cb.config(state="normal")
            target_cb["values"] = ()
        else:
            target_cb.config(state="disabled")
            target_cb["values"] = []

    def apply_slider_preset(preset: SliderPreset) -> None:
        type_var.set("SliderCommand")
        target_var.set(preset["target"])
        slider_min_var.set(str(preset["min"]))
        slider_max_var.set(str(preset["max"]))
        slider_debounce_var.set(str(preset["debounce_ms"]))
        label_var.set(preset["label"])
        slider_unit_var.set(preset["unit"])
        update_ui_elements()

    for preset_name, preset_cfg in SLIDER_PRESETS:
        ttk.Button(
            row_presets,
            text=preset_name,
            command=lambda cfg=preset_cfg: apply_slider_preset(cfg),
        ).pack(side="left", padx=3)

    type_cb.bind("<<ComboboxSelected>>", update_ui_elements)
    update_ui_elements()

    def save() -> None:
        mapping = build_mapping_entry(
            mapping_type=type_var.get(),
            raw_target=target_var.get(),
            virtual_display_to_name=virtual_display_to_name,
            raw_monitor_sink=monitor_sink_var.get(),
            monitor_display_to_name=monitor_display_to_name,
            release_target=release_target_var.get(),
            label=label_var.get(),
            slider_min=slider_min_var.get(),
            slider_max=slider_max_var.get(),
            slider_debounce=slider_debounce_var.get(),
            slider_unit=slider_unit_var.get(),
            blink_selection=blink_var.get(),
        )
        apply_mapping_update(config, midi_id, is_static=static_var.get(), mapping=mapping)
        win.destroy()
        on_changed()

    ttk.Button(win, text="Übernehmen", command=save).pack(pady=20)
    return win
