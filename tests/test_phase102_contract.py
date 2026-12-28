"""Contract checks: the published completions route streams the answer as it is written."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def code(path):
    """The module without its unit tests."""
    text = read(path)
    return text[:text.index("#[cfg(test)]")] if "#[cfg(test)]" in text else text


class Phase102ContractTests(unittest.TestCase):
    def test_live_text_is_redacted_before_it_is_sent(self):
        rule = code("src/answer_stream.rs")
        push = rule[rule.index("pub fn push(&mut self, delta: &str) -> Option<String> {"):rule.index("pub fn restart(&mut self)")]
        # Only text up to the last whole word is judged, and only its redacted form is kept as sent.
        self.assertIn(".find(|(_, c)| c.is_whitespace())?;", push)
        self.assertIn("let safe = redact_secrets(self.raw[..at].trim_end());", push)
        self.assertLess(push.index("redact_secrets("), push.index("self.sent = safe;"))
        # Nothing but `sent` leaves the module: the raw text has no accessor.
        self.assertEqual(re.findall(r"pub fn (\w+)", rule), ["answer_node", "push", "restart", "lost", "sent", "finish"])
        self.assertNotIn("pub raw", rule)

    def test_the_stored_answer_decides_how_the_stream_ends(self):
        rule = code("src/answer_stream.rs")
        finish = rule[rule.index("pub fn finish(self, answer: &str) -> Result<String, Changed> {"):]
        self.assertIn(".strip_prefix(self.sent.as_str())", finish)
        self.assertIn(".ok_or(Changed)", finish)
        route = read("src/published_apps_api.rs")
        stream = route[route.index("fn completion_stream("):route.index("async fn run_published(")]
        # `stop` is only sent on the arm where the stored answer begins with what was sent.
        # Since Phase 151 the loop serves two forms, and each form's frames are made by `Wire`.
        ok = stream[stream.index("match live.finish(&run_output_text(&run)) {"):stream.index("Err(Changed) => vec![")]
        changed = stream[stream.index("Err(Changed) => vec!["):stream.index("(Ok(run), Ok(_)) => {")]
        self.assertEqual(stream.count("wire.stop("), 1)
        self.assertIn("Ok(rest) => wire.stop(&run, &rest, sent_live, &spent),", ok)
        self.assertIn('"answer_changed",', changed)
        self.assertIn("wire.failure(", changed)
        wire = route[route.index("impl Wire {"):route.index("fn completion_stream(")]
        self.assertEqual(route.count('Some("stop")'), 1)
        self.assertIn('Some("stop")', wire[wire.index("fn stop("):wire.index("fn failure(")])
        failure = wire[wire.index("fn failure("):wire.index("fn end(")]
        self.assertIn('"error": { "message": message, "type": "server_error", "code": code },', failure)
        self.assertNotIn("choices", failure)
        self.assertNotIn("chunk(", failure)
        # A second attempt, lost text and a reader that fell behind all stop the live part.
        relay = route[route.index("fn live_text("):route.index("async fn live_answer_node(")]
        for event, call in (("RunToken::Begin", "live.restart();"), ("RunToken::Gap", "live.lost();"), ("RecvError::Lagged(_)", "live.lost();")):
            arm = relay[relay.index(event):]
            self.assertIn(call, arm[:arm.index("None")], event)

    def test_only_a_workflow_without_branches_that_ends_in_one_model_node_is_live(self):
        rule = code("src/answer_stream.rs")
        node = rule[rule.index("pub fn answer_node(workflow: &Workflow) -> Option<&str> {"):rule.index("/// What was sent is not how the stored answer begins.")]
        self.assertIn("NodeKind::Condition | NodeKind::Switch", node)
        self.assertIn("None | Some(crate::workflow_resilience::OnError::Fail)", node)
        self.assertIn("last.next().is_some() || node.kind != NodeKind::Llm || node.output_schema.is_some()", node)
        self.assertIn('(binding.output_key() == "reply").then_some(node.id.as_str())', node)
        # The revision the run was admitted with is the one that is read.
        route = read("src/published_apps_api.rs")
        self.assertIn("store.revision(&run.workflow_id, Some(run.revision))?", route)

    def test_a_caller_who_hangs_up_is_still_counted_and_the_listener_is_released(self):
        route = read("src/published_apps_api.rs")
        # Since Phase 169 the loop that follows a run is `follow_answer`, shared with webhooks.
        stream = route[route.index("pub(crate) async fn follow_answer("):route.index("async fn run_published(")]
        self.assertIn("None => wait_for(store, run_id, patience).await,", stream)
        self.assertLess(stream.index("token_streams::release_run(run_id);"), stream.index("store.record_published_invocation(&slug, now_ms())"))
        self.assertLess(stream.index("token_streams::settle_relay(store.clone(), run_id).await;"), stream.index("token_streams::release_run(run_id);"))

    def test_ci_and_docs_carry_the_phase(self):
        self.assertIn("python3 tests/studio_phase102_completion_stream_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("pub mod answer_stream;", read("src/lib.rs"))
        self.assertIn("(Phase 102)", read("CHANGELOG.md"))
        self.assertIn("## Phase 102: the published completions route streams as the model writes", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the live answer stream (Phase 102)", read("docs/RELEASE_READINESS.md"))
        self.assertNotIn("no streaming |", read("docs/PARITY_MATRIX.md").split("| API server |")[1].split("\n")[0])
        # No migration: the SQLite version the earlier phases pinned still stands.
        self.assertIn('== 72', read("tests/studio_phase102_completion_stream_smoke.py"))


if __name__ == "__main__":
    unittest.main()
