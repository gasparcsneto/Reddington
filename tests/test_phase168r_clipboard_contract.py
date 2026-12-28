"""A copied node retains configuration, not pins or long key-shaped literals."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase168RClipboardContractTests(unittest.TestCase):
    def test_all_copy_paths_share_pin_and_provider_key_fence(self):
        editor = read("web/editor.js")
        shape = editor[editor.index("function hasClipboardProviderKey("):editor.index("function copyOfNode(")]
        self.assertIn('matchAll(/(^|[^A-Za-z0-9])sk-', shape)
        self.assertIn("++count >= 20", shape)
        self.assertIn("pending.push(key, entry)", shape)
        copy = editor[editor.index("function copyOfNode("):editor.index("function duplicateNode()")]
        self.assertIn("delete copy.pinned_output", copy)
        self.assertIn("delete copy.pin_enabled", copy)
        self.assertLess(copy.index("delete copy.pinned_output"), copy.index("hasClipboardProviderKey(copy)"))
        self.assertIn("MAX_NODE_COPY_BYTES = 128 * 1024", editor)
        self.assertIn("MAX_NODE_COPY_BYTES", copy)
        duplicate = editor[editor.index("function duplicateNode()"):editor.index("function copyNode()")]
        self.assertIn("...copyOfNode(node)", duplicate)
        single = editor[editor.index("function copyNode()"):editor.index("function pasteNode()")]
        self.assertIn("node: copyOfNode(node)", single)
        group = editor[editor.index("function captureLinearSelection()"):editor.index("function copyLinearSelection()")]
        self.assertIn("const config = copyOfNode(node)", group)

    def test_legacy_clipboard_is_normalized_before_paste(self):
        editor = read("web/editor.js")
        paste = editor[editor.index("function pasteNode()"):editor.index("function captureLinearSelection()")]
        self.assertIn("held.node = copyOfNode(held.node)", paste)
        self.assertIn("localStorage.removeItem(NODE_CLIPBOARD)", paste)
        self.assertIn("localStorage.setItem(NODE_CLIPBOARD, cleaned)", paste)
        self.assertLess(paste.index("held.node = copyOfNode"), paste.index("bumpSchema(held.schema_version)"))
        self.assertLess(paste.index("held.node = copyOfNode"), paste.index("addNode(held.node)"))
        self.assertIn("python3 tests/studio_phase168_clipboard_privacy_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("unpinned_copy_serializes_configuration_without_observed_data", read("src/model.rs"))
        self.assertIn("Phase 168-R", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
