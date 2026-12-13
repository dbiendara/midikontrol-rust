"""Comprehensive unit tests for `midikontrol_gui` and symlinked `config_gui.py`."""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

from midikontrol_gui.audio_discovery import (
    discover_system_audio,
    parse_client_apps,
    parse_short_device_names,
)
from midikontrol_gui.config_store import (
    apply_mapping_update,
    build_mapping_entry,
    build_virtual_sink_entry,
    control_button_spec,
    default_config,
    delete_virtual_sink,
    ensure_service_running,
    format_blink_option,
    get_config_path,
    hardware_sink_label,
    hardware_sinks,
    infer_monitor_source_target,
    load_config,
    monitor_sink_candidates,
    normalize_config,
    parse_blink_option,
    parse_int_field,
    save_config,
    slugify_sink_name,
    upsert_virtual_sink,
    validate_virtual_sink,
    virtual_sink_label,
    virtual_sink_names,
)
from midikontrol_gui.constants import (
    COLORS,
    DEFAULT_APPS,
    DEFAULT_MONITOR_LABEL,
    LED_NAMES,
    NO_BLINK_OPTION,
    SLIDER_PRESETS,
)
from midikontrol_gui.midi_learn import (
    MidiLearnError,
    find_nanokontrol_port,
    listen_for_control_change,
)

REPO_ROOT = Path(__file__).resolve().parent.parent


class AudioDiscoveryTests(unittest.TestCase):
    def test_parse_short_device_names(self) -> None:
        raw = (
            "45\talsa_output.pci-0000_0d_00.4.analog-stereo\tPipeWire\ts32le 2ch 48000Hz\tRUNNING\n"
            "46\tmk_musik\tPipeWire\tfloat32le 2ch 48000Hz\tIDLE\n"
            "\n"
            "malformed_without_tabs\n"
            "47\t   \tPipeWire\n"
        )
        self.assertEqual(
            parse_short_device_names(raw),
            ["alsa_output.pci-0000_0d_00.4.analog-stereo", "mk_musik"],
        )

    def test_parse_client_apps_merges_defaults_and_sorts(self) -> None:
        clients = """
        Client #12
            Driver: PipeWire
            Properties:
                application.name = "VLC media player"
                application.process.binary = "vlc"
        Client #13
            Properties:
                application.name = "spotify"
                application.name = "  "
        Client #14
            Properties:
                application.name = "Audacity"
        """
        apps = parse_client_apps(clients)
        self.assertIn("VLC media player", apps)
        self.assertIn("Audacity", apps)
        for default_app in DEFAULT_APPS:
            self.assertIn(default_app, apps)
        self.assertEqual(apps, sorted(set(apps)))

    def test_discover_system_audio_success(self) -> None:
        responses = {
            ("list", "sinks", "short"): "1\tsink_a\tPipeWire\n2\tsink_b\tPipeWire\n",
            ("list", "sources", "short"): "10\tsrc_mic\tPipeWire\n",
            ("list", "clients"): 'application.name = "zoom"\n',
        }
        snap = discover_system_audio(runner=lambda *args: responses[args])
        self.assertEqual(snap.system_sinks, ["sink_a", "sink_b"])
        self.assertEqual(snap.system_sources, ["src_mic"])
        self.assertIn("zoom", snap.running_apps)

    def test_discover_system_audio_fallback_on_error(self) -> None:
        def failing_runner(*_args: str) -> str:
            raise FileNotFoundError("pactl not found")

        snap = discover_system_audio(runner=failing_runner)
        self.assertEqual(snap.system_sinks, [])
        self.assertEqual(snap.system_sources, [])
        self.assertEqual(snap.running_apps, list(DEFAULT_APPS))


