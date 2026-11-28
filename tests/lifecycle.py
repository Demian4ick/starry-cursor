#!/usr/bin/env python3
"""Live Wayland lifecycle/config test, without loading a plugin or moving input."""
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "target/release/starry-cursor"


def main():
    if subprocess.run([BIN, "status"], capture_output=True).returncode == 0:
        raise SystemExit("Stop existing Starry Cursor first.")
    with tempfile.TemporaryDirectory(prefix="starry-lifecycle-", dir="/tmp/opencode") as tmp:
        env = dict(os.environ, XDG_CONFIG_HOME=tmp)

        def run(*args, check=True):
            return subprocess.run([BIN, *args], env=env, capture_output=True, text=True, check=check)

        def status():
            return json.loads(run("status").stdout)

        def until(predicate):
            for _ in range(40):
                data = status()
                if predicate(data):
                    return data
                time.sleep(0.05)
            raise AssertionError(data)

        run("start", "--no-plugin")
        try:
            first = status()
            pid = first["pid"]
            assert status()["pid"] == json.loads(run("start", "--no-plugin").stdout.split("Уже запущено: ")[1])["pid"]
            assert run("daemon", "--no-plugin", check=False).returncode != 0
            config = Path(tmp) / "starry-cursor/config.toml"
            config.write_text('preset="dreamy"\nparticle_count=34.0\nparticle_size=11.0\nlifetime=1.2\ngravity=200.0\nfps_limit=30\n')
            changed = until(lambda s: s["preset"] == "dreamy" and s["gravity"] == 200.0)
            assert changed["fps_limit"] == 30 and changed["particle_size"] == 11.0
            config.write_text("lifetime = nan\n")
            assert run("check-config", check=False).returncode != 0
            assert run("reload", check=False).returncode != 0
            assert status()["preset"] == "dreamy"
            # Atomic editor saves must also reload.
            replacement = config.with_suffix(".new")
            replacement.write_text('preset="minimal"\nmax_particles=80\n')
            replacement.replace(config)
            until(lambda s: s["preset"] == "minimal" and s["max_particles"] == 80)
            run("toggle")
            assert not status()["enabled"] and "enabled = false" in config.read_text()
            run("toggle")
            run("preset", "cyber-neon")
            assert "cyber-neon" in config.read_text()
            time.sleep(0.3)
            before = Path(f"/proc/{pid}/stat").read_text().split(") ", 1)[1].split()
            frames = status()["frames"]
            time.sleep(1)
            after = Path(f"/proc/{pid}/stat").read_text().split(") ", 1)[1].split()
            cpu_ticks = int(after[11]) + int(after[12]) - int(before[11]) - int(before[12])
            assert status()["frames"] == frames
            assert cpu_ticks <= 2, cpu_ticks
            memory = [line for line in Path(f"/proc/{pid}/status").read_text().splitlines() if line.startswith(("VmRSS:", "VmSize:"))]
            os.kill(pid, signal.SIGTERM)
            time.sleep(0.2)
            run("start", "--no-plugin")
            second = status()
            assert second["pid"] != pid and second["preset"] == "cyber-neon"
            os.kill(second["pid"], signal.SIGKILL)
            time.sleep(0.1)
            run("start", "--no-plugin")
            assert status()["pid"] != second["pid"]
            run("stop")
            # Immediate restart after stop must be safe, including singleton lock cleanup.
            run("start", "--no-plugin")
            print(json.dumps({"result": "passed", "idle_cpu_ticks_per_second": cpu_ticks, "idle_frames_added": 0, "memory": memory, "checks": ["singleton", "hot-reload", "invalid-config-keeps-last-good", "atomic-save", "persistent-toggle-and-preset", "SIGTERM", "SIGKILL-stale-socket-recovery", "immediate-restart"]}, indent=2))
        finally:
            run("stop", check=False)


if __name__ == "__main__":
    main()
