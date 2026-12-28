"""Bounded group clipboard, preserving the existing single-node copy."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase164ContractTests(unittest.TestCase):
    def test_group_clipboard_bounds_and_no_pin_or_browser_storage(self):
        source = read("web/editor.js")
        self.assertIn("const GROUP_COPY_KINDS = new Set(['set', 'wait'])", source)
        self.assertIn("const MAX_GROUP_COPY = 16", source)
        self.assertIn("const MAX_GROUP_COPY_BYTES = 128 * 1024", source)
        section = source[source.index("function captureLinearSelection()"):source.index("function copyLinearSelection()")]
        self.assertIn("entries.length !== 1", section)
        self.assertIn("order.length !== ids.size", section)
        self.assertIn("const config = copyOfNode(node)", section)
        shared = source[source.index("function copyOfNode(node)"):source.index("function duplicateNode()")]
        self.assertIn("delete copy.pinned_output", shared)
        self.assertIn("delete copy.pin_enabled", shared)
        self.assertNotIn("localStorage", section)
        copy = source[source.index("function copyLinearSelection()"):source.index("function duplicateLinearSelection()")]
        self.assertIn("const held = captureLinearSelection()", copy)
        self.assertIn("groupClipboard = held", copy)
        self.assertNotIn("localStorage", copy)
        paste = source[source.index("function insertLinearSelection(held, parent, verb)"):source.index("function addNode(config)")]
        limit = int(re.search(r"pub const MAX_NODES: usize = (\d+);", read("src/model.rs")).group(1))
        self.assertIn(f"state.doc.nodes.length + count > {limit}", paste)
        self.assertIn(f"state.doc.edges.length + count >= {limit}", paste)
        self.assertIn("held.workspace !== workspace", paste)
        self.assertIn("used.add(id)", paste)
        self.assertEqual(paste.count("ergonomics?.record()"), 1)
        self.assertLess(paste.index("ergonomics?.record()"), paste.index("bumpSchema(held.schema)"))
        self.assertLess(paste.index("ergonomics?.record()"), paste.index("state.doc.nodes.push(...copies)"))
        self.assertIn("state.doc.edges.push(edgeFrom(source, copy.id, 'main', 'main'))", paste)

    def test_old_single_node_clipboard_and_new_browser_smoke_are_retained(self):
        editor = read("web/editor.js")
        old = editor[editor.index("function copyNode()"):editor.index("function pasteNode()")]
        self.assertIn("localStorage.setItem(NODE_CLIPBOARD", old)
        self.assertIn("groupClipboard = null", old)
        self.assertIn("python3 tests/studio_phase164_copy_selection_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("Phase 164-R", read("CHANGELOG.md"))
        self.assertIn("Phase 164-R", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
