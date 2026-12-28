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
        self.assertIn("use crate::published_apps_api::{Frame, Outlet, follow_answer, run_failure, sse_response};", hooks)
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
        self.assertIn("ifoutlet.is_open(){Duration::ZERO}else{FOLLOW_TIMEOUT}", stream)
        self.assertIn("with_run(sse_response(receiver),run_id)", stream)

    def test_no_stream_waits_for_its_reader_without_end(self):
        api = read("src/published_apps_api.rs")
        hooks = read("src/studio_triggers_api.rs")
        tests_at = api.index("pub(crate) mod stream_fixture {")
        hooks_tests_at = hooks.index("mod stream_tests {")
        # The only way an event of these streams is handed over is the outlet, and its wait has an end.
        outlet = api[api.index("impl Outlet {"):api.index("pub(crate) async fn follow_answer(")]
        self.assertIn("sender.try_send(frame)", outlet)
        self.assertIn("sender.send_timeout(frame, self.patience).await", outlet)
        self.assertIn("self.patience = self.patience.saturating_sub(begun.elapsed());", outlet)
        self.assertIn("ops_guard::count(Counter::StreamsStalled, 1);", outlet)
        self.assertEqual(outlet.count("self.sender = None;"), 2)
        for name, text in (("published", api[:tests_at].replace(outlet, "")), ("webhook", hooks[:hooks_tests_at])):
            self.assertNotIn("sender.send(", text, name)
            self.assertNotIn("mpsc::channel", text, name)
        self.assertIn("Self::open(Duration::from_millis(\n            ops_guard::limits().stream_reader_wait_ms,", api)
        # What is recorded comes before the last events, and before asking whether anyone reads.
        published = squash(api[api.index("async fn write_completion("):api.index("fn wants_event_stream(")])
        self.assertLess(published.index("follow_answer("), published.index("record_published_invocation("))
        self.assertLess(published.index("record_published_invocation("), published.index("if!outlet.is_open(){return;}"))
        self.assertLess(published.index("if!outlet.is_open(){return;}"), published.index("forframeinframes{"))
        webhook = squash(hooks[hooks.index("async fn write_stream("):hooks.index("fn first_reply(")])
        self.assertLess(webhook.index("follow_answer("), webhook.index("settle_prepared("))
        self.assertLess(webhook.index("settle_prepared("), webhook.index("if!outlet.is_open(){return;}"))
        self.assertEqual(webhook.count("settle_prepared("), 1)
        self.assertLess(webhook.index("if!outlet.is_open(){return;}"), webhook.index("forframeinframes{"))
        # A caller who is not read by is followed as one who hung up: the run is waited for, not stopped.
        follow = squash(api[api.index("pub(crate) async fn follow_answer("):api.index("pub(crate) fn sse_response(")])
        self.assertIn("if!outlet.send(frame(&text)).await{caller_gone=true;break;}", follow)
        self.assertIn("None=>wait_for(store,run_id,patience).await,", follow)
        self.assertLess(follow.index("drop(tokens);"), follow.index("token_streams::release_run(run_id);"))
        self.assertNotIn("cancel", follow)
        guard = read("src/ops_guard.rs")
        self.assertIn('("REDDINGTON_STREAM_READER_WAIT_SECS", 1, 3_600),', guard)
        self.assertIn("stream_reader_wait_ms: 30_000,", guard)
        self.assertIn('"streams_stalled",', guard)
        for path in (".env.example", "docs/OPERATIONAL_PROTECTION.md", "CHANGELOG.md", "docs/CONSOLIDATION_STUDIO_GUIDE.md",
                     "docs/RELEASE_READINESS.md"):
            self.assertIn("REDDINGTON_STREAM_READER_WAIT_SECS", read(path), path)
        # The tests that hold a response's body and never read it, for both endpoints.
        self.assertIn("async fn a_published_call_is_counted_while_its_caller_stays_and_reads_nothing()", api)
        self.assertIn("async fn a_webhook_caller_who_stays_and_reads_nothing_holds_neither_run_nor_history()", hooks)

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
