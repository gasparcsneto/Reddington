"""A live window is bounded, authorized and never advertised as durable."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class Phase117Contract(unittest.TestCase):
    def test_active_window_and_gap(self):
        source = (ROOT / "src/harness_api.rs").read_text()
        for text in ("MAX_WINDOWS: usize = 64", "WINDOW_BYTES: usize = 64 * 1024",
                     "WINDOW_EVENTS: usize = 128", "live.stream_id == query.stream_id",
                     "live.owner.active()", "after + 1 < first",
                     "window.since(query.after)", '"/api/chat/sessions/{id}/harness/events"'):
            self.assertIn(text, source)
        self.assertIn("turns().lock().unwrap().remove(&self.thread)", source)

    def test_ui_and_validation(self):
        ui = (ROOT / "web/cloudroom-chat.js").read_text()
        self.assertIn("page.gap", ui)
        self.assertIn("cursor.after = page.next", ui)
        self.assertIn("body.textContent = recent.text", ui)
        self.assertIn("earlier", ui.lower())
        self.assertIn("studio_phase117_harness_events_smoke.py",
                      (ROOT / ".github/workflows/phase-0.yml").read_text())
        self.assertIn("Phase 117", (ROOT / "docs/PARITY_MATRIX.md").read_text())
        self.assertIn("Phase 117", (ROOT / "docs/CONSOLIDATION_STUDIO_GUIDE.md").read_text())


if __name__ == "__main__":
    unittest.main()
