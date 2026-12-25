"""Contract checks for schema-17 routers and workspace portable bundles."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseNineteenContractTests(unittest.TestCase):
    def test_studio_exposes_router_and_bundle_controls(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-router-node"', html)
        self.assertIn('data-kind="router"', html)
        self.assertIn('id="router-fields"', html)
        self.assertIn('id="export-bundle"', html)
        self.assertIn('id="import-bundle"', html)
        self.assertIn('id="workspace-bundle-dialog"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Insert Router Node", editor)
        self.assertIn("Export Bundle", editor)
        self.assertIn("Import Bundle", editor)
        self.assertIn("router-studio.js", editor)
        self.assertIn("workspace-bundle.js", editor)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("Router", palette)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/router-studio.js", server)
        self.assertIn("/workspace-bundle.js", server)
        node = (ROOT / "src" / "workflow_router.rs").read_text()
        self.assertIn("smart-standard-abliterated-fallback-router", node)
        self.assertIn("fallback_on_refusal", node)
        bundle = (ROOT / "src" / "workspace_bundle.rs").read_text()
        self.assertIn("bundle_version", bundle)
        self.assertIn("api_key_env", bundle)

    def test_guide_documents_router_and_bundles(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Insert Router Node", guide)
        self.assertIn("schema 17", guide.lower())
        self.assertIn("fallback_chain", guide)
        self.assertIn("content_route", guide)
        self.assertIn("local_first", guide)
        self.assertIn("Smart Standard→Abliterated Fallback Router", guide)
        self.assertIn("/api/workspaces/{id}/bundle", guide)
        self.assertIn(".reddington.json", guide)


if __name__ == "__main__":
    unittest.main()
