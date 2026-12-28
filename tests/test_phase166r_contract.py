"""The selection marquee is a bounded transient canvas gesture."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase166ContractTests(unittest.TestCase):
    def test_marquee_state_never_changes_the_workflow(self):
        editor = read("web/editor.js")
        helpers = editor[editor.index("function marqueeBounds("):editor.index("function pinchState()")]
        self.assertIn("viewport.getBoundingClientRect()", helpers)
        self.assertIn("viewport.clientWidth", helpers)
        self.assertIn("viewport.clientHeight", helpers)
        self.assertIn("active.doc !== state.doc", helpers)
        self.assertIn("bounds.right - bounds.left < 6", helpers)
        self.assertIn("state.selection = ids", helpers)
        self.assertIn("state.selected = primary", helpers)
        self.assertIn("paintSelection()", helpers)
        self.assertIn("if (!ids.size) return", helpers)
        self.assertNotIn("state.doc.nodes.push", helpers)
        self.assertNotIn("markDirty()", helpers)
        self.assertNotIn("ergonomics?.record()", helpers)
        down = editor[editor.index("viewport.addEventListener('pointerdown'"):editor.index("viewport.addEventListener('pointermove'")]
        self.assertIn("event.pointerType === 'mouse'", down)
        self.assertIn("event.shiftKey && !spacePan", down)
        self.assertIn("beginMarquee(event)", down)
        self.assertIn("beginPan(event)", down)
        self.assertIn("finishMarquee(event, event.type === 'pointerup')", editor)
        self.assertIn("event.key === 'Escape' && marquee", editor)
        self.assertIn("if (marquee) finishMarquee(null, false)", editor)
        css = read("web/style.css")
        self.assertIn(".canvas-marquee { position: absolute; z-index: 3; pointer-events: none;", css)

    def test_real_browser_and_model_contract_wired(self):
        self.assertIn("python3 tests/studio_phase166_marquee_selection_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("canvas_selection_remains_outside_the_workflow_document", read("src/model.rs"))
        self.assertIn("Phase 166-R", read("docs/PARITY_MATRIX.md"))
        self.assertIn("Phase 166-R", read("CHANGELOG.md"))


if __name__ == "__main__":
    unittest.main()
