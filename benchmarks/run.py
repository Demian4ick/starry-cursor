#!/usr/bin/env python3
"""Measure real effects in a pre-created private nested Hyprland session.

Refuses the normal desktop runtime. No screenshots, GUI window manipulation,
or physical input. Linux /proc resource samples do not wake the measured app.
"""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import statistics
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / "target/release/starry-cursor"
DRIVER = ROOT / "target/release/examples/benchmark_pointer"
HZ = os.sysconf("SC_CLK_TCK")
OUTPUT = ROOT / "build/benchmarks"


def require_private_runtime():
    runtime = Path(os.environ["XDG_RUNTIME_DIR"]).resolve()
    signature = os.environ["HYPRLAND_INSTANCE_SIGNATURE"]
    if runtime.parent != Path("/tmp/opencode") or str(runtime) != os.environ.get("STARRY_BENCH_RUNTIME"):
        raise RuntimeError("Benchmark refuses the normal desktop: provide a private marked /tmp/opencode runtime")
    if (runtime / "benchmark-ok").read_text().strip() != signature:
        raise RuntimeError("Private compositor marker mismatch")
    if not (runtime / "hypr" / signature / ".socket.sock").is_socket():
        raise RuntimeError("Private Hyprland IPC socket missing")
    for key in ["HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME"]:
        if not Path(os.environ[key]).resolve().is_relative_to(Path("/tmp/opencode")):
            raise RuntimeError(f"Benchmark refuses a non-private {key}")
    return runtime


def command(*args, payload=None, check=True):
    result = subprocess.run([str(BINARY), *args], input=json.dumps(payload) if payload is not None else None,
                            text=True, capture_output=True, timeout=15)
    if check and result.returncode:
        raise RuntimeError(result.stderr.strip() or result.stdout.strip())
    return result


def api(*args):
    return json.loads(command(*args).stdout)


