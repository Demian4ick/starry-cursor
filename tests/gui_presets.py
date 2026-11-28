#!/usr/bin/env python3
"""Real GTK saved-preset flows. Run in a private nested compositor only."""
import copy
import json
import os
from pathlib import Path
import sys
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "gui"))
from starry_settings import GLib, Gtk, SettingsApplication


def descendants(widget):
    yield widget
    child = widget.get_first_child()
    while child:
        yield from descendants(child)
        child = child.get_next_sibling()


def main():
    runtime = Path(os.environ["XDG_RUNTIME_DIR"]).resolve()
    if runtime.parent != Path("/tmp/opencode"):
        raise RuntimeError("GUI preset test requires an isolated /tmp/opencode compositor")
    monitors = json.loads(subprocess.check_output(["hyprctl", "-j", "monitors"], text=True))
    if len(monitors) != 1 or monitors[0].get("hardwareDetails", {}).get("backend") != "wayland":
        raise RuntimeError("GUI preset test refuses a physical output")
    errors, checks = [], []
    binary = ROOT / "target/release/starry-cursor"
    with tempfile.TemporaryDirectory(prefix="starry-presets-", dir="/tmp/opencode") as tmp:
        os.environ["XDG_CONFIG_HOME"] = tmp
        app = SettingsApplication(binary, "io.github.starrycursor.TestPresets")
        if app.backend.status() is not None:
            raise RuntimeError("An engine is already running in this private session")
        app.backend.snapshot()
        app.backend.command("start")
        phase = 0
        expected = None

        def name_dialog(window, name):
            dialog = next(w for w in Gtk.Window.get_toplevels() if isinstance(w, Gtk.Dialog) and w.get_transient_for() == window)
            entry = next(w for w in descendants(dialog) if w.get_name() == "user-preset-name")
            entry.set_text(name)
            dialog.response(Gtk.ResponseType.ACCEPT)

        def confirm_button(window, text):
            dialogs = [w for w in Gtk.Window.get_toplevels() if w.get_transient_for() == window]
            for dialog in dialogs:
                for widget in descendants(dialog):
                    if isinstance(widget, Gtk.Button) and (widget.get_label() or "").replace("_", "") == text:
                        widget.emit("clicked")
                        return True
            return False

        def step():
            nonlocal phase, expected
            try:
                w = app.window
                if w is None or w.current is None or w.saving or w.pending:
                    return GLib.SOURCE_CONTINUE
                current = w.current
                library = w.snapshot_data["file"].get("saved_presets", {})
                if phase == 0:
                    assert not w.saved_preset_buttons
                    assert not w.delete_preset_button.get_sensitive()
                    w.scales["particle_size"].set_value(13.5)
                    w.save_preset_button.emit("clicked")
                    name_dialog(w, "Мой №1")
                    phase = 1
                elif phase == 1:
                    assert current["preset"] == "user:Мой №1"
                    assert library["Мой №1"]["particle_size"] == 13.5
                    assert w.saved_preset_buttons["user:Мой №1"].has_css_class("selected")
                    status = w.backend.status()
                    assert status["bridge"] and status["preset"] == "user:Мой №1"
                    assert status["particle_size"] == 13.5
                    checks.append("save dialog includes pending slider changes atomically")
                    checks.append("running engine and real bridge hot-reload named preset")
                    w.preset_buttons["dreamy"].emit("clicked")
                    phase = 2
                elif phase == 2:
                    assert current["preset"] == "dreamy"
                    w.save_preset_button.emit("clicked")
                    name_dialog(w, "Второй")
                    phase = 3
                elif phase == 3:
                    assert len(library) == 2
                    w.saved_preset_buttons["user:Мой №1"].emit("clicked")
                    phase = 4
                elif phase == 4:
                    assert current["particle_size"] == 13.5 and current["preset"] == "user:Мой №1"
                    checks.append("multiple independent styles and selection")
                    w.scales["particle_size"].set_value(17)
                    phase = 5
                elif phase == 5:
                    assert current["preset"] == "custom" and current["particle_size"] == 17
                    assert library["Мой №1"]["particle_size"] == 13.5
                    checks.append("editing leaves saved original unchanged")
                    w.save_preset_button.emit("clicked")
                    name_dialog(w, "Мой №1")
                    phase = 6
                elif phase == 6:
                    if not confirm_button(w, "Отмена"):
                        return GLib.SOURCE_CONTINUE
                    assert library["Мой №1"]["particle_size"] == 13.5
                    checks.append("overwrite cancellation")
                    w.save_preset_button.emit("clicked")
                    name_dialog(w, "Мой №1")
                    phase = 7
                elif phase == 7:
                    if not confirm_button(w, "Перезаписать"):
                        return GLib.SOURCE_CONTINUE
                    phase = 8
                elif phase == 8:
                    assert current["preset"] == "user:Мой №1" and library["Мой №1"]["particle_size"] == 17
                    checks.append("explicit overwrite confirmation")
                    w.rename_preset_button.emit("clicked")
                    name_dialog(w, "Ночь ★")
                    phase = 9
                elif phase == 9:
                    assert current["preset"] == "user:Ночь ★"
                    assert "Мой №1" not in library and "Ночь ★" in library
                    checks.append("rename active preset persists selection")
                    many = copy.deepcopy(library)
                    for i in range(40):
                        many[f"Стиль {i}"] = copy.deepcopy(library["Ночь ★"])
                    w.backend.update(w.snapshot_data["revision"], {"saved_presets": many})
                    phase = 10
                elif phase == 10:
                    if len(w.saved_preset_buttons) != 42:
                        return GLib.SOURCE_CONTINUE
                    clients = json.loads(subprocess.check_output(["hyprctl", "-j", "clients"], text=True))
                    client = next(c for c in clients if c.get("pid") == os.getpid() and c.get("class") == "io.github.starrycursor.TestPresets")
                    active = json.loads(subprocess.check_output(["hyprctl", "-j", "activewindow"], text=True))
                    if active.get("address") == client["address"]:
                        artifacts = ROOT / "build/test-artifacts"
                        artifacts.mkdir(parents=True, exist_ok=True)
                        x, y = client["at"]
                        width, height = client["size"]
                        subprocess.run(["grim", "-g", f"{x},{y} {width}x{height}", str(artifacts / "settings-presets.png")], check=True)
                    w.preset_search.set_text("СТИЛЬ 17")
                    w.filter_saved_presets()
                    assert sum(b.get_visible() for b in w.saved_preset_buttons.values()) == 1
                    assert w.saved_preset_buttons["user:Стиль 17"].get_visible()
                    checks.append("large library file monitoring and case-insensitive search")
                    expected = current["particle_size"]
                    w.delete_preset_button.emit("clicked")
                    phase = 11
                elif phase == 11:
                    if not confirm_button(w, "Удалить"):
                        return GLib.SOURCE_CONTINUE
                    phase = 12
                elif phase == 12:
                    assert current["preset"] == "custom" and current["particle_size"] == expected
                    assert "Ночь ★" not in library and len(library) == 41
                    status = w.backend.status()
                    assert status["preset"] == "custom" and status["particle_size"] == expected
                    checks.append("delete confirmation preserves appearance in Custom")
                    w.reset_settings()
                    phase = 13
                elif phase == 13:
                    assert current["preset"] == "osu-classic" and len(library) == 41
                    checks.append("settings reset preserves saved presets")
                    w.close()
                    phase = 14
                    return GLib.SOURCE_REMOVE
            except Exception as error:
                errors.append(f"phase {phase}: {type(error).__name__}: {error}")
                if app.window:
                    app.window.finish_close()
                app.quit()
                return GLib.SOURCE_REMOVE
            return GLib.SOURCE_CONTINUE

        def timeout():
            errors.append(f"GUI preset test timeout at phase {phase}")
            if app.window:
                app.window.finish_close()
            app.quit()
            return GLib.SOURCE_REMOVE

        GLib.timeout_add(100, step)
        watchdog = GLib.timeout_add_seconds(30, timeout)
        try:
            app.run([sys.argv[0]])
        finally:
            app.backend.command("stop")
        GLib.source_remove(watchdog)
        assert not errors, errors
        final = app.backend.snapshot()
        assert len(final["file"]["saved_presets"]) == 41
        checks.append("library survives application close and independent config read")
        print(json.dumps({"result": "passed", "checks": checks}, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
