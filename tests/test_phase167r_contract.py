"""A narrow provider-key literal fence precedes new workflow persistence."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase167ContractTests(unittest.TestCase):
    def test_revision_fence_is_recursive_and_does_not_change_raw_run_inputs(self):
        source = read("src/workspace_vars.rs")
        shape = source[source.index("fn has_long_provider_key("):source.index("fn value_has_long_provider_key(")]
        self.assertIn("MIN_BODY_ALPHANUMERIC: usize = 20", shape)
        self.assertIn('match_indices("sk-")', shape)
        self.assertIn(".is_some_and(u8::is_ascii_alphanumeric)", shape)
        self.assertIn(".take(MIN_BODY_ALPHANUMERIC)", shape)
        walk = source[source.index("fn value_has_long_provider_key("):source.index("pub(crate) fn validate_workflow_expression_literals(")]
        self.assertIn("Value::Array", walk)
        self.assertIn("has_long_provider_key(key) || value_has_long_provider_key(value)", walk)
        gate = source[source.index("pub(crate) fn validate_workflow_expression_literals("):source.index("pub fn collect_tokens(")]
        self.assertIn("value_has_secret_expression(&document)", gate)
        self.assertIn("value_has_long_provider_key(&document)", gate)
        self.assertLess(gate.index("value_has_secret_expression"), gate.index("value_has_long_provider_key"))
        store = read("src/sqlite.rs")
        persist = store[store.index("fn persist_revision("):store.index("impl WorkflowStore for SqliteStore")]
        self.assertLess(persist.index("validate_workflow_expression_literals"), persist.index("self.write()?"))
        run = store[store.index("fn submit_run("):store.index("fn submit_run(") + 1000]
        self.assertIn("validate_payload(&request.input)?", run)
        self.assertNotIn("has_long_provider_key", run)

    def test_wiring_and_scope(self):
        self.assertIn("python3 tests/studio_phase167_provider_key_revision_fence_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("Phase 167-R", read("docs/PARITY_MATRIX.md"))
        self.assertIn("Phase 167-R", read("CHANGELOG.md"))


if __name__ == "__main__":
    unittest.main()
