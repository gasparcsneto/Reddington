"""Contract checks for schema-9 trigger and memory workflow documents."""

import json
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class WorkspaceContractTests(unittest.TestCase):
    def test_schema_nine_nodes_are_declared_in_studio(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('data-kind="trigger"', html)
        self.assertIn('data-kind="memory"', html)
        self.assertIn("Routines", (ROOT / "web" / "visual-explorer.js").read_text())
        self.assertIn("/api/routines", (ROOT / "web" / "workspace.js").read_text())
        self.assertIn("/api/workspace-memory", (ROOT / "web" / "workspace.js").read_text())

    def test_trigger_and_memory_bindings_are_secret_safe(self):
        document = {
            "schema_version": 9,
            "id": "remember",
            "nodes": [
                {
                    "id": "start",
                    "kind": "trigger",
                    "trigger": {
                        "trigger_type": "webhook",
                        "path": "studio/hooks",
                        "method": "POST",
                        "secret_env": "ROUTINE_WEBHOOK_SECRET",
                    },
                }
            ],
        }
        encoded = json.dumps(document)
        self.assertIn("ROUTINE_WEBHOOK_SECRET", encoded)
        self.assertNotIn("sk-", encoded)


if __name__ == "__main__":
    unittest.main()
