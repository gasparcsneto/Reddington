"""ACP deadlines are applied during negotiation and transport writes."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class Phase121Contract(unittest.TestCase):
    def test_deadlines_and_poisoned_transport(self):
        harness = (ROOT / "src/harness.rs").read_text()
        self.assertIn("deadline.min(Instant::now() + HANDSHAKE)", harness)
        self.assertIn("deadline.min(now + WRITE_GRACE)", harness)
        self.assertIn("timeout_at(until,", harness)
        self.assertIn("if peer.write_failed", harness)
        self.assertIn("end.acp_session_id = None;", harness)
        self.assertIn("studio_phase121_harness_deadline_smoke.py",
                      (ROOT / ".github/workflows/phase-0.yml").read_text())
