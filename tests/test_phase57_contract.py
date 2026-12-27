"""Contract checks for the transform node's list operations and schema 27."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
LIST_OPERATIONS = ("sort", "limit", "dedupe", "summarize", "split_out")


def read(path):
    return (ROOT / path).read_text()


class Phase57ContractTests(unittest.TestCase):
    def test_one_constant_names_the_newest_schema(self):
        model = read("src/model.rs")
        newest = re.search(r"pub const MAX_SCHEMA: u32 = (\d+);", model)
        self.assertIsNotNone(newest)
        self.assertGreaterEqual(int(newest.group(1)), 27)
        # No range of versions is closed by a literal any more: a new schema is one edit.
        for name in ("model.rs", "sqlite.rs", "studio_system.rs"):
            self.assertIsNone(re.search(r"\.\.=2[0-9]\b", read(f"src/{name}")), name)
        self.assertIn("3..=crate::model::MAX_SCHEMA", read("src/sqlite.rs"))
        self.assertIn("pub const WORKFLOW_SCHEMA: u32 = crate::model::MAX_SCHEMA;", read("src/studio_system.rs"))

    def test_a_list_operation_is_refused_below_its_schema(self):
        transform = read("src/workflow_transform.rs")
        self.assertIn("pub const LIST_VERSION: u32 = 27;", transform)
        gate = transform[transform.index("pub fn min_schema(self) -> u32"):]
        gate = gate[:gate.index("\n    }\n")]
        for variant in ("Sort", "Limit", "Dedupe", "Summarize", "SplitOut"):
            self.assertIn(f"Self::{variant}", gate)
        model = read("src/model.rs")
        arm = model[model.index("(NodeKind::Transform, None, None, None, None, None) if expected_version >= 14"):]
        arm = arm[:arm.index("\n            }\n")]
        self.assertIn("binding.operation.min_schema()", arm)
        self.assertIn("requires workflow schema_version {needed}", arm)

    def test_the_runtime_is_rust_and_adds_no_table(self):
        transform = read("src/workflow_transform.rs")
        self.assertNotIn("Command::new", transform)
        self.assertNotIn("python", transform.lower())
        self.assertIn("SCHEMA_VERSION: i64 = crate::compute_rental::RECONCILIATION_SCHEMA_VERSION", read("src/sqlite.rs"))

    def test_the_scope_is_stripped_by_value(self):
        transform = read("src/workflow_transform.rs")
        strip = transform[transform.index("fn strip_expression_scope("):]
        strip = strip[:strip.index("\n}\n")]
        self.assertIn("output.get(key) == scoped.get(key)", strip)
        self.assertIn('output.remove("$node")', strip)

    def test_the_node_editor_offers_the_operations_inside_the_node(self):
        page = read("web/index.html")
        select = page[page.index('<select id="transform-operation">'):]
        select = select[:select.index("</select>")]
        for operation in ("pick", "rename", "template", "filter_array", "merge", *LIST_OPERATIONS):
            self.assertIn(f'<option value="{operation}">', select)
        for field in ("transform-order", "transform-count", "transform-from", "transform-group-by",
                      "transform-aggregations"):
            self.assertIn(f'id="{field}"', page)
        # Nothing was added to the header.
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("transform", header)
        editor = read("web/editor.js")
        self.assertIn("const LIST_OPERATIONS = new Set(['sort', 'limit', 'dedupe', 'summarize', 'split_out'])", editor)
        self.assertIn("LIST_OPERATIONS.has(operation) ? 27 : 14", editor)
        self.assertIn("function showTransformFields(operation)", editor)
        self.assertIn("#transform-fields label[hidden]", read("web/style.css"))

    def test_the_generator_can_write_schema_27(self):
        generate = read("src/workflow_generate.rs")
        body = generate[generate.index("fn generated_schema("):]
        body = body[:body.index("\n}\n")]
        self.assertIn("crate::workflow_transform::LIST_VERSION", body)

    def test_ci_and_docs(self):
        self.assertIn("python3 tests/studio_phase57_list_operations_smoke.py", read(".github/workflows/phase-0.yml"))
        changelog = read("CHANGELOG.md")
        self.assertIn("(Phase 57)", changelog)
        self.assertRegex(changelog, r"Workflows use schema-\d+ \(28 Studio node kinds\)")
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        self.assertIn("## Phase 57 list operations on the transform node", guide)
        section = guide[guide.index("## Phase 57 list operations on the transform node"):]
        for operation in LIST_OPERATIONS:
            self.assertIn(f"`{operation}`", section)
        self.assertIn("64 KiB", section)
        matrix = read("docs/PARITY_MATRIX.md")
        row = next(line for line in matrix.splitlines() if line.startswith("| Data transformation nodes"))
        self.assertIn("| Partial |", row)
        self.assertIn("Phase 57", row)


if __name__ == "__main__":
    unittest.main()
