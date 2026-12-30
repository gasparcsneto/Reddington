"""Registration of the shared run annotation UI and its live regression coverage."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class RunAnnotationContract(unittest.TestCase):
    def test_both_surfaces_open_the_shared_editor(self):
        for surface in ("web/trigger-runtime.js", "web/cloudroom-chat.js"):
            with self.subTest(surface=surface):
                text = read(surface)
                self.assertIn("from './run-annotations.js'", text)
                self.assertIn("runAnnotationButton(request,", text)
        self.assertIn('include_str!("../web/run-annotations.js")', read("src/main.rs"))
        self.assertEqual(read("web/index.html").count('id="run-annotation-template"'), 1)

    def test_browser_and_real_server_smokes_are_registered(self):
        steps = [line.strip() for line in read(".github/workflows/phase-0.yml").splitlines()]
        run = "python3 tests/studio_phase192_run_annotations_smoke.py"
        for step in (run, run + " --browser", "node --input-type=module --check < web/run-annotations.js"):
            self.assertIn(step, steps)
        self.assertTrue((ROOT / "tests/e2e/phase192_run_annotations.cjs").is_file())

    def test_matrix_retains_the_original_annotation_evidence(self):
        matrix = read("docs/PARITY_MATRIX.md")
        entry = next(line for line in matrix.splitlines()
                     if line.startswith("| Custom execution data, execution annotations, time saved |"))
        self.assertIn("Phase 192: add a rating, tags and a note", entry)
        self.assertIn("### Run annotations (Phase 192)", read("CHANGELOG.md"))
        self.assertIn("## Phase 192: annotate an execution", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of run annotations (Phase 192)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
