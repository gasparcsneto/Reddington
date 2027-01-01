"""Check compatibility and registration for workflow sticky notes."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class StickyNoteContract(unittest.TestCase):
    def test_plain_format_keeps_the_legacy_serialization(self):
        format_source = read("src/workflow_annotations.rs")
        self.assertIn('skip_serializing_if = "AnnotationFormat::is_plain"', format_source)
        self.assertIn("pub const IR_VERSION: u32 = 19", format_source)

    def test_preview_uses_text_and_is_shared(self):
        notes = read("web/canvas-annotations.js")
        self.assertNotIn("innerHTML", notes)
        self.assertIn("card(note, false)", notes)
        self.assertIn("annotations.openNotes()", read("web/editor.js"))

    def test_ci_runs_notes_and_group_contracts_and_matrix_cites_them(self):
        smoke = "python3 tests/studio_phase195_markdown_sticky_notes_smoke.py"
        steps = [line.strip() for line in read(".github/workflows/phase-0.yml").splitlines()]
        self.assertIn(smoke, steps)
        self.assertIn(smoke + " --browser", steps)
        self.assertIn("python3 tests/studio_phase29_api_smoke.py", steps)
        row = next(line for line in read("docs/PARITY_MATRIX.md").splitlines()
                   if line.startswith("| Sticky notes and canvas groups |"))
        self.assertIn("| Has |", row)
        for evidence in ("src/workflow_groups.rs", "web/canvas-groups.js",
                         "tests/studio_phase29_api_smoke.py",
                         "tests/studio_phase195_markdown_sticky_notes_smoke.py"):
            self.assertIn(f"`{evidence}`", row)


if __name__ == "__main__":
    unittest.main()
