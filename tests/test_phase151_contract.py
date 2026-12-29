"""Contract checks: published workflows answer the Responses API."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def code(path):
    """The module without its unit tests."""
    text = read(path)
    return text[:text.index("#[cfg(test)]\nmod tests {")]


class Phase151ContractTests(unittest.TestCase):
    def test_the_route_is_a_published_route_under_the_publication_key(self):
        api = read("src/published_apps_api.rs")
        public = api[api.index("pub fn public_routes()"):api.index("fn operator(")]
        self.assertIn('"/v1/responses",\n            post(create_response).layer(DefaultBodyLimit::max(64 * 1024)),', public)
        self.assertIn('| "/v1/responses"', read("src/main.rs"))
        handler = api[api.index("async fn create_response("):api.index("async fn list_models(")]
        # The key is checked, and the request is refused, before a run is asked for.
        self.assertLess(handler.index("authorize_published_app(&app, authorization_header(&headers)).is_err()"),
                        handler.index("responses::messages(&request)"))
        self.assertLess(handler.index("responses::messages(&request)"), handler.index("admit_openai(store.clone(), &app, payload, &headers)"))
        # The same input a chat completion gives the workflow.
        self.assertIn("responses::messages(&request).and_then(|messages| chat_payload(&messages))", handler)

    def test_one_stream_loop_serves_both_forms(self):
        api = read("src/published_apps_api.rs")
        self.assertEqual(api.count("fn completion_stream("), 1)
        self.assertEqual(api.count("token_streams::subscribe_run(run_id)"), 1)
        # Phase 202 adds multipart runs to the same stream loop as JSON runs.
        callers = re.findall(r"completion_stream\(\s*store,\s*Wire \{[^}]*form:\s*Form::(\w+)", api)
        self.assertCountEqual(callers, ["Run", "Run", "Chat", "Response"])
        wire = api[api.index("impl Wire {"):api.index("fn completion_stream(")]
        # Only chat chunks end with the marker; a response ends with its last event.
        self.assertIn('matches!(self.form, Form::Chat).then(|| Frame {', wire)
        self.assertIn('data: "[DONE]".into(),', wire)
        # The three ways to end without an answer all go through one place.
        stream = api[api.index("fn completion_stream("):api.index("async fn run_published(")]
        self.assertEqual(stream.count("wire.failure("), 3)
        self.assertNotIn('"finish_reason"', stream)
        # The name of an event is written before its data.
        self.assertLess(api.index("Some(name) => SseEvent::default().event(name),"), api.index(".data(frame.data);"))

    def test_what_cannot_be_honoured_is_refused_and_nothing_is_stored(self):
        core = code("src/openai_responses.rs")
        for refusal in ("tools are not supported", "responses are not stored", "prompt templates are not supported",
                        "background responses are not supported", "is not supported: a published workflow takes text",
                        "is not supported: only messages", "input must include a user message with text"):
            self.assertIn(refusal, core)
        self.assertIn("pub const MAX_ITEMS: usize = 200;", core)
        self.assertIn('"store": false,', core)
        self.assertIn('"tools": [],', core)
        for word in ("CREATE TABLE", "INSERT INTO", "user_version", "rusqlite"):
            self.assertNotIn(word, core)
        # A failed stream does not offer what it sent as output.
        failed = core[core.index("pub fn failed("):]
        self.assertIn('"failed",\n            Vec::new(),', failed)
        manifest = read("Cargo.toml")
        self.assertNotIn("async-openai", manifest)
        self.assertNotIn("openai", manifest)

    def test_a_run_that_gave_no_answer_is_not_asked_for_again(self):
        api = read("src/published_apps_api.rs")
        self.assertIn('(status, [("x-should-retry", "false")], Json(body)).into_response()', api)
        # Both routes answer a failed run through it.
        self.assertEqual(api.count("no_answer(&run)"), 2)
        self.assertEqual(api.count("completion_failure(&run)"), 0)
        self.assertEqual(api.count("completion_failure(run)"), 1)

    def test_the_dialog_the_documents_and_ci(self):
        page = read("web/index.html")
        self.assertIn('<button id="publish-copy-responses" type="button">Copy</button>', page)
        self.assertIn('<pre id="publish-curl-responses"></pre>', page)
        self.assertIn("${origin}/v1/responses", read("web/published-apps.js"))
        self.assertIn("python3 tests/studio_phase151_responses_api_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### Published workflows answer the Responses API (Phase 151)", read("CHANGELOG.md"))
        self.assertIn("## Phase 151: `POST /v1/responses` for published workflows", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the responses route (Phase 151)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("Phase 151: `/v1/responses`", read("docs/PARITY_MATRIX.md"))
        self.assertIn("| `POST /v1/responses` |", read("README.md"))


if __name__ == "__main__":
    unittest.main()
