"""Contract checks for real subworkflow child runs and real MCP tool calls."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase37ContractTests(unittest.TestCase):
    def test_subworkflows_are_real_child_runs(self):
        source = (ROOT / "src" / "workflow_subworkflow.rs").read_text()
        self.assertNotIn("subworkflow local reply", source)
        self.assertNotIn("execute_pure_graph", source)
        self.assertIn("workflow_subworkflow_children", source)
        self.assertIn("SCHEMA_VERSION: i64 = 53", source)
        self.assertIn("crate::sqlite::enqueue_child(", source)
        self.assertIn("fn cancel_children", source)
        sqlite = (ROOT / "src" / "sqlite.rs").read_text()
        self.assertIn("self.resume_subworkflows(now)?", sqlite)
        self.assertEqual(sqlite.count("crate::workflow_subworkflow::cancel_children("), 2)

    def test_mcp_tool_calls_the_server_without_leaking_secrets(self):
        rust = (ROOT / "src" / "workflow_mcp_tool.rs").read_text()
        self.assertIn(".env_clear()", rust)
        self.assertIn('STDIO_ENV: &str = "REDDINGTON_MCP_STDIO"', rust)
        self.assertIn("redact_value(&body)", rust)
        helper = (ROOT / "integrations" / "mcp_call.py").read_text()
        for needle in ('"tools/call"', '"tools/list"', '"initialize"', "notifications/initialized", "Mcp-Session-Id"):
            self.assertIn(needle, helper)
        self.assertNotIn("shell=True", helper)
        main = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("reddington::workflow_mcp_tool::dispatch(&call)", main)
        self.assertIn('"/api/mcp-connectors/{id}/tools"', (ROOT / "src" / "mcp_connectors_api.rs").read_text())

    def test_editor_docs_and_ci_cover_phase_37(self):
        html = (ROOT / "web" / "index.html").read_text()
        for element in ("mcp-tool-arguments", "mcp-tool-discover", "mcp-tool-timeout", "mcp-tool-fail"):
            self.assertIn(f'id="{element}"', html)
        self.assertIn("discoverMcpTools", (ROOT / "web" / "editor.js").read_text())
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Phase 37 real subworkflows and MCP tool calls", guide)
        self.assertIn("REDDINGTON_MCP_STDIO=1", guide)
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("tests/studio_phase37_subworkflow_mcp_smoke.py", workflow)


if __name__ == "__main__":
    unittest.main()
