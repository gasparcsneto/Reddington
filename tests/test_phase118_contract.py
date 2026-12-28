"""Queue promises are bounded and feed actual admission, not synthetic replies."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class Phase118Contract(unittest.TestCase):
    def test_real_admission_and_authority(self):
        queue = (ROOT / "src/harness_queue.rs").read_text()
        for text in ("MAX_THREADS: usize = 64", "MAX_PENDING: usize = drafts::MAX_PER_THREAD",
                     "MAX_PROMPT: usize = 8 * 1024", "claim.access.active()",
                     "crate::studio_chat_api::launch_queued", "claim.actor.clone()",
                     "first.starting && first.id == claim.id", '"persistent": true'):
            self.assertIn(text, queue)
        chat = (ROOT / "src/studio_chat_api.rs").read_text()
        self.assertIn("queue::pending(&id)", chat)
        self.assertIn("queue::validate(&id, claim", chat)
        self.assertRegex(chat, r"admit_user_message\(\s*store\.clone\(\),\s*&id,\s*draft,\s*true,\s*Some\(claim\),\s*None\s*,?\s*\)")
        self.assertIn("drop(start_admitted(store, id, admitted, access))", chat)
        harness = (ROOT / "src/harness_api.rs").read_text()
        self.assertIn("running(key) || queue::pending(key)", harness)

    def test_ui_and_evidence(self):
        ui = (ROOT / "web/cloudroom-chat.js").read_text()
        self.assertIn("body.textContent = item.content", ui)
        self.assertIn("item.can_cancel", ui)
        self.assertIn("cloudroom-queue", ui)
        self.assertIn("studio_phase118_harness_queue_smoke.py",
                      (ROOT / ".github/workflows/phase-0.yml").read_text())
        for path in ("docs/PARITY_MATRIX.md", "docs/CONSOLIDATION_STUDIO_GUIDE.md"):
            self.assertIn("Phase 118", (ROOT / path).read_text())


if __name__ == "__main__":
    unittest.main()
