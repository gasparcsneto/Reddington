"""Contract checks for the word boundary of the key-prefix rule."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase58ContractTests(unittest.TestCase):
    def test_the_shared_check_asks_where_a_key_could_start(self):
        providers = read("src/model_providers.rs")
        check = providers[providers.index("pub fn contains_secret_material("):]
        check = check[:check.index("\n}\n")]
        self.assertIn('starts_credential(value, "sk-")', check)
        self.assertNotIn('value.contains("sk-")', check)
        # The other rules are the ones that were there.
        for rule in ('lowered.contains("api_key=")', 'lowered.contains("authorization:")', 'value.contains("Bearer ")'):
            self.assertIn(rule, check)
        boundary = providers[providers.index("pub fn starts_credential("):]
        boundary = boundary[:boundary.index("\n}\n")]
        self.assertIn("is_ascii_alphanumeric", boundary)
        self.assertIn("match_indices(prefix)", boundary)

    def test_the_guardrail_skips_a_prefix_inside_a_word(self):
        guardrail = read("src/workflow_guardrail.rs")
        body = guardrail[guardrail.index("fn redact_prefixed("):]
        body = body[:body.index("\n}\n")]
        self.assertIn("inside_a_word", body)
        self.assertIn("chars[index - 1].is_ascii_alphanumeric()", body)

    def test_no_schema_moved(self):
        self.assertIn("SCHEMA_VERSION: i64 = crate::compute_rental::RECONCILIATION_SCHEMA_VERSION", read("src/sqlite.rs"))
        self.assertIn("SQLite `user_version` stays 65", read("CHANGELOG.md"))

    def test_the_smoke_keeps_no_key_literal(self):
        smoke = read("tests/studio_phase58_plain_words_smoke.py")
        self.assertIn('KEY = "sk-" + "x1Y2" * 6', smoke)

    def test_ci_and_docs(self):
        self.assertIn("python3 tests/studio_phase58_plain_words_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 58)", read("CHANGELOG.md"))
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        section = guide[guide.index("## Phase 58 words that contain a key prefix"):]
        # The limits are said out loud: what the check never covered.
        self.assertIn("not scanned as a whole", section)
        self.assertIn("A run keeps the input it was started with", section)


if __name__ == "__main__":
    unittest.main()
