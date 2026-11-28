"""Headless tests of the settings adapter; no GTK or running daemon required."""
import copy
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "gui"))
from backend import STYLE_KEYS, custom_changes, palette, preset_changes, window_style_script


class SettingsModelTests(unittest.TestCase):
    def setUp(self):
        self.resolved = {
            "preset": "dreamy", "enabled": True, "effects": ["falling-stars"],
            "particle_count": 48.0, "particle_size": 8.0, "lifetime": 1.5,
            "gravity": 34.0, "glow_intensity": 1.1, "trail_length": 0.28,
            "colors": [[1.0, 0.0, 1.0], [0.0, 1.0, 1.0]],
            "rotation_speed": 0.65, "mouse_speed_influence": 0.7,
            "max_particles": 900, "fps_limit": 60,
        }

    def test_palette_roundtrip(self):
        self.assertEqual(palette(self.resolved), ["#FF00FF", "#00FFFF"])
        self.assertEqual(palette({"colors": ["#123456"]}), ["#123456"])

    def test_custom_materializes_style(self):
        before = copy.deepcopy(self.resolved)
        change = custom_changes(self.resolved, {"particle_size": 12.0})
        self.assertEqual(change["preset"], "custom")
        self.assertEqual(change["particle_size"], 12.0)
        self.assertEqual(change["gravity"], 34.0)
        self.assertEqual(change["effects"], ["falling-stars"])
        self.assertEqual(self.resolved, before)
        self.assertNotIn("enabled", change)

    def test_performance_and_enable_do_not_change_preset(self):
        for changes in [{"enabled": False}, {"fps_limit": 30}, {"max_particles": 100}]:
            self.assertEqual(custom_changes(self.resolved, changes), changes)

    def test_preset_clears_only_style_overrides(self):
        changes = preset_changes(self.resolved, "minimal")
        self.assertEqual(changes["preset"], "minimal")
        self.assertTrue(all(changes[key] is None for key in STYLE_KEYS))
        self.assertNotIn("enabled", changes)
        self.assertNotIn("fps_limit", changes)

    def test_custom_preserves_current_appearance(self):
        changes = preset_changes(self.resolved, "custom")
        self.assertEqual(changes["gravity"], 34.0)
        self.assertEqual(changes["colors"], ["#FF00FF", "#00FFFF"])

    def test_custom_edits_are_incremental(self):
        self.resolved["preset"] = "custom"
        self.assertEqual(custom_changes(self.resolved, {"glow_intensity": 2.0}), {"glow_intensity": 2.0})

    def test_saved_preset_selection_restores_performance_too(self):
        changes = preset_changes(self.resolved, "user:Мой стиль")
        self.assertEqual(changes["preset"], "user:Мой стиль")
        self.assertIsNone(changes["max_particles"])
        self.assertIsNone(changes["fps_limit"])
        self.assertNotIn("enabled", changes)

    def test_saved_preset_edits_become_custom_without_changing_original(self):
        self.resolved["preset"] = "user:Мой стиль"
        self.resolved["max_particles"] = 160
        for key, value in [("particle_size", 12), ("fps_limit", 30)]:
            changes = custom_changes(self.resolved, {key: value})
            self.assertEqual(changes["preset"], "custom")
            self.assertEqual(changes["max_particles"], 160)
            self.assertEqual(changes["gravity"], 34)
            self.assertNotIn("saved_presets", changes)
        self.assertEqual(custom_changes(self.resolved, {"enabled": False}), {"enabled": False})

    def test_custom_keeps_minimal_particle_cap(self):
        self.resolved["preset"] = "minimal"
        self.resolved["max_particles"] = 160
        self.assertEqual(custom_changes(self.resolved, {"lifetime": 2})["max_particles"], 160)
        self.assertEqual(preset_changes(self.resolved, "custom")["max_particles"], 160)

    def test_window_style_only_targets_own_settings(self):
        clients = [
            {"pid": 999, "class": "io.github.starrycursor.Settings", "title": "Starry Cursor — Настройки", "address": "0xAAAA"},
            {"pid": 100, "class": "browser", "title": "Starry Cursor — Настройки", "address": "0xBBBB"},
            {"pid": 100, "class": "io.github.starrycursor.Settings", "title": "Other dialog", "address": "0xCCCC"},
        ]
        self.assertIsNone(window_style_script(clients, 100, "io.github.starrycursor.Settings"))
        clients.append({"pid": 100, "class": "io.github.starrycursor.Settings", "title": "Starry Cursor — Настройки", "address": "0x1234"})
        script = window_style_script(clients, 100, "io.github.starrycursor.Settings")
        self.assertIn('prop="opacity_override",value="1"', script)
        self.assertIn('prop="rounding",value="0"', script)
        self.assertNotIn("AAAA", script)
        self.assertNotIn("BBBB", script)
        self.assertNotIn("CCCC", script)

    def test_window_style_rejects_invalid_addresses(self):
        clients = [{"pid": 100, "class": "test", "title": "Starry Cursor — Настройки", "address": '0x1";bad()'}]
        with self.assertRaises(RuntimeError):
            window_style_script(clients, 100, "test")


if __name__ == "__main__":
    unittest.main()
