"""Contract checks for workspace knowledge, schema-15 nodes, and Studio navigation."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseFifteenContractTests(unittest.TestCase):
    def test_studio_exposes_knowledge_base_and_node(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-knowledge-node"', html)
        self.assertIn('data-kind="knowledge"', html)
        self.assertIn('id="knowledge-fields"', html)
        self.assertIn('id="knowledge-panel"', html)
        self.assertIn('id="knowledge-citations-chat"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Open Knowledge Base", editor)
        self.assertIn("Insert Knowledge Node", editor)
        self.assertIn("knowledge-base.js", editor)
        self.assertIn("add-knowledge-node", editor)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("Knowledge", explorer)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("Knowledge", palette)
        knowledge = (ROOT / "web" / "knowledge-base.js").read_text()
        self.assertIn("/api/knowledge/documents", knowledge)
        self.assertIn("/api/knowledge/search", knowledge)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/knowledge-base.js", server)
        api = (ROOT / "src" / "workspace_knowledge_api.rs").read_text()
        self.assertIn("/api/knowledge/documents", api)
        self.assertIn("/api/knowledge/search", api)
        store = (ROOT / "src" / "workspace_knowledge.rs").read_text()
        self.assertIn("knowledge_documents", store)
        self.assertIn("knowledge_chunks", store)
        node = (ROOT / "src" / "workflow_knowledge.rs").read_text()
        self.assertIn("rag-qa-knowledge-compare-arena", node)

    def test_guide_documents_knowledge_base(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Open Knowledge Base", guide)
        self.assertIn("/api/knowledge/search", guide)
        self.assertIn("schema 15", guide.lower())


if __name__ == "__main__":
    unittest.main()
