"""Contract checks: helpers, imports and the chat panel."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase71ContractTests(unittest.TestCase):
    def test_a_password_in_an_address_is_refused_at_save(self):
        http = read("src/workflow_http.rs")
        validate = http[http.index("impl HttpBinding {"):http.index("fn reject_header(")]
        self.assertIn("if url_holds_credentials(&self.url) {", validate)
        self.assertIn("if hostport.contains('@') {", http)
        self.assertNotIn("if rest.contains('@') {", http)
        self.assertIn("crate::workflow_http::url_holds_credentials(&self.url)", read("src/workflow_web_extract.rs"))

    def test_helpers_refuse_what_is_not_json_and_retry_without_temperature(self):
        chat = read("integrations/openai_chat.py")
        self.assertIn('del completion["temperature"]', chat)
        self.assertIn('return "temperature" in detail.lower()', chat)
        for helper in ("http_request.py", "mcp_call.py", "model_discover.py"):
            self.assertIn("parse_constant=not_json", read(f"integrations/{helper}"), helper)

    def test_a_replay_is_settled_when_its_run_ends(self):
        api = read("src/studio_dlq_api.rs")
        self.assertIn("if !terminal(&outcome.state) {", api)
        self.assertIn("crate::spawn_as_caller(async move {", api)
        self.assertIn("the replay is still running; this entry is settled when it ends", read("src/studio_dlq.rs"))
        self.assertIn("is still running; this entry is settled when it ends.", read("web/dlq-studio.js"))

    def test_harness_text_is_held_while_it_could_begin_a_value(self):
        harness = read("src/harness.rs")
        self.assertIn("let delta = veil.push(&delta, secrets);", harness)
        self.assertIn("let rest = veil.flush(secrets);", harness)
        self.assertNotIn("let delta = redact(&secrets.hide(&delta));", harness)
        self.assertIn("on_event(Event::Thought(redact(&secrets.hide(&clean(&delta, 2_000)))))", harness)

    def test_spec_import_and_conversion_say_what_they_changed(self):
        hub = read("src/integrations_hub.rs")
        self.assertIn("fn absolute_base(base: &str, origin: Option<&str>) -> Result<String> {", hub)
        self.assertIn("a description that reads as a credential was left out", hub)
        self.assertIn("hold a user name or password", hub)
        convert = read("src/n8n_convert.rs")
        self.assertIn("fn whole_note(holder: &Value, notes: &mut Notes) {", convert)
        self.assertIn("was shortened to the longest one", convert)

    def test_the_chat_panel_keeps_what_is_live(self):
        chat = read("web/cloudroom-chat.js")
        self.assertIn("if (state.activeId && !listedActive && !state.query) {", chat)
        self.assertIn("host.append(...turn.nodes)", chat)
        self.assertIn("request(`/api/chat/sessions/${sessionId}/harness/permissions/${card.request_id}`, { allow })", chat)
        self.assertIn("if (error.unsent) kept.giveBack({ ...place, thread: error.thread ?? place.thread }, prompt)", chat)

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase71_helpers_and_chat_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 71)", read("CHANGELOG.md"))
        self.assertIn("## Phase 71", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("crate::oauth_connections::token_known(name)", read("src/model_providers.rs"))


if __name__ == "__main__":
    unittest.main()