def cpu_ticks(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()
    return int(fields[11]) + int(fields[12])


def memory_kib(pid):
    text = Path(f"/proc/{pid}/smaps_rollup").read_text()
    values = {key: int(value) for key, value in re.findall(r"^(\w+):\s+(\d+) kB", text, re.M)}
    return {"rss": values.get("Rss", 0), "pss": values.get("Pss", 0),
            "private": sum(values.get(k, 0) for k in ["Private_Clean", "Private_Dirty", "Private_Hugetlb"])}


def gpu_clients(pid):
    clients = {}
    root = Path(f"/proc/{pid}/fdinfo")
    for path in root.iterdir():
        try:
            fields = dict(line.split(":", 1) for line in path.read_text().splitlines() if ":" in line)
        except (OSError, ValueError):
            continue
        if "drm-client-id" not in fields:
            continue
        identity = (fields.get("drm-driver", "").strip(), fields.get("drm-pdev", "").strip(), fields["drm-client-id"].strip())
        counters = {}
        for key, value in fields.items():
            if key.startswith("drm-engine-") and re.fullmatch(r"\s*\d+\s+ns\s*", value):
                counters[key] = int(value.split()[0])
        # Repeated FDs referring to the same DRM client must not be double-counted.
        if counters:
            clients["/".join(identity)] = counters
    return clients


def gpu_delta(before, after, seconds):
    engines = {}
    for identity in before.keys() & after.keys():
        for engine in before[identity].keys() & after[identity].keys():
            delta = after[identity][engine] - before[identity][engine]
            if delta >= 0:
                engines[engine] = engines.get(engine, 0) + delta
    return {key: 100 * value / (seconds * 1e9) for key, value in engines.items()} if engines else None


def available_memory_mib():
    text = Path("/proc/meminfo").read_text()
    return int(re.search(r"^MemAvailable:\s+(\d+)", text, re.M)[1]) / 1024


def temperatures():
    result = {}
    for folder in Path("/sys/class/hwmon").glob("hwmon*"):
        try:
            name = (folder / "name").read_text().strip()
            if name not in {"amdgpu", "k10temp"}:
                continue
            value = int((folder / "temp1_input").read_text()) / 1000
            result[name] = value
        except (OSError, ValueError):
            pass
    return result


def sample(pids, with_memory=True):
    processes = {}
    for role, pid in pids.items():
        processes[role] = {"cpu_ticks": cpu_ticks(pid), "gpu": gpu_clients(pid)}
        if with_memory:
            processes[role]["memory_kib"] = memory_kib(pid)
    return {"at": time.monotonic(), "processes": processes,
            "available_mib": available_memory_mib(), "temperature_c": temperatures()}


def summarize(samples):
    start, end = samples[0], samples[-1]
    elapsed = end["at"] - start["at"]
    processes = {}
    for role, first in start["processes"].items():
        last = end["processes"][role]
        memories = [s["processes"][role]["memory_kib"] for s in samples if "memory_kib" in s["processes"][role]]
        processes[role] = {
            "cpu_percent_one_core": 100 * (last["cpu_ticks"] - first["cpu_ticks"]) / HZ / elapsed,
            "rss_peak_mib": max(m["rss"] for m in memories) / 1024,
            "pss_median_mib": statistics.median(m["pss"] for m in memories) / 1024,
            "pss_start_mib": memories[0]["pss"] / 1024,
            "pss_end_mib": memories[-1]["pss"] / 1024,
            "private_peak_mib": max(m["private"] for m in memories) / 1024,
            "gpu_engine_percent": gpu_delta(first["gpu"], last["gpu"], elapsed),
        }
    return {"elapsed_s": elapsed, "processes": processes,
            "min_available_mib": min(s["available_mib"] for s in samples),
            "max_temperature_c": {key: max(s["temperature_c"].get(key, 0) for s in samples)
                                  for key in set().union(*(s["temperature_c"] for s in samples))}}


CASES = [
    {"name": "baseline_no_app", "preset": None, "pointer": True},
    {"name": "idle_enabled", "preset": "osu-classic", "pointer": False},
    {"name": "disabled_moving", "preset": "osu-classic", "enabled": False, "pointer": True},
    *[{"name": name, "preset": name, "pointer": True} for name in ["osu-classic", "dreamy", "cyber-neon", "minimal", "custom"]],
    {"name": "click_burst", "preset": "custom", "pointer": True, "stationary": True,
     "click_hz": 5, "settings": {"effects": ["click-burst"]}},
    {"name": "custom_clicks", "preset": "custom", "pointer": True, "click_hz": 2},
    {"name": "stress_10000", "preset": "custom", "pointer": True, "click_hz": 5,
     "settings": {"particle_count": 600.0, "lifetime": 5.0, "max_particles": 10000, "glow_intensity": 1.5}},
    {"name": "memory_60s", "preset": "custom", "pointer": True, "click_hz": 2, "seconds": 60, "repeat_once": True},
]


def configure(case):
    file = Path(os.environ["XDG_CONFIG_HOME"]) / "starry-cursor/config.toml"
    file.parent.mkdir(parents=True, exist_ok=True)
    # Fresh process per case. No benchmark commands ever touch the user's file.
    file.write_text(f'preset = "{case["preset"]}"\nenabled = {str(case.get("enabled", True)).lower()}\nfps_limit = 60\n')
    if case.get("settings"):
        snapshot = api("config-json")
        api_result = command("configure", payload={"revision": snapshot["revision"], "set": case["settings"]})
        json.loads(api_result.stdout)


def run_case(case, repeat, seconds, warmup, input_hz, metrics_enabled):
    driver = None
    engine_started = False
    process_roles = {"hyprland": int(os.environ["STARRY_BENCH_HYPR_PID"]),
                     "headless_parent": int(os.environ["STARRY_BENCH_PARENT_PID"])}
    samples = []
    try:
        if case["preset"] is not None:
            configure(case)
            command("start")
            engine_started = True
            initial = api("status")
            process_roles["starry"] = initial["pid"]
        if case["pointer"]:
            args = [str(DRIVER), str(warmup + seconds + 2), str(input_hz), str(case.get("click_hz", 0)), str(int(case.get("stationary", False)))]
            driver = subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        time.sleep(warmup)
        if driver is not None and driver.poll() is not None:
            raise RuntimeError("Pointer workload failed: " + driver.communicate()[1])
        before_status = api("status") if engine_started else None
        if engine_started and metrics_enabled:
            command("metrics", "reset")
        samples.append(sample(process_roles))
        deadline = samples[0]["at"] + seconds
        index = 0
        while time.monotonic() < deadline:
            time.sleep(min(0.25, max(0, deadline-time.monotonic())))
            index += 1
            current = sample(process_roles, with_memory=(index % 4 == 0))
            samples.append(current)
            if current["available_mib"] < 768:
                raise RuntimeError("Safety stop: less than 768 MiB available memory")
            if any(value >= 93 for value in current["temperature_c"].values()):
                raise RuntimeError("Safety stop: CPU/GPU temperature at or above 93 C")
        if "memory_kib" not in samples[-1]["processes"][next(iter(process_roles))]:
            samples.append(sample(process_roles))
        metrics = api("metrics") if engine_started and metrics_enabled else None
        after_status = api("status") if engine_started else None
        if driver is not None and driver.poll() is not None:
            raise RuntimeError("Pointer workload ended before measurement finished")
        result = {"case": case["name"], "repeat": repeat, "requested_input_hz": input_hz if case["pointer"] and not case.get("stationary") else 0,
                  "click_hz": case.get("click_hz", 0), "metrics_enabled": metrics_enabled,
                  "resources": summarize(samples), "timing": metrics, "config": after_status,
                  "frames_submitted_during_window": after_status["frames"] - before_status["frames"] if engine_started else None,
                  "motion_events_during_window": after_status["motion_events"] - before_status["motion_events"] if engine_started else None,
                  "click_events_during_window": after_status["click_events"] - before_status["click_events"] if engine_started else None}
        OUTPUT.mkdir(parents=True, exist_ok=True)
        suffix = "metrics" if metrics_enabled else "plain"
        (OUTPUT / f'{case["name"]}-{repeat}-{suffix}-samples.json').write_text(json.dumps(samples, indent=2))
        return result
    finally:
        if driver is not None:
            if driver.poll() is None:
                driver.terminate()
            try:
                driver.communicate(timeout=5)
            except subprocess.TimeoutExpired:
                driver.kill(); driver.communicate(timeout=3)
        if engine_started:
            command("stop", check=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=float, default=10)
    parser.add_argument("--warmup", type=float, default=3)
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--hz", type=int, default=1000)
    parser.add_argument("--cases", nargs="*")
    parser.add_argument("--without-metrics", action="store_true")
    args = parser.parse_args()
    require_private_runtime()
    if not (2 <= args.seconds <= 120 and 1 <= args.warmup <= 10 and 1 <= args.repeats <= 5 and 15 <= args.hz <= 4000):
        parser.error("Parameters exceed bounded benchmark limits")
    monitors = json.loads(subprocess.check_output(["hyprctl", "-j", "monitors"], text=True))
    if len(monitors) != 1 or monitors[0].get("hardwareDetails", {}).get("backend") != "wayland":
        raise RuntimeError("Benchmark requires one nested Wayland output")
    if command("status", check=False).returncode == 0:
        raise RuntimeError("An engine is already running in this private session")
    os.environ["STARRY_METRICS"] = "0" if args.without_metrics else "1"
    selected = [case for case in CASES if not args.cases or case["name"] in args.cases]
    if args.cases and {c["name"] for c in selected} != set(args.cases):
        parser.error("Unknown case")
    metadata = {
        "measured_binary": str(BINARY), "source_commit": subprocess.check_output(["git", "rev-parse", "HEAD"], text=True, cwd=ROOT).strip(),
        "working_tree_dirty": bool(subprocess.check_output(["git", "status", "--porcelain"], text=True, cwd=ROOT).strip()),
        "binary_sha256": hashlib.sha256(BINARY.read_bytes()).hexdigest(),
        "cpu_model": next(line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines() if line.startswith("model name")),
        "logical_cpus": os.cpu_count(), "nice": os.nice(0), "kernel": os.uname().release,
        "monitor": {k: monitors[0][k] for k in ["name", "width", "height", "scale", "refreshRate"]},
        "seconds": args.seconds, "warmup_s": args.warmup, "repeats": args.repeats, "input_hz": args.hz,
        "limits": "nested headless session; host CPU/GPU shared with normal user activity; GPU metrics only when per-client fdinfo exists",
    }
    report = {"metadata": metadata, "runs": []}
    OUTPUT.mkdir(parents=True, exist_ok=True)
    report_path = OUTPUT / ("without-metrics.json" if args.without_metrics else "results.json")
    try:
        # Rotate the order to reduce bias from temperature, caching, and background activity.
        for repeat in range(args.repeats):
            cases = selected[repeat % len(selected):] + selected[:repeat % len(selected)]
            for case in cases:
                if case.get("repeat_once") and repeat > 0:
                    continue
                result = run_case(case, repeat+1, case.get("seconds", args.seconds), args.warmup, args.hz, not args.without_metrics)
                report["runs"].append(result)
                report_path.write_text(json.dumps(report, indent=2))
                app = result["resources"]["processes"].get("starry", {})
                frames = sum(o["submitted"] for o in (result["timing"] or {}).get("outputs", []))
                print(f'{case["name"]} #{repeat+1}: CPU={app.get("cpu_percent_one_core", 0):.2f}% RSS={app.get("rss_peak_mib", 0):.1f} MiB submitted={frames}', flush=True)
        print(f"Benchmark report: {report_path}", flush=True)
    except Exception as error:
        report["error"] = str(error)
        report_path.write_text(json.dumps(report, indent=2))
        raise


if __name__ == "__main__":
    main()
