"""Contract checks for the transform node's schema-28 operations."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
OPERATIONS = ("date_now", "date_format", "date_add", "date_diff", "date_extract", "date_round", "hash", "encode",
              "uuid", "merge_lists", "compare_lists")


def read(path):
    return (ROOT / path).read_text()


class Phase59ContractTests(unittest.TestCase):
    def test_the_operations_need_schema_28_and_the_runtime_reads_it(self):
        transform = read("src/workflow_transform.rs")
        self.assertIn("pub const VALUE_VERSION: u32 = 28;", transform)
        self.assertIn("pub const LIST_VERSION: u32 = 27;", transform)
        self.assertIn("_ => VALUE_VERSION,", transform)
        for operation in OPERATIONS:
            self.assertIn(f'=> "{operation}",', transform)
        newest = re.search(r"pub const MAX_SCHEMA: u32 = (\d+);", read("src/model.rs"))
        self.assertGreaterEqual(int(newest.group(1)), 28)
        self.assertIn("transform operation {} requires workflow schema_version {needed}", read("src/model.rs"))

    def test_a_keyed_hash_holds_the_name_of_a_variable_only(self):
        transform = read("src/workflow_transform.rs")
        binding = transform[transform.index("pub struct TransformBinding"):]
        binding = binding[:binding.index("\n}\n")]
        self.assertIn("pub key_env: Option<String>,", binding)
        # No field takes the key itself, and an unknown field is refused.
        for field in ("pub key:", "pub secret:", "pub hmac_key:", "pub password:"):
            self.assertNotIn(field, binding)
        head = transform[:transform.index("pub struct TransformBinding")]
        self.assertIn("deny_unknown_fields", head[head.rindex("#[derive("):])
        self.assertIn("crate::model_providers::valid_env_name(key)", transform)
        self.assertIn("std::env::var(name).ok().filter(|key| !key.is_empty())", transform)

    def test_the_new_modules_bring_no_dependency(self):
        manifest = read("Cargo.toml")
        for crate in ("chrono", "time =", "uuid", "base64", "hmac", "md5", "sha1", "rand"):
            self.assertNotIn(f"\n{crate}", manifest)
        library = read("src/lib.rs")
        self.assertIn("pub mod datetime;", library)
        self.assertIn("pub mod transform_codec;", library)
        self.assertIn("/dev/urandom", read("src/transform_codec.rs"))
        # Fixed offsets only: nothing reads a zone database.
        self.assertNotIn("zoneinfo", read("src/datetime.rs"))

    def test_the_node_editor_offers_each_operation_and_raises_the_schema(self):
        page = read("web/index.html")
        section = page[page.index('<section id="transform-fields"'):]
        section = section[:section.index("</section>")]
        for group in ('<optgroup label="Two lists">', '<optgroup label="Dates">', '<optgroup label="Hash and encode">'):
            self.assertIn(group, section)
        for operation in OPERATIONS:
            self.assertIn(f'<option value="{operation}">', section)
        for field in ("transform-value-path", "transform-other-path", "transform-mode", "transform-amount",
                      "transform-unit", "transform-part", "transform-rounding", "transform-format",
                      "transform-utc-offset", "transform-algorithm", "transform-encoding", "transform-key-env",
                      "transform-codec"):
            self.assertRegex(section, rf'<label for="{field}" data-transform-ops="[a-z_ ]+"')
        self.assertIn("Never the key itself", section)
        editor = read("web/editor.js")
        self.assertIn("VALUE_OPERATIONS.has(operation) ? 28 : LIST_OPERATIONS.has(operation) ? 27 : 14", editor)
        for operation in OPERATIONS:
            self.assertIn(f"'{operation}'", editor)
        # The header of the redesign is not where these fields went.
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("transform-", header)

    def test_the_smoke_is_in_ci_and_keeps_no_key_literal(self):
        self.assertIn("python3 tests/studio_phase59_dates_hash_lists_smoke.py", read(".github/workflows/phase-0.yml"))
        smoke = read("tests/studio_phase59_dates_hash_lists_smoke.py")
        self.assertIn('KEY_VALUE = "phase59-" + "k9Z" * 9', smoke)
        self.assertIn("assert KEY_VALUE not in everything", smoke)

    def test_the_documents_say_what_is_and_is_not_there(self):
        changelog = read("CHANGELOG.md")
        self.assertRegex(changelog, r"Workflows use schema-\d+ \(28 Studio node kinds\)")
        self.assertIn("(Phase 59)", changelog)
        self.assertIn("No MD5 or SHA-1", changelog)
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        section = guide[guide.index("## Phase 59 dates, hashes, encodings and two lists"):]
        for phrase in ("Date steps use no time zone database", "NAME of an environment variable", "no SQL mode",
                       "more than 10,000 rows"):
            self.assertIn(phrase, section)
        matrix = read("docs/PARITY_MATRIX.md")
        self.assertIn("`compare_lists`", matrix)
        self.assertIn("`merge_lists`", matrix)


if __name__ == "__main__":
    unittest.main()
