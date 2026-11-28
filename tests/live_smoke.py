#!/usr/bin/env python3
"""Opt-in integration test. Creates a private GTK4 window and moves the real cursor.
Requires python-gobject, gtk4, grim, and cargo build --example pointer_driver.
Never clicks user windows intentionally; checks focus before each driver run.
"""
import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def probe():
    import gi
    gi.require_version("Gtk", "4.0")
    from gi.repository import Gtk, GLib, GLibUnix
    app = Gtk.Application(application_id="org.starry.Probe")
    counts = {"presses": 0, "motion": 0, "keys": 0}

    def activate(application):
        window = Gtk.ApplicationWindow(application=application, title="Starry Cursor — input probe")
        window.set_default_size(640, 440)
        area = Gtk.DrawingArea()
        area.set_focusable(True)

        def draw(_area, ctx, width, height):
            ctx.set_source_rgb(0.035, 0.055, 0.085)
            ctx.paint()
            ctx.set_source_rgb(0.28, 0.42, 0.48)
            ctx.select_font_face("sans-serif")
            ctx.set_font_size(18)
            ctx.move_to(24, 36)
            ctx.show_text("Starry Cursor · real Wayland input probe")
            ctx.set_font_size(14)
            ctx.move_to(24, height - 24)
            ctx.show_text(f"clicks: {counts['presses']}   motion: {counts['motion']}   keys: {counts['keys']}")

        def increment(key):
            counts[key] += 1
            area.queue_draw()

        area.set_draw_func(draw)
        click = Gtk.GestureClick()
        click.connect("pressed", lambda *_: increment("presses"))
        area.add_controller(click)
        motion = Gtk.EventControllerMotion()
        motion.connect("motion", lambda *_: increment("motion"))
        area.add_controller(motion)
        keyboard = Gtk.EventControllerKey()
        keyboard.connect("key-pressed", lambda *_: increment("keys") or False)
        area.add_controller(keyboard)
        window.set_child(area)
        window.present()
        area.grab_focus()

    app.connect("activate", activate)
    GLibUnix.signal_add(GLib.PRIORITY_DEFAULT, signal.SIGTERM, lambda: app.quit() or False)
    app.run([sys.argv[0]])
    print(json.dumps(counts), flush=True)


def smoke():
    binary = ROOT / "target/release/starry-cursor"
    driver = ROOT / "target/debug/examples/pointer_driver"
    artifacts = ROOT / "build/test-artifacts"
    artifacts.mkdir(parents=True, exist_ok=True)
    if subprocess.run([binary, "status"], capture_output=True).returncode == 0:
        raise SystemExit("Stop existing Starry Cursor first; test will not replace a running instance.")
    with tempfile.TemporaryDirectory(prefix="starry-test-", dir="/tmp/opencode") as config_home:
        env = dict(os.environ, XDG_CONFIG_HOME=config_home)
        subprocess.run([binary, "start"], env=env, check=True)
        child = None
        try:
            child = subprocess.Popen([sys.executable, __file__, "--probe"], stdout=subprocess.PIPE, text=True)
            for _ in range(50):
                clients = json.loads(subprocess.check_output(["hyprctl", "-j", "clients"]))
                windows = [c for c in clients if c.get("class") == "org.starry.Probe"]
                if windows:
                    break
                time.sleep(0.1)
            assert windows, "GTK input probe did not appear"
            window = windows[0]
            address = window["address"]
            time.sleep(0.5)  # Let the compositor finish opening the probe.
            focus = f'hl.dsp.focus({{window="address:{address}"}})'
            subprocess.run(["hyprctl", "dispatch", focus], check=True, capture_output=True)
            reports = []
            for preset in ["osu-classic", "dreamy", "cyber-neon", "minimal", "custom"]:
                subprocess.run([binary, "preset", preset], check=True, env=env)
                subprocess.run(["hyprctl", "dispatch", focus], check=True, capture_output=True)
                current = json.loads(subprocess.check_output(["hyprctl", "-j", "activewindow"]))
                assert current.get("address") == address, "Focus changed: refusing live clicks"
                x, y = current["at"]
                w, h = current["size"]
                assert w > 400 and h > 300, "Probe too small for safe cursor trajectory"
                task = subprocess.Popen([driver, str(x + w // 2), str(y + h // 2), "2", "--click"])
                time.sleep(0.8)
                subprocess.run(["grim", "-g", f"{x},{y} {w}x{h}", str(artifacts / f"{preset}.png")], check=True)
                task.wait(timeout=10)
                assert task.returncode == 0
                status = json.loads(subprocess.check_output([binary, "status"], env=env))
                assert status["bridge"] and status["motion_events"] > 0 and status["click_events"] > 0
                assert status["peak_particles"] <= status["max_particles"]
                reports.append(status)
            # Isolate Click Burst to capture its short-lived expanding ring.
            test_config = Path(config_home) / "starry-cursor/config.toml"
            test_config.write_text('preset="custom"\neffects=["click-burst"]\n')
            time.sleep(0.1)
            subprocess.run(["hyprctl", "dispatch", focus], check=True, capture_output=True)
            task = subprocess.Popen([driver, str(x + w // 2), str(y + h // 2), "1", "--click"])
            time.sleep(0.44)
            subprocess.run(["grim", "-g", f"{x},{y} {w}x{h}", str(artifacts / "click-burst.png")], check=True)
            task.wait(timeout=10)
            assert task.returncode == 0
            subprocess.run(["hyprctl", "dispatch", 'hl.dsp.send_shortcut({mods="",key="A",window="class:^(org.starry.Probe)$"})'], capture_output=True, check=True)
            time.sleep(0.2)
            subprocess.run([binary, "toggle"], check=True, env=env)
            status = json.loads(subprocess.check_output([binary, "status"], env=env))
            assert not status["enabled"] and status["particles"] == 0
            subprocess.run([binary, "toggle"], check=True, env=env)
            time.sleep(7)
            settled = json.loads(subprocess.check_output([binary, "status"], env=env))
            assert settled["particles"] == 0
            time.sleep(0.5)
            idle = json.loads(subprocess.check_output([binary, "status"], env=env))
            # Status itself may cause one final clear, but should not animate continuously.
            assert idle["frames"] - settled["frames"] <= 1
            child.terminate()
            stdout, _ = child.communicate(timeout=5)
            counts = json.loads(stdout.strip().splitlines()[-1])
            assert counts["presses"] >= 15 and counts["motion"] > 50 and counts["keys"] >= 1, counts
            report = {"presets": reports, "idle": idle, "input_probe": counts}
            (artifacts / "report.json").write_text(json.dumps(report, indent=2) + "\n")
            print(json.dumps(report, indent=2))
        finally:
            if child and child.poll() is None:
                child.terminate()
                child.wait(timeout=5)
            subprocess.run([binary, "stop"], env=env, check=False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--probe", action="store_true")
    parser.add_argument("--live-input", action="store_true", help="Explicitly allow real pointer movement in private test window")
    args = parser.parse_args()
    if args.probe:
        probe()
    elif args.live_input:
        smoke()
    else:
        parser.error("Requires --live-input; this test moves the real system cursor")
