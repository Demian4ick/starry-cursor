import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("starry_benchmark", Path(__file__).resolve().parents[1] / "benchmarks/run.py")
benchmark = importlib.util.module_from_spec(spec)
spec.loader.exec_module(benchmark)


class BenchmarkTests(unittest.TestCase):
    def test_normal_desktop_refused(self):
        with patch.dict(benchmark.os.environ, {"XDG_RUNTIME_DIR": "/run/user/1000", "HYPRLAND_INSTANCE_SIGNATURE": "test", "STARRY_BENCH_RUNTIME": "/run/user/1000"}):
            with self.assertRaises(RuntimeError):
                benchmark.require_private_runtime()

    def test_gpu_unavailable_is_not_zero(self):
        self.assertIsNone(benchmark.gpu_delta({}, {}, 2))

    def test_gpu_counter_math(self):
        before = {"amdgpu/pci/1": {"drm-engine-gfx": 10_000_000}}
        after = {"amdgpu/pci/1": {"drm-engine-gfx": 210_000_000}}
        self.assertAlmostEqual(benchmark.gpu_delta(before, after, 2)["drm-engine-gfx"], 10)
        self.assertIsNone(benchmark.gpu_delta(after, before, 2))

    def test_duplicate_gpu_descriptors_not_counted_twice(self):
        class FD:
            def read_text(self):
                return "drm-driver: amdgpu\ndrm-pdev: pci\ndrm-client-id: 42\ndrm-engine-gfx: 1234 ns\n"
        with patch.object(benchmark.Path, "iterdir", return_value=iter([FD(), FD()])):
            clients = benchmark.gpu_clients(123)
        self.assertEqual(len(clients), 1)

    def test_cpu_percent_and_memory_units(self):
        def sample(at, ticks):
            return {"at": at, "processes": {"starry": {"cpu_ticks": ticks, "gpu": {},
                    "memory_kib": {"rss": 2048, "pss": 1536, "private": 1024}}},
                    "available_mib": 1000, "temperature_c": {"k10temp": 50}}
        with patch.object(benchmark, "HZ", 100):
            result = benchmark.summarize([sample(10, 100), sample(12, 110)])
        process = result["processes"]["starry"]
        self.assertAlmostEqual(process["cpu_percent_one_core"], 5)
        self.assertEqual(process["rss_peak_mib"], 2)
        self.assertEqual(process["pss_median_mib"], 1.5)


if __name__ == "__main__":
    unittest.main()
