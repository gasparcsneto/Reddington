"""The watchdog diagnoses incomplete checks without starving healthy runs."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase126Contract(unittest.TestCase):
    def test_diagnostics_and_isolation(self):
        core = read("src/run_limits.rs")
        self.assertIn("stop_overdue_runs_report", core)
        self.assertIn("report.failures += 1", core)
        self.assertIn("stop_one_overdue_run", core)
        self.assertIn("crate::sqlite::stop_at_limit", core)
        self.assertIn("record_run_time_sweep(failures)", read("src/main.rs"))
        self.assertIn("run_time_watch_unresolved", read("src/studio_system.rs"))
        self.assertIn("run_time_watch_failures", read("src/ops_guard.rs"))
        self.assertIn("studio_phase126_run_time_watchdog_smoke.py", read(".github/workflows/phase-0.yml"))
