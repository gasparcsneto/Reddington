"""Contract checks for Phase 35 headless CLI and the clean N8N-style Studio shell."""

import json
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseThirtyFiveContractTests(unittest.TestCase):
    def test_cli_is_wired_and_never_takes_secrets(self):
        main = (ROOT / "src" / "main.rs").read_text()
        cli = (ROOT / "src" / "run_cli.rs").read_text()
        self.assertIn("mod run_cli;", main)
        self.assertIn('command == "run"', main)
        self.assertIn('command == "worker"', main)
        for flag in ("--workflow", "--input", "--input-file", "--workspace", "--revision", "--timeout"):
            self.assertIn(f'"{flag}"', cli)
        for forbidden in ("--api-key", "--token", "--password", "api_key\""):
            self.assertNotIn(forbidden, cli.split("#[cfg(test)]")[0])
        self.assertIn("EXIT_WAITING_HUMAN: i32 = 3", cli)
        self.assertIn("EXIT_USAGE: i32 = 64", cli)

    def test_fixture_covers_recent_nodes_on_schema_26(self):
        bundle = json.loads((ROOT / "tests" / "fixtures" / "workflow-headless-pipeline.json").read_text())
        workflow = bundle["workflow"]
        self.assertEqual(workflow["schema_version"], 26)
        kinds = {node["kind"] for node in workflow["nodes"]}
        self.assertLessEqual({"guardrail", "web_extract", "cache", "data_table", "notify"}, kinds)
        self.assertNotIn("sk-", json.dumps(bundle))

    def test_studio_exposes_copy_cli_and_docs(self):
        html = (ROOT / "web" / "index.html").read_text()
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn('id="copy-cli-command"', html)
        self.assertIn("reddington run --workflow", editor)
        self.assertIn("Copy Headless CLI Command", editor)
        readme = (ROOT / "README.md").read_text()
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("reddington run", readme)
        self.assertIn("Phase 35", guide)
        self.assertIn("schema-26", guide.lower())
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("tests/studio_phase35_cli_smoke.py", workflow)

    def test_studio_exposes_clean_n8n_shell(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn("What happens next?", html)
        self.assertIn('id="node-drawer"', html)
        self.assertIn('id="studio-rail"', html)
        self.assertIn('id="node-editor-modal"', html)
        self.assertIn("Back to canvas", html)
        self.assertIn("Execute workflow", html)
        self.assertIn('id="canvas-logs-bar"', html)
        self.assertIn('id="header-overflow-menu"', html)
        self.assertIn('class="masthead n8n-header"', html)
        self.assertIn('id="node-palette-search"', html)
        self.assertIn('id="save"', html)
        self.assertIn('id="run"', html)
        self.assertIn('id="copy-cli-command"', html)
        self.assertIn('id="agent-step-trace-inspector"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("n8n-shell.js", editor)
        css = (ROOT / "web" / "n8n-shell.css").read_text()
        self.assertIn("--n8n-coral", css)
        self.assertIn(".studio-rail", css)
        shell = (ROOT / "web" / "n8n-shell.js").read_text()
        self.assertIn("What happens next?", html)
        self.assertIn("/api/expressions/preview", shell)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/n8n-shell.js", server)
        self.assertIn("/n8n-shell.css", server)
        self.assertEqual(
            (ROOT / "src" / "studio_system.rs").read_text().split("STUDIO_PHASE: u32 = ")[1][:2],
            "35",
        )

    def test_docs_keep_schema_26_and_secret_hygiene(self):
        readme = (ROOT / "README.md").read_text()
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("schema-26", guide.lower() + readme.lower())
        self.assertIn("Phase 35", guide)
        self.assertIn("What happens next?", guide)
        self.assertIn("reddington run", guide)
        self.assertNotIn("sk-", readme)


if __name__ == "__main__":
    unittest.main()
