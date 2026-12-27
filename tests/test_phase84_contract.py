"""Contract checks: n8n AI nodes converted into llm nodes."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase84ContractTests(unittest.TestCase):
    def test_what_is_connected_under_an_ai_node_is_read_with_it(self):
        converter = read("src/n8n_convert.rs")
        self.assertIn('#[path = "n8n_convert_ai.rs"]\nmod ai;', converter)
        body = converter[converter.index("pub fn convert_n8n_with(source: &Value, models: &Models) -> Result<Value> {"):converter.index("#[cfg(test)]")]
        self.assertIn("let attached = ai::Attached::read(source, nodes);", body)
        sub = body.index("if attached.is_sub(original) {")
        own = body.index("None => node(kind, &id, source_node, zone, &mut pending),")
        # A node under an AI node never becomes a step of its own.
        self.assertLess(sub, body.index("let piece = match ai::convert("))
        self.assertLess(body.index("let piece = match ai::convert("), own)
        self.assertIn('"dropped": dropped.difference(&folded).collect::<Vec<_>>(),', body)
        self.assertIn('"attached": folded,', body)
        ai = read("src/n8n_convert_ai.rs")
        self.assertIn('.filter(|(kind, _)| kind.starts_with("ai_"))', ai)
        # A node that also has an ordinary output stays in the flow.
        self.assertIn("if flows {\n                continue;", ai)

    def test_the_llm_node_and_its_provider(self):
        ai = read("src/n8n_convert_ai.rs")
        self.assertIn('pub const PLACE_PROVIDER: &str = "llama-local";', ai)
        self.assertEqual(read("src/model_providers.rs").count('const BUILTIN_ID: &str = "llama-local";'), 1)
        self.assertIn("const MAX_PROMPT: usize = 4_096;", ai)
        self.assertIn("const MAX_PROMPT: usize = 4_096;", read("src/model_providers.rs"))
        self.assertRegex(ai, r'(?s)else\s*\{\s*json!\(\{\s*"id": id,\s*"kind": "llm",\s*"model":\s*\{\s*"provider_id": provider,\s*"prompt": prompt,\s*"output_field": asked.output\s*\}\s*\}\)')
        self.assertIn('"output_field": asked.output, "allowed_tools": ["calculator"]', ai)
        self.assertIn('Some("@n8n/n8n-nodes-langchain.toolCalculator")', ai)
        self.assertIn("if !fits(&node) {", ai)
        self.assertIn("let serves = |model: &str| models.known.iter().find(|(_, served)| served == model);", ai)
        for kind, output in (('"agent" => {', 'output: "output",'), ('"chainLlm" => {', 'asked.output = "text";'),
                             ('"openAi" => {', 'asked.output = "content";')):
            self.assertIn(kind, ai)
            self.assertIn(output, ai)
        # The text is read by the converter's own reader, which refuses key material.
        self.assertIn("match read_expression(value?) {", ai)
        self.assertIn("&& !contains_secret_material(name)", ai)
        self.assertIn('(None, _) if kind == "chainLlm" && version < 1.05 => "{{input.input}}".to_owned(),', ai)

    def test_the_api_and_the_form_offer_a_provider(self):
        api = read("src/integrations_hub_api.rs")
        self.assertIn('let chosen = text(&body, "model_provider_id").map(str::to_owned);', api)
        self.assertIn('"model_provider_id names a model provider that does not exist"', api)
        self.assertIn(".filter(|provider| provider.enabled)", api)
        self.assertIn("hub::convert_n8n_with(source, &models)?", api)
        hub = read("web/integrations-hub.js")
        self.assertIn("'data-n8n-provider': 'true'", hub)
        self.assertIn("const asked = provider.value ? { model_provider_id: provider.value } : {}", hub)
        self.assertIn("[source, provider, convert(false), convert(true), report])", hub)

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase84_n8n_ai_nodes_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 84)", read("CHANGELOG.md"))
        self.assertIn("## Phase 84", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of converted n8n AI nodes (Phase 84)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("src/n8n_convert_ai.rs", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
