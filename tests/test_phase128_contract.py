from pathlib import Path
import unittest


def read(path):
    return (Path(__file__).resolve().parents[1] / path).read_text()


class Phase128Contract(unittest.TestCase):
    def test_conditional_is_catalogued_with_exact_scalar_equality(self):
        source = read("src/expression_filters.rs")
        self.assertIn('name: "if_equal"', source)
        self.assertIn('"if_equal" if args.len() == 3', source)
        self.assertIn("holds_secret(arg)", source)
        self.assertIn("value == args[0]", source)
        scalar_helpers = source[source.index("fn scalar_operands("):source.index("fn text_operands(")]
        self.assertIn('"if_equal"', scalar_helpers)
        self.assertIn("Argument::ScalarInput(path) if scalar_operands(&current.name)", source)
        self.assertIn("studio_phase128_conditional_expressions_smoke.py",
                      read(".github/workflows/phase-0.yml"))
