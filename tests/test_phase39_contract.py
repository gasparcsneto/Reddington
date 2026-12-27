"""Contract checks for the integrations hub."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase39ContractTests(unittest.TestCase):
    def test_hub_routes_exist(self):
        api = (ROOT / "src" / "integrations_hub_api.rs").read_text()
        for route in ("/api/integrations/mcp-catalog", "/api/integrations/mcp-catalog/{id}/install",
                      "/api/integrations/import-spec", "/api/integrations/credential-templates",
                      "/api/integrations/oauth", "/api/integrations/oauth/callback",
                      "/api/integrations/plugins", "/api/integrations/plugins/validate",
                      "/api/integrations/n8n/convert", "/api/integrations/actions"):
            self.assertIn(f'"{route}"', api)
        self.assertIn("integrations_hub_api::routes()", (ROOT / "src" / "main.rs").read_text())

    def test_oauth_tokens_stay_out_of_storage(self):
        hub = (ROOT / "src" / "integrations_hub.rs").read_text()
        self.assertIn("SCHEMA_VERSION: i64 = 55", hub)
        table = hub[hub.index("CREATE TABLE IF NOT EXISTS oauth_connections"):]
        table = table[:table.index(");")]
        self.assertIn("client_id_env", table)
        self.assertIn("client_secret_env", table)
        for column in ("access_token", "refresh_token ", "client_secret TEXT"):
            self.assertNotIn(column, table)
        oauth = (ROOT / "src" / "oauth_connections.rs").read_text()
        self.assertIn("code_challenge_method=S256", oauth)
        self.assertIn(".env_clear()", oauth)
        helper = (ROOT / "integrations" / "oauth_token.py").read_text()
        self.assertNotIn("print(", helper)
        # The helper never opens a file (urlopen is the only "open").
        self.assertNotRegex(helper, r"(?<!url)open\(")

    def test_plugins_are_declarative_and_wasm_is_refused(self):
        hub = (ROOT / "src" / "integrations_hub.rs").read_text()
        self.assertIn("WASM adapters are not supported by this build", hub)
        self.assertIn("contains secret material", hub)
        # The n8n converter moved to its own module (Phase 61); what it writes still arrives in plan mode.
        self.assertIn("pub use crate::n8n_convert::convert_n8n;", hub)
        converter = (ROOT / "src" / "n8n_convert.rs").read_text()
        # Since Phase 84 the body is `convert_n8n_with`, which `convert_n8n` calls.
        start = converter.index("pub fn convert_n8n_with(")
        self.assertIn('"permission_mode": "plan"', converter[start:converter.index("\n}\n", start)])

    def test_studio_docs_and_ci_cover_phase_39(self):
        self.assertIn("integrationsHub", (ROOT / "web" / "editor.js").read_text())
        self.assertIn("id: 'integrations'", (ROOT / "web" / "visual-explorer.js").read_text())
        self.assertIn('data-palette-category="integrations"', (ROOT / "web" / "index.html").read_text())
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Phase 39 integrations hub", guide)
        self.assertIn("in server memory only", guide)
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("tests/studio_phase39_integrations_hub_smoke.py", workflow)
        self.assertIn("web/integrations-hub.js", workflow)


if __name__ == "__main__":
    unittest.main()
