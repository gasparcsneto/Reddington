import unittest
from pathlib import Path


def read(path):
    return (Path(__file__).resolve().parents[1] / path).read_text()


class Phase129Contract(unittest.TestCase):
    def test_guards_cover_arguments_results_and_preview_tokens(self):
        filters = read("src/expression_filters.rs")
        self.assertIn("args.iter().any(holds_secret)", filters)
        self.assertIn("(!holds_secret(&result)).then_some(result)", filters)
        self.assertIn("contains_secret_material(key) || holds_secret(value)", filters)
        self.assertIn("let masked = mask_preview_text(&token, &vars)", read("src/studio_expressions.rs"))
        self.assertIn("if contains_secret_material(raw)", read("src/workspace_vars.rs"))
        self.assertIn("studio_phase129_expression_secret_fence_smoke.py", read(".github/workflows/phase-0.yml"))
