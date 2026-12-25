"""Contract checks for Phase 32 Cloudroom threads and credential profiles."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseThirtyTwoContractTests(unittest.TestCase):
    def test_studio_exposes_threads_and_credentials(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="cloudroom-threads"', html)
        self.assertIn("+ New Thread", html)
        self.assertIn('id="cloudroom-mode"', html)
        self.assertIn("Export MD", html)
        self.assertIn('id="http-credential-profile"', html)
        self.assertIn('id="web-extract-credential-profile"', html)
        self.assertIn('id="notify-credential-profile"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("cloudroom-chat.js", editor)
        self.assertIn("credential-profiles.js", editor)
        self.assertIn("Open Cloudroom Threads", editor)
        self.assertIn("Open Credentials", editor)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("Credentials", explorer)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/cloudroom-chat.js", server)
        self.assertIn("/credential-profiles.js", server)
        self.assertIn("/api/chat/sessions", (ROOT / "src" / "studio_chat_api.rs").read_text())
        self.assertIn("/api/credentials", (ROOT / "src" / "credential_profiles_api.rs").read_text())
        self.assertIn("chat_sessions", (ROOT / "src" / "credential_profiles.rs").read_text())
        self.assertIn("credential_profiles", (ROOT / "src" / "credential_profiles.rs").read_text())

    def test_docs_keep_schema_26_and_secret_hygiene(self):
        readme = (ROOT / "README.md").read_text()
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("schema-26", guide.lower() + readme.lower())
        self.assertIn("/api/chat/sessions", guide)
        self.assertIn("/api/credentials", guide)
        self.assertIn("api_key_env", readme)
        self.assertNotIn("sk-", readme)


if __name__ == "__main__":
    unittest.main()
