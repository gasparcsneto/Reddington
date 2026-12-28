"""Group duplication reuses the bounded copy validator and one insertion."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase165ContractTests(unittest.TestCase):
    def test_duplicate_is_local_and_does_not_replace_either_clipboard(self):
        editor = read("web/editor.js")
        action = editor[editor.index("function duplicateNode()"):editor.index("function copyNode()")]
        self.assertIn("if (state.selection.size > 1) return duplicateLinearSelection()", action)
        self.assertIn("singleNodeAction()", action)
        duplicate = editor[editor.index("function duplicateLinearSelection()"):editor.index("function pasteLinearSelection()")]
        self.assertIn("const held = captureLinearSelection()", duplicate)
        self.assertIn("edge.to === held.clips[0].id", duplicate)
        self.assertIn("insertLinearSelection(held, nodeById(incoming.from), 'Duplicated')", duplicate)
        self.assertNotIn("groupClipboard", duplicate)
        self.assertNotIn("localStorage", duplicate)
        paste = editor[editor.index("function pasteLinearSelection()"):editor.index("function insertLinearSelection(")]
        self.assertIn("insertLinearSelection(groupClipboard, selectedNode(), 'Pasted')", paste)
        insert = editor[editor.index("function insertLinearSelection("):editor.index("function addNode(config)")]
        self.assertEqual(insert.count("ergonomics?.record()"), 1)
        self.assertIn("while (used.has(id))", insert)
        self.assertIn("used.add(id)", insert)
        self.assertIn("parent.id", insert)

    def test_browser_graph_and_chat_proof_is_wired(self):
        self.assertIn("python3 tests/studio_phase165_duplicate_selection_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("repeated_static_chain_copies_need_unique_ids_and_can_be_removed", read("src/model.rs"))
        self.assertIn("Phase 165-R", read("docs/PARITY_MATRIX.md"))
        self.assertIn("Phase 165-R", read("CHANGELOG.md"))


if __name__ == "__main__":
    unittest.main()
