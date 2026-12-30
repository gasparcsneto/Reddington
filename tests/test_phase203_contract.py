from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class DispatchReceiptInspectorContract(unittest.TestCase):
    def test_api_and_browser_smokes_run_in_ci(self):
        lines = {line.strip() for line in (ROOT / ".github/workflows/phase-0.yml").read_text().splitlines()}
        self.assertIn("python3 tests/studio_phase203_dispatch_receipts_smoke.py", lines)
        self.assertIn("python3 tests/studio_phase203_dispatch_receipts_smoke.py --browser", lines)
        self.assertIn("node --input-type=module --check < web/dispatch-receipts.js", lines)
        self.assertIn("### Limits of inspecting effect receipts (Phase 203)",
                      (ROOT / "docs/RELEASE_READINESS.md").read_text())
