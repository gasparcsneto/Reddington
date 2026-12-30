from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]


class WorkflowStaticDataContract(unittest.TestCase):
    def test_functional_and_canvas_smokes_are_registered(self):
        commands = (ROOT / ".github/workflows/phase-0.yml").read_text().splitlines()
        smoke = "python3 tests/studio_phase205_workflow_static_data_smoke.py"
        self.assertIn(smoke, {line.strip() for line in commands})
        self.assertIn(smoke + " --browser", {line.strip() for line in commands})
        self.assertIn('id="code-static-data"', (ROOT / "web/index.html").read_text())
        self.assertIn("| Workflow static data | Has |", (ROOT / "docs/PARITY_MATRIX.md").read_text())
