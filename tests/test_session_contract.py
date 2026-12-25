"""Contract checks for schema-10 checkpoint nodes and Side Chat Studio surfaces."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class SessionContractTests(unittest.TestCase):
    def test_schema_ten_checkpoint_and_side_chat_are_declared_in_studio(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('data-kind="checkpoint"', html)
        self.assertIn("Side Chat", html)
        self.assertIn("Checkpoints", (ROOT / "web" / "visual-explorer.js").read_text())
        self.assertIn("/api/checkpoints", (ROOT / "web" / "checkpoints.js").read_text())
        self.assertIn("/api/side-chat/threads", (ROOT / "web" / "side-chat.js").read_text())

    def test_teleport_export_keeps_env_references_only(self):
        source = (ROOT / "src" / "session_checkpoints.rs").read_text()
        self.assertIn("api_key_env", source)
        self.assertIn("reddington.teleport", source)
        self.assertNotIn("std::env::var", source)
