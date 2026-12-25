"""Contract checks for Phase 36 token streaming and cancellation."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseThirtySixContractTests(unittest.TestCase):
    def test_streaming_routes_and_cancellation_are_wired(self):
        main = (ROOT / "src" / "main.rs").read_text()
        streams = (ROOT / "src" / "token_streams.rs").read_text()
        self.assertIn("mod token_streams;", main)
        self.assertIn("token_streams::routes()", main)
        self.assertIn("dispatch_stream", main)
        self.assertIn("/api/streams/{id}/cancel", streams)
        self.assertIn("/api/runs/{id}/tokens/stream", streams)
        self.assertIn("/api/chat/sessions/{id}/messages/stream", (ROOT / "src" / "studio_chat_api.rs").read_text())
        self.assertIn("/api/arena/run/stream", (ROOT / "src" / "studio_arena_api.rs").read_text())
        model = (ROOT / "src" / "workflow_model.rs").read_text()
        self.assertIn("pub async fn dispatch_stream", model)
        self.assertIn("child.kill()", model)

    def test_helper_streams_without_leaking_secrets(self):
        helper = (ROOT / "integrations" / "openai_chat.py").read_text()
        self.assertIn('completion["stream"] = True', helper)
        self.assertIn("text/event-stream", helper)
        self.assertIn("MAX_STREAM_BYTES", helper)
        self.assertEqual(helper.count("os.environ[env_name]"), 2)
        for line in helper.splitlines():
            if "emit(" in line and "def emit" not in line:
                self.assertNotIn("headers", line)
                self.assertNotIn("environ", line)

    def test_studio_renders_streams_without_new_header_controls(self):
        client = (ROOT / "web" / "token-stream.js").read_text()
        self.assertIn("/tokens/stream", client)
        self.assertIn("/api/streams/", client)
        self.assertIn("/token-stream.js", (ROOT / "src" / "main.rs").read_text())
        self.assertIn("token-stream.js", (ROOT / "web" / "editor.js").read_text())
        self.assertIn("/stream", (ROOT / "web" / "cloudroom-chat.js").read_text())
        self.assertIn("/api/arena/run/stream", (ROOT / "web" / "model-arena.js").read_text())
        html = (ROOT / "web" / "index.html").read_text()
        self.assertNotIn("token-stream", html)

    def test_docs_and_ci_cover_phase_36(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Phase 36", guide)
        self.assertIn("/api/streams/{stream_id}/cancel", guide)
        self.assertIn("schema-26", guide.lower())
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("tests/studio_phase36_api_smoke.py", workflow)
        self.assertIn("web/token-stream.js", workflow)


if __name__ == "__main__":
    unittest.main()
