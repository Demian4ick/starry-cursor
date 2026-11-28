#!/usr/bin/env python3
"""Integration tests for the Rust JSON API. Uses only a temporary config file."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "target/release/starry-cursor"


def main():
    with tempfile.TemporaryDirectory(prefix="starry-gui-api-", dir="/tmp/opencode") as tmp:
        env = dict(os.environ, XDG_CONFIG_HOME=tmp)

        def run(command, payload=None, check=True):
            result = subprocess.run([BIN, command], input=json.dumps(payload) if payload else None, capture_output=True, text=True, env=env, check=check)
            return json.loads(result.stdout) if result.returncode == 0 else result

        initial = run("config-json")
        path = Path(initial["path"])
        assert initial["resolved"]["preset"] == "osu-classic"
        source = path.read_text()
        changed = run("configure", {"revision": initial["revision"], "set": {"colors": ["#FF00CC", "#00FFEE"], "gravity": 123.0, "effects": ["sparkle"], "enabled": False}})
        assert changed["resolved"]["gravity"] == 123.0
        assert changed["resolved"]["effects"] == ["sparkle"]
        assert not changed["resolved"]["enabled"]
        assert "# Параметры" in path.read_text()
        assert changed["revision"] != initial["revision"]
        committed = path.read_bytes()
        for payload in [
            {"revision": initial["revision"], "set": {"enabled": True}},
            {"revision": changed["revision"], "set": {"gravity": 9999}},
            {"revision": changed["revision"], "set": {"typo": 1}},
            {"revision": changed["revision"], "set": {"colors": []}},
        ]:
            assert run("configure", payload, check=False).returncode != 0
            assert path.read_bytes() == committed
        reset = run("configure", {"revision": changed["revision"], "reset": True})
        assert Path(reset["backup"]).read_bytes() == committed
        assert path.read_text() == source
        assert reset["resolved"]["enabled"]
        # Serialized lock + revision check: exactly one concurrent editor succeeds.
        jobs = []
        for gravity in [100.0, 200.0]:
            job = subprocess.Popen([BIN, "configure"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
            job.stdin.write(json.dumps({"revision": reset["revision"], "set": {"gravity": gravity}}))
            job.stdin.close()
            jobs.append(job)
        for job in jobs:
            job.wait(timeout=5)
        assert sorted(job.returncode for job in jobs) == [0, 1]

        latest = run("config-json")
        saved = run("configure", {"revision": latest["revision"], "set": {"particle_size": 13.5, "fps_limit": 45},
                                   "preset_action": {"action": "save", "name": "Мой стиль"}})
        assert saved["resolved"]["preset"] == "user:Мой стиль"
        assert saved["file"]["saved_presets"]["Мой стиль"]["particle_size"] == 13.5
        assert saved["file"]["saved_presets"]["Мой стиль"]["fps_limit"] == 45
        before = path.read_bytes()
        for payload in [
            {"revision": latest["revision"], "preset_action": {"action": "save", "name": "Stale"}},
            {"revision": saved["revision"], "preset_action": {"action": "save", "name": "Мой стиль"}},
            {"revision": saved["revision"], "preset_action": {"action": "save", "name": "\n"}},
            {"revision": saved["revision"], "preset_action": {"action": "delete", "name": "Missing"}},
            {"revision": saved["revision"], "reset": True, "preset_action": {"action": "save", "name": "Bad"}},
        ]:
            assert run("configure", payload, check=False).returncode != 0
            assert path.read_bytes() == before
        reset = run("configure", {"revision": saved["revision"], "reset": True})
        assert Path(reset["backup"]).read_bytes() == before
        assert reset["resolved"]["preset"] == "osu-classic"
        assert "Мой стиль" in reset["file"]["saved_presets"]

        def cli(*args, check=True):
            return subprocess.run([BIN, "presets", *args], capture_output=True, text=True, env=env, check=check)

        assert json.loads(cli("list").stdout) == ["Мой стиль"]
        selected = json.loads(cli("apply", "Мой стиль").stdout)
        assert selected["resolved"]["particle_size"] == 13.5
        assert selected["resolved"]["fps_limit"] == 45
        assert selected["resolved"]["enabled"]  # saved presets do not save global enabled state
        cli("rename", "Мой стиль", "Ночь / ★")
        assert run("config-json")["resolved"]["preset"] == "user:Ночь / ★"
        cli("save", "Ещё один")
        assert cli("save", "Ещё один", check=False).returncode != 0
        cli("save", "Ещё один", "--overwrite")
        cli("delete", "Ещё один")
        final = run("config-json")
        assert final["resolved"]["preset"] == "custom"
        assert final["resolved"]["particle_size"] == 13.5
        assert json.loads(cli("list").stdout) == ["Ночь / ★"]
        cli("delete", "Ночь / ★")
        assert json.loads(cli("list").stdout) == []
        print("GUI config API: passed (validation, atomic edits, comments, backup, stale revisions, concurrent writers, saved preset lifecycle, CLI, reset preserves library)")


if __name__ == "__main__":
    main()
