"""Contract checks: condition nodes with more comparisons and several tests."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase80ContractTests(unittest.TestCase):
    def test_schema_and_gate(self):
        conditions = read("src/workflow_conditions.rs")
        self.assertIn("pub const TESTS_VERSION: u32 = 32;", conditions)
        self.assertIn("pub const MAX_TESTS: usize = 16;", conditions)
        newest = int(re.search(r"pub const MAX_SCHEMA: u32 = (\d+);", read("src/model.rs")).group(1))
        self.assertGreaterEqual(newest, 32)
        # The first four comparisons keep the schema they always had.
        self.assertIn("Self::Exists { .. } | Self::Eq { .. } | Self::Gt { .. } | Self::Lt { .. } => 3,", conditions)
        gate = read("src/model.rs")
        gate = gate[gate.index("(NodeKind::Condition, None, None, Some(predicate), None, None)"):]
        gate = gate[:gate.index("(NodeKind::Wait,")]
        self.assertIn("if predicate.min_schema() > self.schema_version {", gate)
        self.assertIn("predicate.validate()?;", gate)

    def test_a_group_holds_comparisons_only(self):
        conditions = read("src/workflow_conditions.rs")
        validate = conditions[conditions.index("pub(crate) fn validate(&self) -> Result<()> {"):conditions.index("fn validate_one(&self)")]
        self.assertIn("if tests.is_empty() || tests.len() > MAX_TESTS {", validate)
        self.assertIn("if matches!(test, Self::All { .. } | Self::Any { .. }) {", validate)
        holds = conditions[conditions.index("pub fn holds(&self, input: &Payload) -> bool {"):conditions.index("fn select(&self, input: &Payload) -> Port {")]
        self.assertIn("Self::All { tests } => tests.iter().all(|test| test.holds(input)),", holds)
        self.assertIn("Self::Any { tests } => tests.iter().any(|test| test.holds(input)),", holds)
        # One matcher for patterns, the switch node's.
        self.assertIn("crate::workflow_switch::glob_matches(value, found)", holds)
        self.assertNotIn("regex", conditions.lower())

    def test_converter_keeps_old_single_tests(self):
        converter = read("src/n8n_convert.rs")
        condition = converter[converter.index("fn condition(id: &str, parameters: &Value, notes: &mut Notes) -> Piece {"):]
        condition = condition[:condition.index("\n}\n")]
        # The old form first; the tests form only where it cannot say it.
        self.assertLess(condition.index("single_condition(parameters)"), condition.index("tests_condition(id, parameters)"))
        self.assertIn('.or_else(|| Some((tests_condition(id, parameters)?, ["true", "false"])));', condition)
        self.assertIn('text(conditions, "combinator") == Some("or")', converter)
        self.assertIn('text(holder, "combineOperation") == Some("any")', converter)
        needed = converter[converter.index("fn needed_schema(nodes: &[Value]) -> u32 {"):]
        self.assertIn("serde_json::from_value::<Predicate>(predicate.clone()).ok()", needed[:needed.index("\n}\n")])

    def test_editor(self):
        page = read("web/index.html")
        for op in ("exists", "missing", "eq", "ne", "gt", "gte", "lt", "lte", "contains", "not_contains",
                   "starts_with", "ends_with", "matches", "empty", "not_empty", "all", "any"):
            self.assertIn(f'<option value="{op}">', page[page.index('<select id="condition-op"'):page.index('id="condition-literal-control"')], op)
        self.assertIn('<textarea id="condition-tests"', page)
        editor = read("web/editor.js")
        self.assertIn("const CONDITION_TESTS_SCHEMA = 32", editor)
        self.assertIn("if (!FIRST_TESTS.has(op)) bumpSchema(CONDITION_TESTS_SCHEMA)", editor)
        self.assertIn("const FIRST_TESTS = new Set(['exists', 'eq', 'gt', 'lt'])", editor)
        self.assertIn("byId('condition-tests').onchange = action(storePredicate)", editor)

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase80_condition_tests_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 80)", read("CHANGELOG.md"))
        self.assertIn("## Phase 80", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of condition tests (Phase 80)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
