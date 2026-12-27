"""Contract checks for schema-26 data tables, data_table nodes, and canvas groups."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseTwentyNineContractTests(unittest.TestCase):
    def test_studio_exposes_data_tables_and_groups(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-data-table-node"', html)
        self.assertIn('data-kind="data_table"', html)
        self.assertIn('id="data-table-fields"', html)
        self.assertIn("Preview Table Action", html)
        self.assertIn('id="add-group-frame"', html)
        self.assertIn('id="groups"', html)
        self.assertIn('id="tables-manager-drawer"', html)
        self.assertIn("Export CSV", (ROOT / "web" / "tables-manager.js").read_text())
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Open Data Tables", editor)
        self.assertIn("Add Canvas Group Frame", editor)
        self.assertIn("data-table-studio.js", editor)
        self.assertIn("canvas-groups.js", editor)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("Data Table", palette)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/data-table-studio.js", server)
        self.assertIn("/tables-manager.js", server)
        self.assertIn("/canvas-groups.js", server)
        tables = (ROOT / "src" / "workspace_tables.rs").read_text()
        self.assertIn("workspace_tables", tables)
        self.assertIn("workspace_table_rows", tables)
        self.assertIn(
            "/api/nodes/data_table/test",
            (ROOT / "src" / "workflow_data_table_api.rs").read_text(),
        )
        self.assertIn("web-research-data-table-crm", (ROOT / "src" / "workflow_data_table.rs").read_text())

    def test_guide_documents_data_tables_and_groups(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Data Table", guide)
        self.assertIn("schema 26", guide.lower())
        self.assertIn("Web Research → Data Table CRM", guide)
        self.assertIn("Preview Table Action", guide)
        self.assertIn("/api/nodes/data_table/test", guide)
        self.assertIn("Open Data Tables", guide)
        self.assertIn("Add Canvas Group Frame", guide)
        self.assertIn("tabela", guide)
        self.assertIn("banco de dados", guide)


if __name__ == "__main__":
    unittest.main()
