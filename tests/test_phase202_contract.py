from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class HttpDispatchContract(unittest.TestCase):
    def test_live_recovery_smoke_and_operating_limits(self):
        commands = (ROOT / ".github/workflows/phase-0.yml").read_text().splitlines()
        self.assertIn("python3 tests/studio_phase202_http_dispatch_receipts_smoke.py",
                      [command.strip() for command in commands])
        self.assertIn("### Limits of durable HTTP receipts (Phase 202)",
                      (ROOT / "docs/RELEASE_READINESS.md").read_text())
