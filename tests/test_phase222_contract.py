"""Keep the item Switch output policy covered in hosted browser validation."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class SwitchOutputPolicyContract(unittest.TestCase):
    def test_browser_smoke_is_registered_after_browser_install(self):
        pipeline = (ROOT / ".github/workflows/phase-0.yml").read_text()
        command = "python3 tests/studio_phase222_switch_output_policy_smoke.py --browser"
        self.assertEqual(pipeline.count(command), 1)
        self.assertLess(pipeline.index("npx playwright install --with-deps chromium"), pipeline.index(command))

    def test_worker_restart_smoke_is_registered_once(self):
        pipeline = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertEqual(pipeline.count("python3 tests/studio_phase223_mutating_batch_recovery_smoke.py"), 1)
