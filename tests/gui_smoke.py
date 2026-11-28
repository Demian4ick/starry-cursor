#!/usr/bin/env python3
"""Actual GTK/Wayland UI smoke test, editing only a temporary configuration."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import cairo

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "gui"))
from starry_settings import Gdk, GLib, Gtk, SettingsApplication
from backend import palette


def descendants(widget):
    yield widget
    child = widget.get_first_child()
    while child:
        yield from descendants(child)
        child = child.get_next_sibling()


def main():
    errors = []
    checks = []
    binary = ROOT / "target/release/starry-cursor"
    with tempfile.TemporaryDirectory(prefix="starry-gui-smoke-", dir="/tmp/opencode") as tmp:
        os.environ["XDG_CONFIG_HOME"] = tmp
        app = SettingsApplication(binary, "io.github.starrycursor.TestSettings")
        phase = 0
        saved_before_reset = None

        def step():
            nonlocal phase, saved_before_reset
            try:
                window = app.window
                if window is None or window.current is None or window.saving or window.pending:
                    return GLib.SOURCE_CONTINUE
                current = window.current
                if phase == 0:
                    assert current["preset"] == "osu-classic"
                    # Simulate a full global user theme at USER priority.
                    hostile = Gtk.CssProvider()
                    hostile.load_from_data(b".starry-window button { background: #999999; color: #111111; } .starry-window button label, .starry-window checkbutton label { color: #111111; }")
                    Gtk.StyleContext.add_provider_for_display(Gdk.Display.get_default(), hostile, Gtk.STYLE_PROVIDER_PRIORITY_USER)
                    window.test_theme = hostile
                    effect_label = next(w for w in descendants(window.effect_buttons["star-trail"]) if isinstance(w, Gtk.Label))
                    color = effect_label.get_color()
                    assert color.green > 0.95 and color.red > 0.95 and color.blue > 0.95, color.to_string()
                    checks.append("high-contrast styling survives global GTK theme")
                    window.preset_buttons["dreamy"].emit("clicked")
                    phase = 1
                elif phase == 1:
                    assert current["preset"] == "dreamy"
                    assert current["gravity"] == 34.0
                    checks.append("preset selection")
                    window.scales["particle_size"].set_value(12.5)
                    phase = 2
                elif phase == 2:
                    assert current["preset"] == "custom"
                    assert current["particle_size"] == 12.5 and current["gravity"] == 34.0
                    checks.append("slider + custom preserves preset style")
                    window.effect_buttons["comet-trail"].set_active(True)
                    window.effect_buttons["falling-stars"].set_active(False)
                    phase = 3
                elif phase == 3:
                    assert "comet-trail" in current["effects"] and "falling-stars" not in current["effects"]
                    checks.append("effect switches")
                    window.add_color(None)
                    entry = next(w for w in descendants(window) if w.get_name() == "color-3")
                    entry.set_text("#BAD")
                    assert entry.has_css_class("error")
                    assert window.pending["colors"][-1] == "#FF8EDB"
                    checks.append("invalid HEX rejected")
                    entry.set_text("#123ABC")
                    phase = 4
                elif phase == 4:
                    assert "#123ABC" in palette(current)
                    checks.append("palette add + hex edit")
                    picker = next(w for w in descendants(window) if isinstance(w, Gtk.ColorDialogButton))
                    color = Gdk.RGBA()
                    color.parse("#FF7799")
                    picker.set_rgba(color)
                    window.master.set_active(False)
                    phase = 5
                elif phase == 5:
                    assert not current["enabled"]
                    assert palette(current)[0] == "#FF7799"
                    checks.append("color picker callback")
                    checks.append("master switch")
                    data = window.backend.update(window.snapshot_data["revision"], {"fps_limit": 45})
                    assert data["resolved"]["fps_limit"] == 45
                    phase = 6
                elif phase == 6:
                    if window.scales["fps_limit"].get_value() != 45:
                        return GLib.SOURCE_CONTINUE
                    checks.append("external config file monitor")
                    assert window.compositor_styled, "Own window opacity/rounding properties not applied"
                    checks.append("opaque square Hyprland window")
                    artifacts = ROOT / "build/test-artifacts"
                    artifacts.mkdir(parents=True, exist_ok=True)
                    clients = json.loads(subprocess.check_output(["hyprctl", "-j", "clients"]))
                    client = next(c for c in clients if c.get("class") == "io.github.starrycursor.TestSettings")
                    x, y = client["at"]
                    width, height = client["size"]
                    active = json.loads(subprocess.check_output(["hyprctl", "-j", "activewindow"]))
                    if active.get("address") == client["address"]:
                        screenshot = artifacts / "settings.png"
                        subprocess.run(["grim", "-g", f"{x},{y} {width}x{height}", str(screenshot)], check=True)
                        surface = cairo.ImageSurface.create_from_png(str(screenshot))
                        pixels = surface.get_data()
                        stride = surface.get_stride()
                        samples = [bytes(pixels[py * stride + px * 4:py * stride + px * 4 + 3])
                                   for py in range(10, surface.get_height() - 10, 17)
                                   for px in range(10, surface.get_width() - 10, 17)]
                        black_fraction = sum(pixel == b"\0\0\0" for pixel in samples) / len(samples)
                        assert black_fraction > 0.3, f"Window background is not deep black: {black_fraction:.1%}"
                        checks.append("real screenshot contains opaque #000000 background")
                    else:
                        print("Screenshot skipped: input focus moved away from the private test window")
                    saved_before_reset = Path(window.snapshot_data["path"]).read_bytes()
                    window.confirm_reset(None)
                    phase = 7
                elif phase == 7:
                    dialogs = [w for w in Gtk.Window.get_toplevels() if w.get_transient_for() == window]
                    if not dialogs:
                        return GLib.SOURCE_CONTINUE
                    reset = next(w for w in descendants(dialogs[0]) if isinstance(w, Gtk.Button) and (w.get_label() or "").replace("_", "") == "Сбросить")
                    reset.emit("clicked")
                    checks.append("reset confirmation dialog")
                    phase = 8
                elif phase == 8:
                    if current["preset"] != "osu-classic":
                        return GLib.SOURCE_CONTINUE
                    assert current["preset"] == "osu-classic" and current["enabled"]
                    backups = list(Path(window.snapshot_data["path"]).parent.glob("config.toml.backup-*"))
                    assert len(backups) == 1 and backups[0].read_bytes() == saved_before_reset
                    checks.append("reset + exact backup")
                    window.scales["gravity"].set_value(205)
                    window.close()
                    phase = 9
                    return GLib.SOURCE_REMOVE
            except Exception as error:
                errors.append(f"phase {phase}: {type(error).__name__}: {error}")
                if app.window:
                    app.window.finish_close()
                app.quit()
                return GLib.SOURCE_REMOVE
            return GLib.SOURCE_CONTINUE

        def timeout():
            errors.append(f"GUI test timeout at phase {phase}")
            if app.window:
                app.window.finish_close()
            app.quit()
            return GLib.SOURCE_REMOVE

        GLib.timeout_add(100, step)
        watchdog = GLib.timeout_add_seconds(20, timeout)
        app.run([sys.argv[0]])
        GLib.source_remove(watchdog)
        if not errors:
            final = json.loads(subprocess.check_output([binary, "config-json"]))
            assert final["resolved"]["gravity"] == 205
            checks.append("save pending changes before close")
        assert not errors, errors
        print(json.dumps({"result": "passed", "checks": checks}, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
