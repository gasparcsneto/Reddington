"""Contract checks for the n8n converter and cron lists and ranges."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def body_of(source, signature):
    start = source.index(signature)
    return source[start:source.index("\n}\n", start)]


class Phase61ContractTests(unittest.TestCase):
    def test_every_node_the_converter_writes_is_validated(self):
        converter = read("src/n8n_convert.rs")
        probe = body_of(converter, "fn fits(node: &Value) -> bool {")
        self.assertIn('"schema_version": MAX_SCHEMA', probe)
        self.assertIn("validate_manual().is_ok()", probe)
        # Transform steps, triggers, conditions, switches and requests all pass through it.
        for signature in ("fn transform(", "fn webhook(", "fn schedule(", "fn condition(", "fn switch(", "fn http("):
            self.assertRegex(body_of(converter, signature), r"\bfits\b", signature)
        self.assertIn("parse_schedule(&expression).is_ok()", body_of(converter, "fn schedule_expression("))
        # The whole workflow is validated again before it is reported as valid.
        # Since Phase 84 the body is `convert_n8n_with`; `convert_n8n` calls it.
        self.assertIn("convert_n8n_with(source, &Models::default())", body_of(converter, "pub fn convert_n8n("))
        self.assertIn(".validate_manual()", body_of(converter, "pub fn convert_n8n_with("))

    def test_the_converter_copies_no_credential(self):
        converter = read("src/n8n_convert.rs")
        template = body_of(converter, "fn template(&self) -> Option<String> {")
        self.assertIn("!contains_secret_material(&text)", template)
        header = body_of(converter, "fn credential_header(")
        for word in ("authorization", "cookie", "key", "token", "secret", "password"):
            self.assertIn(f'"{word}"', header)
        crypto = body_of(converter, "fn crypto_operation(")
        self.assertIn('binding["key_env"] = json!(HMAC_KEY_ENV);', crypto)
        self.assertNotIn('"secret"', crypto, "the export's HMAC secret is never read")
        self.assertIn('const HMAC_KEY_ENV: &str = "N8N_HMAC_KEY";', converter)

    def test_only_expressions_that_read_one_item_are_translated(self):
        converter = read("src/n8n_convert.rs")
        # Phase 62: the reader also writes functions, list positions and `$now`,
        # and still starts only from the current item or the clock.
        reader = body_of(converter, "fn token(inner: &str) -> Option<Token> {")
        self.assertIn('inner.strip_prefix("$json")', reader)
        self.assertIn('inner.strip_prefix("$now")?', reader)
        self.assertNotIn("$node", reader)
        self.assertNotIn("$(", reader)
        self.assertIn("expression_filters::split(&token.inner())", reader)

    def test_the_converter_is_its_own_module_and_adds_no_dependency(self):
        self.assertIn("pub mod n8n_convert;", read("src/lib.rs"))
        hub = read("src/integrations_hub.rs")
        self.assertIn("pub use crate::n8n_convert::convert_n8n;", hub)
        self.assertNotIn("fn n8n_node(", hub)
        manifest = read("Cargo.toml")
        for crate in ("regex", "chrono", "cron"):
            self.assertIsNone(re.search(rf"^{crate}\s*=", manifest, re.M), crate)
        self.assertIn("it\n//! shares no code with n8n", read("src/n8n_convert.rs"))

    def test_cron_fields_take_lists_and_ranges(self):
        nodes = read("src/workflow_nodes.rs")
        self.assertIn("Set(u64),", nodes)
        parser = body_of(nodes, "fn parse_cron_set(")
        self.assertIn("text.bytes().all(|b| b.is_ascii_digit())", parser)
        self.assertIn("if first > last {", parser)
        self.assertIn("Self::Set(set) => value < 64 && set & (1 << value) != 0,", nodes)

    def test_the_page_says_what_was_converted_and_what_was_kept(self):
        page = read("web/integrations-hub.js")
        for part in ("done.report.converted", "done.report.placeholders", "done.report.dropped.length"):
            self.assertIn(part, page)
        report = body_of(read("src/n8n_convert.rs"), "pub fn convert_n8n_with(")
        for key in ('"converted": mapped.len() - placeholders', '"placeholders": placeholders'):
            self.assertIn(key, report)

    def test_the_smoke_is_in_ci_and_the_documents_say_what_is_there(self):
        self.assertIn("python3 tests/studio_phase61_n8n_convert_smoke.py", read(".github/workflows/phase-0.yml"))
        smoke = read("tests/studio_phase61_n8n_convert_smoke.py")
        self.assertIn('KEY = "sk-" + "n8N9" * 6', smoke)
        self.assertIn("(Phase 61)", read("CHANGELOG.md"))
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        section = guide[guide.index("## Phase 61 what the n8n converter reads, and cron lists and ranges"):]
        for phrase in ("arrives in plan mode", "Nothing shaped like a credential is copied",
                       "has not been checked against exports from every n8n version", "`0 9 * * 1-5`"):
            self.assertIn(phrase, section)
        # No example export of another project is kept in the repository.
        self.assertFalse(list((ROOT / "tests").rglob("*n8n*example*")))


if __name__ == "__main__":
    unittest.main()
