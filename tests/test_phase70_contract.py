"""Contract checks: a side chat a model answers, and MCP presets that can start."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase70ContractTests(unittest.TestCase):
    def test_the_side_chat_writes_no_answer_of_its_own(self):
        chat = read("src/side_chat.rs")
        self.assertNotIn("fn isolated_reply", chat)
        self.assertNotIn("without changing the main run.", chat)
        post = chat[chat.index("pub fn post_side_chat_message("):chat.index("pub fn promote_side_chat(")]
        self.assertIn("reply: &str,", post)
        self.assertIn("crate::workflow_resilience::redact_reply(reply, MAX_REPLY)", post)
        self.assertIn("no model provider can answer the side chat", chat)

    def test_the_model_is_asked_outside_the_store_lock(self):
        api = read("src/session_api.rs")
        handler = api[api.index("async fn post_message("):api.index("async fn promote_thread(")]
        prepare = handler.index("store.prepare_side_chat_reply(")
        ask = handler.index("reddington::workflow_model::dispatch(")
        store = handler.index("store.post_side_chat_message(")
        self.assertLess(prepare, ask)
        self.assertLess(ask, store)
        self.assertIn("nothing was stored", handler)
        self.assertIn("Answered by ${turn.provider_id}", read("web/editor.js"))

    def test_a_stdio_command_names_the_variables_it_is_given(self):
        rust = read("src/workflow_mcp_tool.rs")
        dispatch = rust[rust.index(".env_clear()"):rust.index("let mut child = command.spawn()")]
        self.assertIn("for name in env_references(call.command.as_deref().unwrap_or_default()) {", dispatch)
        helper = read("integrations/mcp_call.py")
        self.assertIn('ENV_REFERENCE = re.compile(r"\\{env:([A-Z][A-Z0-9_]{0,63})\\}")', helper)
        self.assertIn("is not set on the server", helper)
        # The helper's own environment for the child still starts from PATH and HOME alone.
        self.assertIn('env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "HOME": os.environ.get("HOME", "/tmp")}', helper)

    def test_presets_say_what_they_need(self):
        hub = read("src/integrations_hub.rs")
        self.assertIn('Some("SLACK_TEAM_ID={env:SLACK_TEAM_ID} npx -y @modelcontextprotocol/server-slack"),', hub)
        self.assertIn('Some("npx -y @modelcontextprotocol/server-postgres {env:DATABASE_URL}"),', hub)
        self.assertNotIn('Some("npx -y @modelcontextprotocol/server-gdrive"),', hub)

    def test_pdf_fallback_and_image(self):
        files = read("src/workspace_files.rs")
        self.assertIn("if readable_literal(&literal) {", files)
        self.assertIn("poppler-utils", read("Dockerfile"))

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase70_side_chat_presets_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 70)", read("CHANGELOG.md"))
        self.assertIn("## Phase 70", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))


if __name__ == "__main__":
    unittest.main()
