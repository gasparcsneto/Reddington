"""Waiting prompt edits and moves do not change the retained authority."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class Phase119Contract(unittest.TestCase):
    def test_guarded_queue_edit(self):
        queue = (ROOT / "src/harness_queue.rs").read_text()
        for text in (".patch(edit)", "self.can_edit(index, actor, role)",
                     "self.items[index].content = content",
                     "self.can_move(index, target, actor, role)",
                     "self.items.swap(index, target)", "neighbor.actor.0 == actor",
                     "item.actor.0 == actor", "updated.update(index, &actor, role, change)"):
            self.assertIn(text, queue)
        self.assertIn("item.starting", queue)
        self.assertIn("item.access.active()", queue)

    def test_ui_and_evidence(self):
        ui = (ROOT / "web/cloudroom-chat.js").read_text()
        for text in ("item.can_edit", "item.can_move_up", "item.can_move_down", "'PATCH'"):
            self.assertIn(text, ui)
        self.assertIn("studio_phase119_queue_edits_smoke.py",
                      (ROOT / ".github/workflows/phase-0.yml").read_text())
        for path in ("docs/PARITY_MATRIX.md", "docs/CONSOLIDATION_STUDIO_GUIDE.md"):
            self.assertIn("Phase 119", (ROOT / path).read_text())


if __name__ == "__main__":
    unittest.main()
