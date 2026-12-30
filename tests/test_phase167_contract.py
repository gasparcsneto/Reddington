"""Phase 167: what a node has under its settings.

The running check is `studio_phase167_node_settings_smoke.py`; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return "".join(text.split())


class Phase167ContractTests(unittest.TestCase):
    def test_a_note_is_checked_where_every_node_is_checked(self):
        model = squash(read("src/model.rs"))
        self.assertIn("crate::workflow_node_notes::validate_node(node,self.schema_version)?;", model)
        self.assertIn('#[serde(default,skip_serializing_if="Option::is_none")]pubnotes:Option<String>,', model)
        self.assertIn('#[serde(default,skip_serializing_if="std::ops::Not::not")]pubnotes_in_flow:bool,', model)
        notes = squash(read("src/workflow_node_notes.rs"))
        self.assertIn("pubconstIR_VERSION:u32=31;", notes)
        self.assertIn("pubconstMAX_NOTE_CHARS:usize=2_000;", notes)
        self.assertIn("ifcontains_secret_material(note){", notes)
        self.assertIn("ifschema_version<IR_VERSION{", notes)

    def test_a_run_does_not_read_the_note(self):
        # Nothing but the document, its check, the converter and one hand-built node in a test names the fields.
        readers = []
        for path in sorted((ROOT / "src").glob("*.rs")):
            text = path.read_text()
            if "notes_in_flow" in text or "node.notes" in text:
                readers.append(path.name)
        self.assertEqual(readers, ["model.rs", "n8n_convert.rs", "workflow_model.rs", "workflow_node_notes.rs"], readers)

    def test_retry_takes_five_attempts_and_five_seconds(self):
        resilience = squash(read("src/workflow_resilience.rs"))
        self.assertIn("pubconstMAX_RETRIES:u32=4;", resilience)
        self.assertIn("pubconstMAX_BACKOFF_MS:i64=5_000;", resilience)
        page = read("web/index.html")
        self.assertIn('<input id="node-max-retries" type="number" min="0" max="4" step="1" inputmode="numeric">', page)
        self.assertIn('<input id="node-backoff-ms" type="number" min="0" max="5000" step="1" inputmode="numeric">', page)

    def test_the_converter_carries_the_settings_and_names_the_rest(self):
        convert = squash(read("src/n8n_convert.rs"))
        self.assertIn('ifsource.get("retryOnFail")==Some(&json!(true)){', convert)
        self.assertIn('lettries=source.get("maxTries").and_then(Value::as_u64).unwrap_or(3);', convert)
        self.assertIn('Some("continueRegularOutput")=>settings.carry_on=true,', convert)
        self.assertIn('_=>settings.carry_on=source.get("continueOnFail")==Some(&json!(true)),', convert)
        self.assertIn("ifcrate::model_providers::contains_secret_material(&clean){", convert)
        self.assertIn('ifnode["disabled"]==json!(true)||node.get("notes").is_some(){returncrate::workflow_disabled::IR_VERSION;}', convert)

    def test_the_studio_has_the_note_inside_the_node_editor(self):
        page = read("web/index.html")
        self.assertIn('<textarea id="node-notes" rows="3" maxlength="2000"', page)
        self.assertIn('<input id="node-notes-in-flow" type="checkbox">', page)
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("node-notes", header)
        editor = read("web/editor.js")
        self.assertIn("function storeNotes() {", editor)
        self.assertIn("  storeNotes()\n  storeResilience()", editor)
        self.assertIn("note.className = 'node-note'", editor)
        handler = editor[editor.index("for (const id of ['node-notes', 'node-notes-in-flow']) {"):]
        self.assertLess(handler.index("storeInspector()"), handler.index("draw()"))

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase167_node_settings_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### What a node has under its settings (Phase 167)", read("CHANGELOG.md"))
        self.assertIn("## Phase 167: what a node has under its settings", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of what a node has under its settings (Phase 167)", read("docs/RELEASE_READINESS.md"))
        matrix = read("docs/PARITY_MATRIX.md")
        # Native settings exist. Conversion still requires explicit review for some settings.
        row = next(line for line in matrix.splitlines() if line.startswith("| Per-node settings: Retry On Fail,"))
        self.assertIn("Always Output Data, Execute Once, notes | Partial |", row)
        for gap in ("Automatic translation of item settings", "error routes expanded into multiple native nodes"):
            self.assertIn(gap, row)

    def test_the_summary_of_the_matrix_is_the_count_of_its_rows(self):
        matrix = read("docs/PARITY_MATRIX.md")
        statuses = ("Has", "Partial", "Missing", "Not planned", "Unverified")
        counted, product = {}, None
        for line in matrix.splitlines():
            if line.startswith("## "):
                product = line[3:].strip()
            cells = [cell.strip() for cell in line.split("|")]
            if product and len(cells) >= 6 and cells[2] in statuses:
                counted.setdefault(product, dict.fromkeys(statuses, 0))[cells[2]] += 1
        summary = {}
        for line in matrix.splitlines():
            cells = [cell.strip() for cell in line.split("|")]
            if len(cells) == 9 and cells[2].isdigit():
                summary[cells[1]] = [int(cell) for cell in cells[2:8]]
        self.assertEqual(set(summary), {"n8n", "Cloudroom", "Hermes Agent", "Total"})
        total = [0] * 6
        for name in ("n8n", "Cloudroom", "Hermes Agent"):
            rows = next(found for heading, found in counted.items() if name.split()[0].lower() in heading.lower())
            line = [sum(rows.values())] + [rows[status] for status in statuses]
            self.assertEqual(summary[name], line, name)
            total = [a + b for a, b in zip(total, line)]
        self.assertEqual(summary["Total"], total)


if __name__ == "__main__":
    unittest.main()
