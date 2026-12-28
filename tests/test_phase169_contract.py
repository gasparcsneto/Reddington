"""Phase 169: a published workflow's own endpoint and a webhook answer while the model writes.

The running check is `studio_phase169_published_stream_smoke.py`; this one needs no server.
"""
import json
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return "".join(text.split())


class Phase169ContractTests(unittest.TestCase):
    def test_one_follower_serves_every_form_of_the_stream(self):
        api = read("src/published_apps_api.rs")
        self.assertIn("pub(crate) async fn follow_answer(", api)
        self.assertIn("pub(crate) fn sse_response(", api)
        self.assertEqual(api.count("token_streams::subscribe_run(run_id)"), 1)
        self.assertEqual(api.count("token_streams::release_run(run_id)"), 1)
        hooks = read("src/studio_triggers_api.rs")
        self.assertIn("use crate::published_apps_api::{Frame, follow_answer, run_failure, sse_response};", hooks)
        self.assertNotIn("subscribe_run", hooks)

    def test_the_run_endpoint_streams_only_for_a_caller_that_asks(self):
        api = squash(read("src/published_apps_api.rs"))
        self.assertIn('is_some_and(|kind|kind.trim().eq_ignore_ascii_case("text/event-stream"))', api)
        handler = api[api.index("asyncfnrun_published("):api.index("asyncfnchat_completions(")]
        # Admission comes first and is refused as JSON; the key of a repeated request is kept.
        self.assertLess(handler.index("authorize_published_app("), handler.index("wants_event_stream(&headers)"))
        self.assertLess(handler.index("idempotency_header(&headers)"), handler.index("wants_event_stream(&headers)"))
        self.assertIn("submit_keyed(store.clone(),&app,payload,source,key).await", handler)
        self.assertIn("form:Form::Run", handler)
        self.assertIn("mark_replayed(response,replayed)", handler[handler.index("form:Form::Run"):handler.index("matchinvoke_app(")])

    def test_done_is_never_said_over_text_the_stored_answer_does_not_begin_with(self):
        for path in ("src/published_apps_api.rs", "src/studio_triggers_api.rs"):
            text = squash(read(path))
            self.assertIn("live.finish(&run_output_text(&run))", text, path)
            self.assertIn('Err(Changed)=>vec![', text, path)
            self.assertIn('"answer_changed"', text, path)

    def test_a_webhook_has_the_mode_and_settles_its_history(self):
        modes = read("src/webhook_response.rs")
        self.assertIn('Self::Stream => "stream",', modes)
        hooks = squash(read("src/studio_triggers_api.rs"))
        self.assertIn("ResponseMode::Stream=>answer_as_stream(store,prepared).await,", hooks)
        stream = hooks[hooks.index("asyncfnanswer_as_stream("):hooks.index("fnfirst_reply(")]
        # A run that is not queued is refused before any event.
        self.assertLess(stream.index("submit_prepared("), stream.index("tokio::spawn("))
        self.assertIn("settle_prepared(store,prepared,run_id,started,true,patience).await", stream)
        self.assertIn("ifsender.is_closed(){FOLLOW_TIMEOUT}else{Duration::ZERO}", stream)
        self.assertIn("with_run(sse_response(receiver),run_id)", stream)

    def test_the_studio_the_page_and_the_converter_know_the_mode(self):
        self.assertIn('<option value="stream">as a stream, while the model writes the answer</option>', read("web/index.html"))
        page = read("web/app-runner.js")
        self.assertIn("if (onText) headers.Accept = 'text/event-stream'", page)
        self.assertIn("if (at >= 0) messages.splice(at, 1)", page)
        self.assertIn('"streaming" => trigger["response_mode"] = json!("stream"),', read("src/n8n_convert.rs"))

    def test_the_api_document_describes_the_stream(self):
        document = json.loads(read("src/openapi.json"))
        run = document["paths"]["/api/run/{slug}"]["post"]
        self.assertIn("text/event-stream", run["responses"]["200"]["content"])
        self.assertIn("Accept: text/event-stream", run["description"])

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase169_published_stream_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A published workflow and a webhook answer while the model writes (Phase 169)", read("CHANGELOG.md"))
        self.assertIn("## Phase 169: a published workflow and a webhook answer while the model writes",
                      read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of answers sent while they are written (Phase 169)", read("docs/RELEASE_READINESS.md"))
        matrix = read("docs/PARITY_MATRIX.md")
        # Both rows stay Partial: only one shape of workflow is live, and there is no widget.
        self.assertIn("| Streaming responses | Partial |", matrix)
        self.assertIn("| Chat Trigger (hosted and embeddable chat) | Partial |", matrix)


if __name__ == "__main__":
    unittest.main()
