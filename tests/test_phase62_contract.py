"""Contract checks for functions in template tokens."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def body_of(source, signature):
    start = source.index(signature)
    return source[start:source.index("\n}\n", start)]


class Phase62ContractTests(unittest.TestCase):
    def test_functions_are_plain_bounded_code(self):
        functions = read("src/expression_filters.rs")
        code = functions[:functions.index("#[cfg(test)]")]
        for limit in ("pub const MAX_CALLS: usize = 8;", "const MAX_ARGS: usize = 3;",
                      "const MAX_TEXT: usize = 16 * 1024;", "const MAX_ITEMS: usize = 1_000;"):
            self.assertIn(limit, code)
        # Nothing here runs a program, reads a file, the environment or the network.
        for forbidden in ("std::process", "std::fs", "std::env", "std::net", "Command::", "eval(", "unsafe"):
            self.assertNotIn(forbidden, code, forbidden)
        apply = body_of(code, "pub fn apply_with(")
        self.assertIn("calls.len() > MAX_CALLS || holds_secret(&value)", apply)
        self.assertIn("float_of(&number)?", apply)
        self.assertIn("Argument::NumericInput(path) if binary_arithmetic(&current.name)", apply)
        # Whole-number arithmetic is checked, never wrapped.
        arithmetic = body_of(code, "fn arithmetic(")
        for checked in ("checked_add", "checked_sub", "checked_mul", "checked_rem_euclid", "checked_div"):
            self.assertIn(checked, arithmetic)
        self.assertNotIn("wrapping_", code)

    def test_the_catalog_lists_every_function_once(self):
        functions = read("src/expression_filters.rs")
        code = functions[:functions.index("#[cfg(test)]")]
        listed = re.findall(r'Described \{\s+name: "([a-z_]+)"', code)
        # Phase 83 added date_in, Phase 128 added if_equal, Phase 191-R adds three booleans.
        self.assertEqual(len(listed), 38)
        self.assertEqual(len(set(listed)), 38)
        self.assertIn("pub const CATALOG: [Described; 38]", code)
        dispatch = body_of(code, "fn call(value: Value, name: &str, args: &[Value]) -> Option<Value> {")
        for name in listed:
            self.assertIn(f'"{name}"', dispatch, name)

    def test_the_renderer_leaves_what_it_cannot_work_out(self):
        renderer = read("src/workspace_vars.rs")
        resolve = body_of(renderer, "pub fn resolve_token(")
        self.assertIn('with_functions(raw, vars, input).unwrap_or_else(|| format!("{{{{{raw}}}}}"))', resolve)
        guarded = body_of(renderer, "fn with_functions(")
        self.assertIn("names_a_value(head)", guarded)
        self.assertIn("is_some_and(looks_like_secret_key)", guarded)
        resolved = body_of(renderer, "pub fn token_is_resolved(")
        self.assertIn("with_functions(raw, vars, input).is_some()", resolved)
        # The other places that read tokens leave a token with functions to the renderer.
        self.assertIn("let own = !raw.contains('|')", read("src/workflow_loop.rs"))
        self.assertIn('.filter(|_| !raw.contains(\'|\'))', read("src/workflow_cache.rs"))
        self.assertIn("after[..end].split('|').next()", read("src/workflow_preflight.rs"))

    def test_the_picker_offers_the_functions_and_sits_above_the_node_editor(self):
        picker = read("web/expression-picker.js")
        self.assertIn("/api/expressions/functions", picker)
        self.assertIn("function applyFunction(field, usage) {", picker)
        self.assertIn("button.dataset.expressionFunction = item.name", picker)
        self.assertNotIn("innerHTML = `", picker)
        self.assertIn('.route("/api/expressions/functions", get(functions))', read("src/studio_expressions_api.rs"))
        layer = re.search(r"\.expression-picker \{[^}]*z-index: (\d+);", read("web/style.css"))
        editor = re.search(r"\.inspector\.node-editor-modal \{[^}]*z-index: (\d+);", read("web/n8n-shell.css"))
        self.assertGreater(int(layer.group(1)), int(editor.group(1)))

    def test_the_converter_writes_only_functions_the_runtime_has(self):
        converter = read("src/n8n_convert.rs")
        method = body_of(converter, "fn method(name: &str, args: &[String], clock: bool) -> Option<Option<String>> {")
        functions = read("src/expression_filters.rs")
        for written in re.findall(r'=> "([a-z_]+)(?::[^"]*)?"\.into\(\)', method) + re.findall(r'format!\("([a-z_]+):', method):
            self.assertIn(f'name: "{written}"', functions, written)
        self.assertIn("CLOCK_NOTE", body_of(converter, "fn node(\n    kind: &str,\n    id: &str,\n    source: &Value,\n    zone: Option<&str>,\n    pending: &mut Vec<Value>,\n) -> Option<Piece> {"))

    def test_no_dependency_schema_or_migration_was_added(self):
        manifest = read("Cargo.toml")
        for crate in ("regex", "chrono", "liquid", "tera", "handlebars", "minijinja"):
            self.assertIsNone(re.search(rf"^{crate}\s*=", manifest, re.M), crate)
        # Phase 62 added no schema: 29 was the highest until webhook options (Phase 76) took 30
        # and deactivated nodes (Phase 77) took 31. Each later schema has a constant of its own.
        newest = int(re.search(r"pub const MAX_SCHEMA: u32 = (\d+);", read("src/model.rs")).group(1))
        self.assertGreaterEqual(newest, 31)
        self.assertIn("pub const IR_VERSION: u32 = 31;", read("src/workflow_disabled.rs"))
        self.assertIn("pub const FLOW_VERSION: u32 = 29;", read("src/workflow_transform.rs"))
        self.assertIn("pub const IR_VERSION: u32 = 30;", read("src/webhook_options.rs"))
        self.assertIn("pub mod expression_filters;", read("src/lib.rs"))

    def test_the_smoke_is_in_ci_and_the_documents_say_what_is_there(self):
        self.assertIn("python3 tests/studio_phase62_expression_functions_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn('KEY = "sk-" + "f6G2" * 6', read("tests/studio_phase62_expression_functions_smoke.py"))
        self.assertIn("(Phase 62)", read("CHANGELOG.md"))
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        section = guide[guide.index("## Phase 62 functions in templates"):]
        for phrase in ("`{{input.name | trim | upper}}`", "is left in the text as it was written",
                       "`{{$now}}`", "counted from 0"):
            self.assertIn(phrase, section)


if __name__ == "__main__":
    unittest.main()
