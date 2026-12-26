"""Contract checks for the wider browser audit and the node-button click fix."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase48ContractTests(unittest.TestCase):
    def test_node_buttons_are_not_captured_by_the_node_drag(self):
        editor = (ROOT / "web" / "editor.js").read_text()
        handler = editor[editor.index("element.addEventListener('pointerdown', action((start) => {"):]
        guard = handler[:handler.index("element.setPointerCapture(start.pointerId)")]
        self.assertIn("start.target.closest('.port, .node-leaf-add, .node-hover-actions')", guard)
        shell = (ROOT / "web" / "n8n-shell.js").read_text()
        self.assertIn("add.className = 'node-leaf-add'", shell)
        self.assertIn("actions.className = 'node-hover-actions'", shell)

    def test_audit_covers_the_editor_flows_with_real_clicks(self):
        audit = (ROOT / "tests" / "e2e" / "release_audit.cjs").read_text()
        for name in ("node editor:", "drawer: the + on a node", "command palette:", "executions:",
                     "explorer: every tab of every rail panel renders", "phone:"):
            self.assertIn(f"await step('{name}", audit)
        drawer = audit[audit.index("await step('drawer: the + on a node"):audit.index("await step('command palette:")]
        # The step must click as a person does; a scripted element.click() would hide the bug it guards.
        self.assertIn(".node-leaf-add').click()", drawer)
        self.assertIn("page.mouse.down()", drawer)
        self.assertNotIn("evaluate(() => document.querySelector('.node-leaf-add')", drawer)

    def test_readiness_lists_the_coverage_and_the_rough_edges(self):
        readiness = (ROOT / "docs" / "RELEASE_READINESS.md").read_text()
        self.assertIn("13. Phone:", readiness)
        self.assertIn("### Rough edges the audit found in the layout", readiness)


if __name__ == "__main__":
    unittest.main()
