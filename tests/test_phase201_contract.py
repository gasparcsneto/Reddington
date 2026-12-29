from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class McpReceiptContract(unittest.TestCase):
    def test_real_worker_recovery_smoke_is_in_ci(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text().splitlines()
        self.assertIn("python3 tests/studio_phase201_mcp_effect_receipt_smoke.py",
                      [command.strip() for command in ci])
        self.assertIn("### Limits of durable MCP receipts (Phase 201)",
                      (ROOT / "docs/RELEASE_READINESS.md").read_text())
