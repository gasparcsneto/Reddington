import unittest
from pathlib import Path


def read(path):
    return (Path(__file__).resolve().parents[1] / path).read_text()


class Phase130Contract(unittest.TestCase):
    def test_new_revision_guard_before_storage(self):
        source = read("src/sqlite.rs")
        persist = source.split("fn persist_revision(", 1)[1].split("impl WorkflowStore", 1)[0]
        self.assertLess(persist.index("validate_workflow_expression_literals(&workflow)"),
                        persist.index("let tx = self.write()?"))
        self.assertIn("contains_secret_material(token) && expression_filters::split(token).is_some()",
                      read("src/workspace_vars.rs"))
        self.assertIn("studio_phase130_expression_revision_fence_smoke.py",
                      read(".github/workflows/phase-0.yml"))
