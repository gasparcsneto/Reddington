"""Contract checks: an n8n Merge node converted into a join."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase81ContractTests(unittest.TestCase):
    def test_a_merge_is_a_join_settled_after_the_wiring(self):
        converter = read("src/n8n_convert.rs")
        self.assertIn('json!({ "id": id, "kind": "join", "inputs": [join_port(0), join_port(1)] })', converter)
        self.assertIn("const MAX_JOIN_INPUTS: usize = 8;", converter)
        body = converter[converter.index("pub fn convert_n8n(source: &Value) -> Result<Value> {"):converter.index("#[cfg(test)]")]
        # Joins are settled once every connection is in, and before a node
        # without a parent is hung off the root.
        wiring = body.index("// Reddington steps have one predecessor: keep the first edge into each node.")
        settle = body.index("settle_joins(&mut converted, &mut edges, &mut pending)")
        root = body.index("// One trigger root: anything else without a parent hangs off it.")
        self.assertLess(wiring, settle)
        self.assertLess(settle, root)
        self.assertIn('"to_port": join_port(input)', body)
        self.assertIn("!join_inputs.insert((to_id.clone(), input))", body)

    def test_what_a_join_cannot_take(self):
        converter = read("src/n8n_convert.rs")
        settle = converter[converter.index("fn settle_joins("):]
        settle = settle[:settle.index("\n}\n")]
        self.assertIn("leads_to(edges, &id, edge[\"from\"].as_str().unwrap_or_default())", settle)
        self.assertIn("if ports.len() >= 2 {", settle)
        self.assertIn('json!({ "id": id, "kind": "set", "fields": { "converted_from": "merge" } })', settle)
        self.assertIn('edge["to_port"] = json!("main");', settle)
        # The input number of a connection is read from the export.
        self.assertIn('target.get("index").and_then(Value::as_u64).unwrap_or(0)', converter)

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase81_merge_join_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 81)", read("CHANGELOG.md"))
        self.assertIn("## Phase 81", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the converted Merge node (Phase 81)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
