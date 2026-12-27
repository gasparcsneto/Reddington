"""Detached ACP only; no automatic replay, and original authority is retained."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class Phase116Contract(unittest.TestCase):
    def test_admission_and_cancellation(self):
        chat = (ROOT / "src/studio_chat_api.rs").read_text()
        self.assertIn("background turns require an enabled ACP provider", chat)
        self.assertRegex(chat, r"\.reservation\s*\.attach\(")
        harness = (ROOT / "src/harness_api.rs").read_text()
        self.assertIn("live.owner.active()", harness)
        self.assertIn("sender.closed(), if !self.background()", harness)
        self.assertIn("self.wait_revocation()", harness)
        self.assertIn('response["background_stream"]', harness)

    def test_ui_and_evidence(self):
        ui = (ROOT / "web/cloudroom-chat.js").read_text()
        self.assertIn("background: true", ui)
        self.assertIn("background_stream", ui)
        for path in ("docs/PARITY_MATRIX.md", "docs/CONSOLIDATION_STUDIO_GUIDE.md"):
            self.assertIn("Phase 116", (ROOT / path).read_text())
        self.assertIn("studio_phase116_background_harness_smoke.py",
                      (ROOT / ".github/workflows/phase-0.yml").read_text())


if __name__ == "__main__":
    unittest.main()
