"""Contract checks: the time ceiling of a run."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def code(path):
    """The module without its unit tests."""
    text = read(path)
    return text[:text.index("#[cfg(test)]")] if "#[cfg(test)]" in text else text


class Phase103ContractTests(unittest.TestCase):
    def test_the_ceiling_is_a_fourth_limit_with_a_range_and_a_code(self):
        rule = code("src/run_limits.rs")
        self.assertIn("pub const MAX_SECONDS: u32 = 604_800;", rule)
        self.assertIn("pub max_seconds: Option<u32>,", rule)
        self.assertIn('"limits.max_seconds must be from 1 to {MAX_SECONDS}"', rule)
        self.assertIn("max_seconds: lower(self.max_seconds, ceiling.max_seconds),", rule)
        self.assertIn('Self::Time => "run_limit_time",', rule)
        # Read back from a step's failure code (the list gained the month's limit in Phase 162).
        kinds = "".join(rule[rule.index("pub fn from_code(code: &str) -> Option<Self> {"):rule.index(".find(|kind| kind.code() == code)")].split())
        self.assertIn("[Self::Tokens,Self::Cost,Self::Steps,Self::Time,Self::MonthBudget,Self::MonthRuns,]", kinds)
        # A run with only a time ceiling is not treated as one without ceilings.
        empty = rule[rule.index("pub fn is_empty(&self) -> bool {"):rule.index("pub fn validate(&self)")]
        self.assertIn("&& self.max_seconds.is_none()", empty)

    def test_it_is_checked_at_the_queue_and_on_a_timer_of_its_own(self):
        store = read("src/sqlite.rs")
        claim = store[store.index("fn claim(&mut self, worker: &str, now: i64)"):store.index("crate::run_limits::Budget {")]
        self.assertIn("crate::run_limits::overdue(&limits, created_ms, now)", claim)
        self.assertLess(claim.index("crate::run_limits::overdue("), claim.index("crate::run_limits::stops_claim("))
        main = read("src/main.rs")
        watch = main[main.index("async fn watch_run_time(store: Store) {"):main.index("async fn work(store: Store, id: String) {")]
        self.assertIn("tokio::time::sleep(RUN_TIME_CHECK).await;", watch)
        self.assertIn("s.stop_overdue_runs_report(now_ms())", watch)
        self.assertIn("const RUN_TIME_CHECK: Duration = Duration::from_secs(1);", main)
        # The server, a separate worker and the headless run each start it.
        self.assertIn("let run_time_watch = tokio::spawn(watch_run_time(store.clone()));", main)
        self.assertIn("run_time_watch.abort();", main)
        self.assertIn("_ = watch_run_time(store.clone()) => {}", main)
        cli = read("src/run_cli.rs")
        self.assertIn("let time_watch = tokio::spawn(watch_run_time(store.clone()));", cli)
        self.assertIn("time_watch.abort();", cli)

    def test_the_pass_stops_only_open_runs_and_settles_them_like_a_failed_run(self):
        rule = code("src/run_limits.rs")
        stop = rule[rule.index("pub fn stop_overdue_runs(&mut self, now: i64) -> Result<Vec<i64>> {"):rule.index("pub fn run_limits_view(")]
        self.assertIn("WHERE state IN ('queued','running','waiting_human')", stop)
        # The state is read again inside the write, and a run with no open step is left alone.
        self.assertLess(stop.index("let tx = self.write()?;"), stop.index('"SELECT state FROM runs WHERE id=?1"'))
        self.assertIn("let Some(node) = node else {", stop)
        for call in ("crate::sqlite::stop_at_limit(&tx, run, &node, LimitKind::Time, now)?;",
                     "crate::approvals_inbox::void_gates(&tx, run, now)?;",
                     "self.capture_run_failure(run, now)"):
            self.assertIn(call, stop)
        one = stop[stop.index("fn stop_one_overdue_run("):]
        self.assertLess(one.index("stop_at_limit("), one.rindex("tx.commit()?;"))
        self.assertLess(stop.index("Ok(true) =>"), stop.index("report.stopped.push(run)"))
        # What a revision allows is remembered, within a bound.
        self.assertIn("if self.run_time_limits.len() >= REMEMBERED {", stop)

    def test_a_call_in_progress_is_dropped_only_for_a_cancel_or_the_time_ceiling(self):
        streams = read("src/token_streams.rs")
        watch = streams[streams.index("pub(crate) async fn run_cancelled(store: Store, run_id: i64) {"):streams.index("pub(crate) fn event(name: &str, payload: Value)")]
        self.assertIn('view.state == "cancelled"', watch)
        self.assertIn('view.state == "dead_letter"', watch)
        self.assertIn("reddington::run_limits::LimitKind::Time.code()", watch)
        # No other failure of a run drops work in hand: a step that failed is still settling.
        self.assertEqual(watch.count("LimitKind::"), 1)

    def test_a_dropped_model_call_is_counted_and_an_ended_one_only_once(self):
        model = read("src/workflow_model.rs")
        guard = model[model.index("impl Drop for DroppedCall<'_> {"):]
        guard = guard[:guard.index("\n}\n")]
        self.assertIn("if let Some(sent) = &self.sent {", guard)
        self.assertIn("crate::run_limits::charge(self.provider, sent, &self.received);", guard)
        for entry in ("pub async fn dispatch(", "pub async fn dispatch_stream("):
            body = model[model.index(entry):]
            body = body[:body.index("\n}\n")]
            # The guard is in place before the call, and disarmed before the call's own charge or failure.
            order = [body.index(mark) for mark in ("let mut bill = DroppedCall {", "_unmetered(request", "bill.sent.take();", "?;\n    if let Some(sent) = &sent {")]
            self.assertEqual(order, sorted(order), entry)
            self.assertEqual(body.count("run_limits::charge("), 1, entry)

    def test_instance_setting_editor_field_converter_and_docs(self):
        guard = read("src/ops_guard.rs")
        self.assertIn('("REDDINGTON_RUN_MAX_SECONDS", 1, 604_800),', guard)
        self.assertIn('"max_seconds": limits.run_max_seconds,', guard)
        page = read("web/index.html")
        self.assertIn('<input id="run-limit-seconds" type="number" min="1" step="1"', page)
        self.assertLess(page.index('id="run-limit-steps"'), page.index('id="run-limit-seconds"'))
        self.assertLess(page.index('id="run-limit-seconds"'), page.index('id="version-note"'))
        module = read("web/run-limits.js")
        self.assertIn("{ key: 'max_seconds', id: 'run-limit-seconds', whole: true, label: 'Max seconds' },", module)
        self.assertIn("run_limit_time: 'time ceiling',", module)
        converter = read("src/n8n_convert.rs")
        self.assertIn('.pointer("/settings/executionTimeout")', converter)
        self.assertIn("f64::from(crate::run_limits::MAX_SECONDS)", converter)
        self.assertIn("python3 tests/studio_phase103_run_time_ceiling_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 103)", read("CHANGELOG.md"))
        self.assertIn("## Phase 103: a time ceiling for a run", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the time ceiling (Phase 103)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("REDDINGTON_RUN_MAX_SECONDS", read(".env.example"))
        self.assertIn("REDDINGTON_RUN_MAX_SECONDS", read("docs/OPERATIONAL_PROTECTION.md"))
        # No migration.
        self.assertIn("== 72", read("tests/studio_phase103_run_time_ceiling_smoke.py"))


if __name__ == "__main__":
    unittest.main()