class ConfigStoreLoadSaveTests(unittest.TestCase):
    def test_get_config_path_uses_xdg_or_home(self) -> None:
        self.assertEqual(
            get_config_path({"XDG_CONFIG_HOME": "/custom/cfg"}),
            Path("/custom/cfg/midicontrol/config.json"),
        )
        self.assertEqual(
            get_config_path({}),
            Path.home() / ".config" / "midicontrol" / "config.json",
        )

    def test_load_missing_and_invalid_json_returns_defaults(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            missing = Path(tmp) / "missing.json"
            self.assertEqual(load_config(missing), default_config())

            broken = Path(tmp) / "broken.json"
            broken.write_text("{not valid json", encoding="utf-8")
            self.assertEqual(load_config(broken), default_config())

            non_dict = Path(tmp) / "list.json"
            non_dict.write_text("[1, 2, 3]", encoding="utf-8")
            self.assertEqual(load_config(non_dict), default_config())

    def test_normalize_preserves_extra_fields_and_fixes_bad_types(self) -> None:
        raw = {
            "enable_blinking": False,
            "static_leds": "invalid",
            "custom_setting": 42,
        }
        cfg = normalize_config(raw)
        self.assertFalse(cfg["enable_blinking"])
        self.assertEqual(cfg["static_leds"], [])
        self.assertEqual(cfg["virtual_sinks"], [])
        self.assertEqual(cfg["mappings"], {})
        self.assertEqual(cfg["custom_setting"], 42)

    def test_save_and_load_round_trip_with_unicode(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            cfg_path = Path(tmp) / "nested" / "config.json"
            original = {
                "enable_blinking": True,
                "static_leds": [32, 41],
                "virtual_sinks": [
                    {"name": "mk_musik", "label": "Musik & Hörbücher", "outputs": [], "apps": ["spotify"]}
                ],
                "mappings": {
                    "0": {"type": "VirtualSink", "target": "mk_musik", "blink_led": 32},
                },
            }
            save_config(cfg_path, original)
            raw_text = cfg_path.read_text(encoding="utf-8")
            self.assertTrue(raw_text.endswith("\n"))
            self.assertIn("Hörbücher", raw_text)
            self.assertEqual(load_config(cfg_path), original)

    def test_repo_sample_config_loads_cleanly(self) -> None:
        cfg = load_config(REPO_ROOT / "config.json")
        self.assertTrue(cfg["enable_blinking"])
        self.assertIn("mk_musik", virtual_sink_names(cfg))
        self.assertEqual(virtual_sink_label(cfg, "mk_musik"), "Musik")

    def test_ensure_service_running(self) -> None:
        active_proc = mock.Mock(returncode=0)
        with mock.patch("midikontrol_gui.config_store.subprocess.run", return_value=active_proc) as run_mock:
            self.assertTrue(ensure_service_running("midicontrol.service"))
            run_mock.assert_called_once_with(
                ["systemctl", "--user", "is-active", "--quiet", "midicontrol.service"],
                check=False,
            )

        inactive_proc = mock.Mock(returncode=3)
        start_proc = mock.Mock(returncode=0)
        with mock.patch(
            "midikontrol_gui.config_store.subprocess.run",
            side_effect=[inactive_proc, start_proc],
        ) as run_mock:
            self.assertFalse(ensure_service_running("midicontrol.service"))
            self.assertEqual(run_mock.call_count, 2)
            self.assertEqual(
                run_mock.call_args_list[1].args[0],
                ["systemctl", "--user", "start", "midicontrol.service"],
            )


class VirtualSinkTests(unittest.TestCase):
    def test_slugify_sink_name(self) -> None:
        self.assertEqual(slugify_sink_name("Musik"), "mk_musik")
        self.assertEqual(slugify_sink_name("  Game & Voice! 2 "), "mk_game_voice_2")
        self.assertEqual(slugify_sink_name("   !!!  "), "mk_kanal")

    def test_validate_virtual_sink(self) -> None:
        cfg = {
            "virtual_sinks": [
                {"name": "mk_musik", "label": "Musik"},
                {"name": "mk_games", "label": "Games"},
            ]
        }
        self.assertIsNotNone(validate_virtual_sink(cfg, "", "mk_test"))
        self.assertIsNotNone(validate_virtual_sink(cfg, "Test", "   "))
        self.assertIsNotNone(validate_virtual_sink(cfg, "Dupe", "mk_musik"))
        self.assertIsNotNone(validate_virtual_sink(cfg, "Dupe", "mk_musik", edit_idx=1))
        # Editing index 0 with its own existing name is allowed
        self.assertIsNone(validate_virtual_sink(cfg, "Musik Neu", "mk_musik", edit_idx=0))
        self.assertIsNone(validate_virtual_sink(cfg, "Browser", "mk_browser"))

    def test_build_virtual_sink_entry(self) -> None:
        stereo = build_virtual_sink_entry(
            label=" Browser ",
            name=" mk_browser ",
            channels="stereo",
            routing_mode="dynamic",
            selected_outputs=["hw_1"],
            selected_apps=["firefox"],
            extra_apps_csv="vivaldi, firefox,  , chromium",
        )
        self.assertEqual(
            stereo,
            {
                "name": "mk_browser",
                "label": "Browser",
                "outputs": [],
                "apps": ["firefox", "vivaldi", "chromium"],
            },
        )
        self.assertNotIn("channels", stereo)

        surround = build_virtual_sink_entry(
            label="Kino",
            name="mk_kino",
            channels="5.1",
            routing_mode="fixed",
            selected_outputs=["hw_51", "hw_dac"],
            selected_apps=[],
            extra_apps_csv="",
        )
        self.assertEqual(surround["channels"], "5.1")
        self.assertEqual(surround["outputs"], ["hw_51", "hw_dac"])

    def test_upsert_rename_and_delete_cascade_mappings(self) -> None:
        cfg = default_config()
        upsert_virtual_sink(
            cfg,
            {"name": "mk_musik", "label": "Musik", "outputs": [], "apps": ["spotify"]},
        )
        cfg["mappings"] = {
            "0": {"type": "VirtualSink", "target": "mk_musik"},
            "48": {"type": "MuteVirtualSink", "target": "mk_musik"},
            "16": {"type": "Sink", "target": "mk_musik"},  # unrelated type must remain intact
        }

        # Rename mk_musik -> mk_audio
        upsert_virtual_sink(
            cfg,
            {"name": "mk_audio", "label": "Audio", "outputs": [], "apps": ["spotify"]},
            edit_idx=0,
        )
        self.assertEqual(cfg["mappings"]["0"]["target"], "mk_audio")
        self.assertEqual(cfg["mappings"]["48"]["target"], "mk_audio")
        self.assertEqual(cfg["mappings"]["16"]["target"], "mk_musik")

        # Delete removes virtual sink and orphaned virtual mappings only
        removed = delete_virtual_sink(cfg, 0)
        self.assertEqual(removed["name"], "mk_audio")
        self.assertEqual(cfg["virtual_sinks"], [])
        self.assertNotIn("0", cfg["mappings"])
        self.assertNotIn("48", cfg["mappings"])
        self.assertIn("16", cfg["mappings"])


class MappingNormalizationTests(unittest.TestCase):
    def test_blink_option_formatting_and_parsing(self) -> None:
        self.assertEqual(format_blink_option(None), NO_BLINK_OPTION)
        self.assertEqual(format_blink_option(999), NO_BLINK_OPTION)
        self.assertIsNone(parse_blink_option(NO_BLINK_OPTION))
        self.assertIsNone(parse_blink_option("invalid"))

        for led_id, name in LED_NAMES.items():
            formatted = format_blink_option(led_id)
            self.assertEqual(formatted, f"{name} (ID {led_id})")
            self.assertEqual(parse_blink_option(formatted), led_id)

    def test_parse_int_field(self) -> None:
        self.assertEqual(parse_int_field(" 42 ", 0), 42)
        self.assertEqual(parse_int_field("-5", 80, minimum=0), 0)
        self.assertEqual(parse_int_field("abc", 80, minimum=0), 80)

    def test_build_mapping_none_returns_none(self) -> None:
        self.assertIsNone(build_mapping_entry(mapping_type="None", raw_target="ignored"))

    def test_build_mapping_slider_command_and_presets(self) -> None:
        entry = build_mapping_entry(
            mapping_type="SliderCommand",
            raw_target="/bin/tool {value}",
            label="Opacity",
            slider_min="bad",
            slider_max="200",
            slider_debounce="-10",
            slider_unit=" % ",
            release_target="should_be_ignored",
            blink_selection="Ch 1 - Solo (ID 32)",
        )
        self.assertEqual(
            entry,
            {
                "type": "SliderCommand",
                "target": "/bin/tool {value}",
                "label": "Opacity",
                "min": 0,
                "max": 200,
                "debounce_ms": 0,
                "unit": "%",
            },
        )

        # Every KDE preset must normalize identically to its preset definition
        for _preset_name, preset in SLIDER_PRESETS:
            built = build_mapping_entry(
                mapping_type="SliderCommand",
                raw_target=preset["target"],
                label=preset["label"],
                slider_min=str(preset["min"]),
                slider_max=str(preset["max"]),
                slider_debounce=str(preset["debounce_ms"]),
                slider_unit=preset["unit"],
            )
            assert built is not None
            self.assertEqual(built["type"], "SliderCommand")
            self.assertEqual(built["target"], preset["target"])
            self.assertEqual(built["min"], preset["min"])
            self.assertEqual(built["max"], preset["max"])
            self.assertEqual(built["debounce_ms"], preset["debounce_ms"])
            self.assertEqual(built["label"], preset["label"])
            if preset["unit"]:
                self.assertEqual(built["unit"], preset["unit"])
            else:
                self.assertNotIn("unit", built)

    def test_build_mapping_command_ptt_and_monitor_source(self) -> None:
        ptt = build_mapping_entry(
            mapping_type="Command",
            raw_target="echo down",
            release_target="echo up",
            label="Talk",
        )
        self.assertEqual(
            ptt,
            {
                "type": "Command",
                "target": "echo down",
                "release_target": "echo up",
                "label": "Talk",
            },
        )

        mon_default = build_mapping_entry(
            mapping_type="MonitorSource",
            raw_target="easyeffects_source",
            raw_monitor_sink=DEFAULT_MONITOR_LABEL,
            monitor_display_to_name={DEFAULT_MONITOR_LABEL: ""},
        )
        self.assertEqual(mon_default, {"type": "MonitorSource", "target": "easyeffects_source"})

        mon_specific = build_mapping_entry(
            mapping_type="MonitorSource",
            raw_target="easyeffects_source",
            raw_monitor_sink="Headphones (alsa_usb)",
            monitor_display_to_name={"Headphones (alsa_usb)": "alsa_usb"},
            label="Mic Mon",
        )
        self.assertEqual(
            mon_specific,
            {
                "type": "MonitorSource",
                "target": "easyeffects_source",
                "monitor_sink": "alsa_usb",
                "label": "Mic Mon",
            },
        )

    def test_build_mapping_virtual_sink_display_resolution_and_blink(self) -> None:
        entry = build_mapping_entry(
            mapping_type="VirtualSink",
            raw_target="Musik (mk_musik)",
            virtual_display_to_name={"Musik (mk_musik)": "mk_musik"},
            blink_selection="Ch 7 - Solo (ID 38)",
        )
        self.assertEqual(
            entry,
            {"type": "VirtualSink", "target": "mk_musik", "blink_led": 38},
        )

    def test_apply_mapping_update_and_infer_monitor_source(self) -> None:
        cfg = default_config()
        apply_mapping_update(
            cfg,
            0,
            is_static=True,
            mapping={"type": "Source", "target": "easyeffects_source"},
        )
        self.assertEqual(cfg["static_leds"], [0])
        self.assertEqual(infer_monitor_source_target(cfg, 64), "easyeffects_source")
        self.assertIsNone(infer_monitor_source_target(cfg, 65))
        self.assertIsNone(infer_monitor_source_target(cfg, 48))

        apply_mapping_update(cfg, 0, is_static=False, mapping=None)
        self.assertEqual(cfg["static_leds"], [])
        self.assertNotIn("0", cfg["mappings"])

    def test_hardware_sinks_labels_and_monitor_candidates(self) -> None:
        cfg = {
            "virtual_sinks": [{"name": "mk_musik", "label": "Musik"}],
            "mappings": {
                "16": {"type": "Sink", "target": "hw_dac", "label": "Kopfhörer"},
                "17": {"type": "Sink", "target": "hw_offline", "label": "HDMI"},
            },
        }
        sys_sinks = ["hw_dac", "mk_musik", "mk_monitor", "hw_speakers"]
        self.assertEqual(hardware_sinks(cfg, sys_sinks), ["hw_dac", "hw_speakers"])
        self.assertEqual(hardware_sink_label(cfg, "hw_dac"), "Kopfhörer")
        self.assertEqual(hardware_sink_label(cfg, "hw_speakers"), "hw_speakers")
        self.assertEqual(
            monitor_sink_candidates(cfg, sys_sinks, "hw_custom"),
            ["hw_dac", "hw_speakers", "hw_offline", "hw_custom"],
        )

    def test_control_button_spec_colors_and_subtitles(self) -> None:
        cfg = {
            "static_leds": [32, 41],
            "virtual_sinks": [{"name": "mk_musik", "label": "Musik"}],
            "mappings": {
                "0": {"type": "VirtualSink", "target": "mk_musik", "blink_led": 33},
                "1": {"type": "MonitorVolume", "target": "mk_monitor"},
                "16": {"type": "Sink", "target": "hw_dac", "label": "Headset"},
                "41": {"type": "Media", "target": "play"},
                "49": {"type": "MonitorSource", "target": "mic", "monitor_sink": "hw_dac"},
                "50": {"type": "MonitorSource", "target": "mic"},
                "60": {"type": "Command", "target": "down", "release_target": "up"},
            },
        }
        # Unassigned
        spec_unassigned = control_button_spec(cfg, 71, "R")
        self.assertEqual((spec_unassigned.bg, spec_unassigned.fg), COLORS["unassigned"])
        self.assertIsNone(spec_unassigned.highlight_color)

        # VirtualSink
        spec_vs = control_button_spec(cfg, 0, "Fader")
        self.assertEqual((spec_vs.bg, spec_vs.fg), COLORS["virtual"])
        self.assertIn("Musik", spec_vs.display_text)

        # Blink-only target (unassigned LED 33)
        spec_blink = control_button_spec(cfg, 33, "S")
        self.assertEqual((spec_blink.bg, spec_blink.fg), COLORS["blink"])
        self.assertIsNone(spec_blink.highlight_color)
        self.assertIn("[B]", spec_blink.display_text)

        # Blink target that is ALSO static (LED 32) -> keeps static color + blink highlight border
        cfg["mappings"]["2"] = {"type": "VirtualSink", "target": "mk_musik", "blink_led": 32}
        spec_static_blink = control_button_spec(cfg, 32, "S")
        self.assertEqual((spec_static_blink.bg, spec_static_blink.fg), COLORS["static"])
        self.assertEqual(spec_static_blink.highlight_color, COLORS["blink"][0])
        self.assertIn("[B]", spec_static_blink.display_text)

        # Static + mapped (Play 41)
        spec_both = control_button_spec(cfg, 41, "Play")
        self.assertEqual((spec_both.bg, spec_both.fg), COLORS["both"])
        self.assertIn("play", spec_both.display_text)

        # MonitorSource with named hardware sink & STD fallback
        self.assertIn("Mon:Headset", control_button_spec(cfg, 49, "M").display_text)
        self.assertIn("Mon:STD", control_button_spec(cfg, 50, "M").display_text)

        # MonitorVolume default subtitle & Command PTT subtitle
        self.assertIn("Monitor", control_button_spec(cfg, 1, "Fader").display_text)
        self.assertIn("[PTT]", control_button_spec(cfg, 60, "Set").display_text)


class MidiLearnTests(unittest.TestCase):
    def test_find_nanokontrol_port(self) -> None:
        ports = ["Midi Through:0", "nanoKONTROL2:nanoKONTROL2 MIDI 1 20:0"]
        self.assertEqual(find_nanokontrol_port(ports), ports[1])
        with self.assertRaises(MidiLearnError):
            find_nanokontrol_port(["Midi Through:0"])

    def test_listen_for_control_change_success_and_error(self) -> None:
        received: list[int] = []
        errors: list[str] = []

        class FakeInput:
            def __enter__(self) -> list[types.SimpleNamespace]:
                return [
                    types.SimpleNamespace(type="note_on", note=60),
                    types.SimpleNamespace(type="control_change", control=17),
                    types.SimpleNamespace(type="control_change", control=18),
                ]

            def __exit__(self, *_args: object) -> None:
                return None

        fake_mido = types.SimpleNamespace(
            get_input_names=lambda: ["nanoKONTROL2 MIDI 1"],
            open_input=lambda _port: FakeInput(),
        )
        with mock.patch.dict(sys.modules, {"mido": fake_mido}):
            listen_for_control_change(received.append, errors.append)
        self.assertEqual(received, [17])
        self.assertEqual(errors, [])

        empty_mido = types.SimpleNamespace(get_input_names=lambda: [])
        with mock.patch.dict(sys.modules, {"mido": empty_mido}):
            listen_for_control_change(received.append, errors.append)
        self.assertEqual(len(errors), 1)
        self.assertIn("nanoKONTROL2", errors[0])


class SymlinkEntrypointTests(unittest.TestCase):
    def test_symlink_invocation_resolves_local_package(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            symlink_path = Path(tmp) / "config_gui.py"
            os.symlink(REPO_ROOT / "config_gui.py", symlink_path)

            probe = (
                "import importlib.util, sys\n"
                f"spec = importlib.util.spec_from_file_location('symlinked_gui', {str(symlink_path)!r})\n"
                "mod = importlib.util.module_from_spec(spec)\n"
                "spec.loader.exec_module(mod)\n"
                "assert hasattr(mod, 'MidiConfigApp')\n"
                "assert hasattr(mod, 'main')\n"
                "assert mod.slugify_sink_name('Musik') == 'mk_musik'\n"
                f"assert str(mod.ensure_package_path({str(symlink_path)!r})) == {str(REPO_ROOT)!r}\n"
                "print('SYMLINK_OK')\n"
            )
            env = dict(os.environ)
            env.pop("PYTHONPATH", None)
            proc = subprocess.run(
                [sys.executable, "-I", "-c", probe],
                cwd=tmp,
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=f"stderr={proc.stderr}\nstdout={proc.stdout}")
            self.assertIn("SYMLINK_OK", proc.stdout)

    def test_symlink_run_as_main_resolves_package(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            symlink_path = Path(tmp) / "config_gui.py"
            os.symlink(REPO_ROOT / "config_gui.py", symlink_path)

            probe = (
                "import runpy, sys\n"
                "from unittest import mock\n"
                "with mock.patch('tkinter.Tk', side_effect=SystemExit(0)):\n"
                "    try:\n"
                f"        runpy.run_path({str(symlink_path)!r}, run_name='__main__')\n"
                "    except SystemExit as exc:\n"
                "        assert exc.code == 0\n"
                f"assert {str(REPO_ROOT)!r} in sys.path\n"
                "print('SYMLINK_MAIN_OK')\n"
            )
            env = dict(os.environ)
            env.pop("PYTHONPATH", None)
            proc = subprocess.run(
                [sys.executable, "-I", "-c", probe],
                cwd=tmp,
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=f"stderr={proc.stderr}\nstdout={proc.stdout}")
            self.assertIn("SYMLINK_MAIN_OK", proc.stdout)


if __name__ == "__main__":
    unittest.main()
