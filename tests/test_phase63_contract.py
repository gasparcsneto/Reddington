"""Contract checks for the runtime fixes of the whole-codebase review."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def body_of(source, signature):
    start = source.index(signature)
    return source[start:source.index("\n}\n", start)]


def code_of(path):
    source = read(path)
    return source[:source.index("#[cfg(test)]")] if "#[cfg(test)]" in source else source


class Phase63ContractTests(unittest.TestCase):
    def test_a_failed_request_does_not_lock_the_store(self):
        main = read("src/main.rs")
        held = body_of(main, "pub(crate) fn held(store: &Store)")
        self.assertIn("store.clear_poison();", held)
        self.assertIn("settle_after_panic()", held)
        self.assertIn("let mut connection = held(&state);", main)
        self.assertNotIn("store lock unavailable", main)
        settle = body_of(read("src/sqlite.rs"), "pub fn settle_after_panic(&mut self)")
        self.assertIn("ROLLBACK", settle)

    def test_text_is_never_cut_at_a_byte_position_in_the_reviewed_places(self):
        self.assertNotIn("&compact[..96]", read("src/workflow_code.rs"))
        generate = code_of("src/workflow_generate.rs")
        self.assertNotIn("name.truncate(120)", generate)
        self.assertIn("reply.get(start..=end)?", generate)
        self.assertIn("value.get(index + 1..index + 3)", read("src/studio_chat_api.rs"))
        self.assertIn("is_char_boundary", body_of(read("src/workspace_knowledge.rs"), "fn overlap_tail("))
        redact = body_of(read("src/workflow_guardrail.rs"), "fn replace_insensitive(")
        self.assertNotIn("to_lowercase().find", redact)
        self.assertNotIn("let lowered = text.to_lowercase()", redact)

    def test_matching_is_bounded(self):
        glob = body_of(read("src/workflow_switch.rs"), "fn glob_matches(pattern: &str, text: &str) -> bool {")
        self.assertNotIn("glob_matches(", glob[30:], "the matcher no longer calls itself")
        hub = read("src/integrations_hub.rs")
        self.assertIn("if depth < 8 && text.starts_with('[')", hub)
        guard = code_of("src/workflow_guardrail.rs")
        finds = body_of(guard, "fn regex_finds(")
        self.assertIn("steps > REGEX_STEP_LIMIT || spent > REGEX_SCAN_LIMIT", finds)
        self.assertIn("return Err(too_costly());", finds)
        self.assertNotIn("break;", finds, "a scan that runs out fails; it does not stop quietly")
        self.assertIn('.unwrap_or_else(|_| "[REDACTED]".to_owned())', guard)

    def test_a_running_step_keeps_its_lease_and_a_bad_output_fails_once(self):
        main = read("src/main.rs")
        beat = body_of(main, "async fn heartbeat(store: Store, id: String, step: Option<(i64, String, i64)>)")
        self.assertIn("s.renew_step_lease(run_id, &node_id, epoch, &worker, now)?;", beat)
        self.assertIn("now - started < MAX_STEP_MS", beat)
        renew = body_of(read("src/sqlite.rs"), "pub fn renew_step_lease(")
        for part in ("epoch=?3", "worker=?4", "state='leased'", "deadline_ms>?5"):
            self.assertIn(part, renew)
        store = read("src/sqlite.rs")
        self.assertIn("self.finish_claim(claim, output, clock, None)", body_of(store, "fn finish_with_clock("))
        finish = body_of(store, "fn finish_claim(")
        self.assertIn("Failure::InvalidOutput", finish)
        self.assertLess(finish.index("Failure::InvalidOutput"), finish.index("valid_lease(&tx, claim, now)?"))
        attach = body_of(read("src/run_agent_steps.rs"), "pub fn attach_agent_steps(")
        self.assertLess(attach.index("validate_payload(&with_steps)?"), attach.index("*output = with_steps;"))

    def test_replies_do_not_pass_through_the_one_line_summary(self):
        resilience = read("src/workflow_resilience.rs")
        self.assertIn("pub fn redact_reply(value: &str, most: usize) -> String", resilience)
        self.assertIn("pub fn redact_output(value: Value) -> Value", resilience)
        for path, call in (
            ("src/workflow_router.rs", "redact_reply(text, MAX_OUTPUT)"),
            ("src/workflow_crew.rs", "redact_reply(text, MAX_TURN)"),
            ("src/workflow_compare.rs", "redact_reply(&reply, MAX_REPLY)"),
            ("src/studio_arena.rs", "redact_reply(&text, MAX_OUTPUT)"),
            ("src/agent_profiles.rs", "redact_reply(reply, MAX_REPLY)"),
            ("src/workflow_code.rs", "redact_output("),
            ("src/workflow_loop.rs", "redact_output("),
        ):
            self.assertIn(call, re.sub(r"\s+", " ", read(path)).replace("( ", "("), path)

    def test_a_running_step_reads_only_its_own_run(self):
        expressions = read("src/studio_expressions.rs")
        at_run_time = body_of(expressions, "pub fn scoped_input_for_run(&self, run_id: i64, input: &Payload) -> Payload {")
        self.assertIn("Some(view.revision)", at_run_time)
        self.assertIn("false,", at_run_time)
        self.assertIn("workflow.filter(|_| from_earlier_runs)", expressions)
        # The loop runs with the scope it read while the store was held, onto what the step was given.
        loop = read("src/workflow_loop.rs")
        self.assertIn("let scoped = self.scoped_input_for_run(claim.run_id, &claim.input);", loop)
        self.assertIn("apply_scoped_loop(&self.binding, &self.vars, base, &self.scoped, self.dry_run)", loop)
        scoped = body_of(read("src/workflow_transform.rs"), "pub fn apply_scoped_transform(")
        self.assertLess(scoped.index("strip_expression_scope("), scoped.index("check_output(&output)?"))

    def test_assembled_prompts_are_not_held_to_the_authored_limits(self):
        model = read("src/workflow_model.rs")
        assembled = body_of(model, "pub fn prepare_assembled(")
        self.assertNotIn("validate()", assembled)
        for path in ("src/workflow_crew.rs", "src/workflow_router.rs", "src/workflow_compare.rs"):
            source = read(path)
            self.assertIn("workflow_model::prepare_assembled(", source, path)
            self.assertNotIn("fn synthetic_llm(", source, path)

    def test_schedules_follow_cron_and_never_stay_due(self):
        nodes = code_of("src/workflow_nodes.rs")
        self.assertNotIn("is_multiple_of", nodes)
        rule = body_of(nodes, "fn on_day(&self, day: u32, weekday: u32, last: u32) -> bool {")
        self.assertIn("let date_matches = self.day.matches(day, weekday, last, false);", rule)
        self.assertIn("let weekday_matches = self.weekday.matches(day, weekday, last, true);", rule)
        self.assertIn("if self.day.open() || self.weekday.open()", rule)
        self.assertIn("date_matches && weekday_matches", rule)
        self.assertIn("date_matches || weekday_matches", rule)
        self.assertIn("const CRON_HORIZON_DAYS: i64 = 8 * 366 + 1;", nodes)
        triggers = read("src/studio_triggers.rs")
        self.assertIn("pub fn advance_schedule_trigger(", triggers)
        self.assertIn("next_run_at=CASE WHEN ?4 THEN ?3 ELSE next_run_at END", triggers)
        api = read("src/studio_triggers_api.rs")
        tick = body_of(api, "async fn tick_due(")
        self.assertLess(tick.index("advance_schedule_trigger"), tick.index("execute_prepared("))
        routine = body_of(read("src/workspace_routines.rs"), "pub fn run_workspace_routine(")
        self.assertLess(routine.index('if source == "schedule" {'), routine.index("PermissionMode::Plan"))

    def test_an_unfinished_run_is_not_answered_as_finished(self):
        apps = read("src/published_apps.rs")
        value = body_of(apps, "pub fn run_output_value(run: &RunView) -> Value {")
        self.assertNotIn("run.input", value)
        api = read("src/published_apps_api.rs")
        for part in ("StatusCode::GATEWAY_TIMEOUT", '"run_unfinished"', "StatusCode::BAD_GATEWAY", "StatusCode::ACCEPTED"):
            self.assertIn(part, api)
        tests_api = read("src/workflow_tests_api.rs")
        self.assertIn('"workflow run did not finish in time"', tests_api)
        haystack = body_of(read("src/workflow_tests.rs"), "fn haystack(view: &RunView) -> String {")
        self.assertNotIn("view.input", haystack)
        self.assertNotIn("redact_summary", haystack)

    def test_what_was_decided_stays_decided(self):
        dlq = read("src/studio_dlq.rs")
        self.assertIn("CREATE TABLE IF NOT EXISTS dlq_removed_runs", dlq)
        self.assertIn("AND id NOT IN (SELECT run_id FROM dlq_removed_runs)", dlq)
        approvals = read("src/approvals_inbox.rs")
        self.assertIn("SELECT revision FROM runs WHERE id=?1", approvals)
        self.assertIn("pub(crate) fn void_gates(", approvals)
        store = read("src/sqlite.rs")
        self.assertIn("crate::approvals_inbox::void_gates(tx, id, now)?;", store)
        self.assertIn("cancel_open_run(&tx, id, now)?;", store)
        human = read("src/workflow_human_input.rs")
        self.assertIn("COALESCE(resume_json, input_json)", human)
        self.assertIn("UPDATE human_tasks SET status='cancelled', resume_json=NULL", human)
        self.assertIn("responded_at=?5, resume_json=NULL", human)
        self.assertIn("decision='timeout',responded_at=?3,resume_json=NULL", human)
        self.assertIn("crate::sqlite::cancel_open_run(tx, run, now)?;", human)

    def test_costs_are_charged_once_and_the_month_is_a_month(self):
        resilience = read("src/workflow_resilience.rs")
        self.assertIn("let calls_model = crate::run_token_relay::streams(node.kind);", resilience)
        self.assertIn("finished_ms=COALESCE(workflow_node_telemetry.finished_ms, excluded.finished_ms)", resilience)
        budget = read("src/studio_budget.rs")
        # The limit is compared with a month's figure (since Phase 162 the metered one when the limit stops calls).
        self.assertIn("let held_against = if budget.enforce {\n            month_metered_cost_usd\n        } else {\n            month_cost_usd\n        };", budget)
        self.assertIn("held_against >= budget.monthly_limit_usd", budget)
        self.assertIn("month_metered_cost(&self.connection, &workspace_id, month_start)?", budget)
        self.assertIn("pub fn month_start_ms(now_ms: i64) -> i64", read("src/datetime.rs"))

    def test_the_smoke_is_wired_into_ci(self):
        self.assertIn("python3 tests/studio_phase63_review_fixes_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 63)", read("CHANGELOG.md"))
        self.assertIn("## Phase 63", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))


if __name__ == "__main__":
    unittest.main()
