"""Phase 175: a wait ended by a call, as the source says it."""
import json
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return re.sub(r"\s+", "", text)


class Phase175Contract(unittest.TestCase):
    def test_a_call_ends_only_a_wait_that_its_own_time_could_end(self):
        wait = read("src/workflow_wait.rs")
        due = wait[wait.index("pub(crate) fn resume_due("):wait.index("pub(crate) fn cancel_pending(")]
        call = wait[wait.index("pub fn resume_wait("):]
        # The same four conditions in both: a running run, a sleeping step of
        # this attempt, a parent that succeeded, a timer still pending.
        for condition in (
            "JOIN runs r ON r.id=t.run_id AND r.state='running'",
            "AND s.state='sleeping' AND s.epoch=t.epoch",
            "AND parent.state='succeeded'",
            "t.state='pending'",
        ):
            self.assertIn(condition, due)
            self.assertIn(condition, call)
        # The editor owns one write reservation. It calls the shared transition
        # with that reservation before it commits.
        admission, transition = call.split("pub(crate) fn resume_wait_in_transaction(", 1)
        execute = "resume_wait_in_transaction(&tx, run, node, body, now)?;"
        self.assertLess(admission.index("let tx = self.write()?;"), admission.index(execute))
        self.assertLess(admission.index(execute), admission.index("tx.commit()?;"))
        self.assertEqual(admission.count("tx.commit()?;"), 1)
        self.assertNotIn("commit()", transition)
        self.assertLess(transition.index("FROM workflow_wait_timers t"), transition.index("SET state='resumed'"))
        self.assertLess(transition.index("SET state='resumed'"), transition.index("finish_step(tx, run, node, &output, now)?;"))
        self.assertIn("Err(Error::Conflict(", call)
        self.assertIn("return Err(Error::NotFound);", call)

    def test_the_waits_own_time_comes_before_a_call(self):
        wait = read("src/workflow_wait.rs")
        due = wait[wait.index("pub(crate) fn resume_due("):wait.index("pub(crate) fn cancel_pending(")]
        call = wait[wait.index("pub fn resume_wait("):]
        # The time takes the wait from `wake_ms` on; the call is taken only before it.
        self.assertIn("t.wake_ms<=?1", due)
        refusal = "if wake_ms.is_some_and(|wake_ms| now >= wake_ms) {\n        return Err(Error::Conflict(WAIT_TIME_HAS_COME.into()));\n    }"
        self.assertIn(refusal, call)
        # Refused before anything is written: the body is not built, no row is changed.
        for later in ('"resumed".into(),', "SET state='resumed'", "INSERT INTO events", "finish_step(tx, run, node, &output, now)?;"):
            self.assertLess(call.index(refusal), call.index(later))
        self.assertLess(call.index("FROM workflow_wait_timers t"), call.index(refusal))
        self.assertIn(
            "\"this wait's time has come: it carries on by itself, and a call no longer ends it\";",
            wait[wait.index("const WAIT_TIME_HAS_COME"):][:200],
        )
        operation = json.loads(read("src/openapi.json"))["paths"]["/api/runs/{id}/waits/{node_id}/resume"]["post"]
        self.assertIn("only while the server's clock is before that time (`wake_ms` of the step)", operation["description"])
        self.assertIn("the wait's time has come", operation["responses"]["409"]["description"])
        self.assertIn("**The wait's time comes first.**", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("a_call_after_the_waits_time_is_refused_while_no_worker_runs(binary, tmp)", read("tests/studio_phase175_wait_resume_smoke.py"))
        self.assertIn("fn a_call_at_or_after_the_waits_time_is_refused_and_the_time_ends_it()", read("tests/durable.rs"))

    def test_what_the_call_sent_is_kept_without_secrets_and_named_resumed(self):
        call = read("src/workflow_wait.rs")
        call = call[call.index("pub fn resume_wait("):]
        self.assertIn('"resumed".into(),', call)
        self.assertIn('"by":"call","at_ms":now,"body":crate::workflow_resilience::redact_output(body.unwrap_or(Value::Null)),', squash(call))
        self.assertIn("'step.wait_resumed'", call)

    def test_the_route_reads_a_bounded_body_and_is_an_editors(self):
        api = read("src/workflow_wait_api.rs")
        self.assertIn('"/api/runs/{id}/waits/{node_id}/resume",', api)
        self.assertIn("post(resume_wait).layer(DefaultBodyLimit::max(MAX_RESUME_BODY)),", api)
        self.assertIn("const MAX_RESUME_BODY: usize = 64 * 1024;", api)
        self.assertIn("body.iter().all(u8::is_ascii_whitespace)", api)
        self.assertIn(".merge(workflow_wait_api::routes())", read("src/main.rs"))
        # Every route under /api/runs that is not a GET is an editor's.
        self.assertIn('("/api/runs", Viewer, Editor),', read("src/access_roles.rs"))
        document = json.loads(read("src/openapi.json"))
        operation = document["paths"]["/api/runs/{id}/waits/{node_id}/resume"]["post"]
        self.assertEqual(operation["operationId"], "resumeWait")
        self.assertEqual(operation["security"], [{"studio": []}])
        self.assertEqual(set(operation["responses"]), {"200", "400", "401", "403", "404", "409"})

    def test_the_page_offers_it_on_a_sleeping_step(self):
        page = read("web/editor.js")
        waits = page[page.index("function renderWaits(steps) {"):page.index("function renderBatches(steps) {")]
        self.assertIn("offer.textContent = 'Resume now'", waits)
        self.assertIn("await request(`/api/runs/${run}/waits/${encodeURIComponent(step.node_id)}/resume?workspace_id=${encodeURIComponent(scope)}`, {})", waits)
        self.assertLess(waits.index("if (!sameRun()) return"), waits.index("await request("))
        self.assertIn("const waitEvents = new Set(['step.wait_armed', 'step.wait_elapsed', 'step.wait_resumed'])", page)
        # Nothing was added to the header for it.
        self.assertNotIn("Resume now", read("web/index.html"))

    def test_the_converter_makes_a_wait_for_a_call_a_wait_a_call_ends(self):
        convert = read("src/n8n_convert.rs")
        wait = convert[convert.index("fn wait(id: &str"):convert.index("/// \"At least 5\"")]
        arm = wait[wait.index('"webhook" => {'):wait.index("        _ => {")]
        self.assertIn('parameters.get("limitWaitTime").and_then(Value::as_bool) == Some(true)', arm)
        self.assertIn('unit_ms(text(parameters, "resumeUnit").unwrap_or("hours"))', arm)
        self.assertIn("limit.unwrap_or(longest).clamp(1, longest)", arm)
        self.assertIn("/api/runs/{run}/waits/{this node's id}/resume ends early", arm)
        self.assertNotIn('"wait_ms": 1_000', arm)
        self.assertNotIn("human_input", arm)

    def test_the_smoke_is_in_ci_and_the_documents_say_what_is_not_done(self):
        self.assertIn("python3 tests/studio_phase175_wait_resume_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 175)", read("CHANGELOG.md"))
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        # This line's sections stand newest first, not at the end of the file.
        self.assertLess(guide.index("## Phase 175:"), guide.index("## Phase 174:"))
        self.assertFalse(guide.rstrip().rsplit("\n## ", 1)[-1].startswith("Phase 175"))
        limits = read("docs/RELEASE_READINESS.md")
        section = limits[limits.index("(Phase 175)"):limits.index("(Phase 174)")]
        for said in ("There is no address with a\n  token of its own", "A timed wait has an end", "No n8n\n  was run", "The Phase 175 CI smoke exercises the API"):
            self.assertIn(said, section)
        matrix = read("docs/PARITY_MATRIX.md")
        row = next(line for line in matrix.splitlines() if line.startswith("| Merge (append, combine, SQL) and Wait"))
        self.assertIn("| Partial |", row)
        self.assertIn("Phase 175", row)
        self.assertIn("an opt-in local resume address with a one-time, expiring and revocable credential", row)
        self.assertIn("Remotely hosted resume addresses and the source response settings remain open", row)
        self.assertIn("Phase 226 adds a durable wait without a node deadline", row)
        self.assertNotIn("no webhook resume", row)


if __name__ == "__main__":
    unittest.main()
