"""Contract checks: health, counts and checkpoints."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase72ContractTests(unittest.TestCase):
    def test_health_is_ok_only_with_nothing_wrong(self):
        system = read("src/studio_system.rs")
        self.assertIn('"no worker is alive and {waiting} step(s) are waiting to run"', system)
        self.assertIn('status: if issues.is_empty() { "ok" } else { "degraded" }.into(),', system)
        self.assertIn("pub callable: i64,", system)
        self.assertIn("report.providers?.callable ?? 0} callable", read("web/system-health.js"))

    def test_analytics_count_each_call_once(self):
        analytics = read("src/studio_analytics.rs")
        self.assertIn('if status == "skipped" {\n                    continue;', analytics)
        self.assertIn('let provider_id = provider_id.filter(|_| kind != "compare");', analytics)
        compare = analytics[analytics.index("for row in compare_rows {"):]
        self.assertNotIn("if entry.invocations == 0 {", compare[:1200])

    def test_a_checkpoint_node_stores_what_can_be_stored(self):
        checkpoints = read("src/session_checkpoints.rs")
        node = checkpoints[checkpoints.index("fn apply_checkpoint_node("):]
        self.assertIn("let carried = redact_value(&json!(claim.input));", node)
        self.assertIn(".and_then(node_summary),", node)
        self.assertNotIn("state: Some(json!(claim.input)),", node)
        self.assertIn("if held >= MAX_CHECKPOINTS {", node)
        # Only a checkpoint this node made in a run, and none that another was forked from.
        self.assertIn("WHERE c.workflow_id=?1 AND c.active_node_id=?2 AND c.run_id IS NOT NULL", node)
        self.assertIn("k.parent_checkpoint_id=c.id", node)

    def test_spend_and_publication_are_not_lost_or_misplaced(self):
        main = read("src/main.rs")
        self.assertNotIn("if !settled && let Some(meter) = meter {", main)
        self.assertIn("if spend.calls > 0 {", main)
        publish = main[main.index("async fn publish("):main.index("fn home_publication(")]
        self.assertEqual(publish.count("s.require_workspace(&workspace_id)?;"), 2)
        for stored in ("s.publish_mcp(doc, authority.fixture)?", "s.publish(doc)?"):
            self.assertLess(publish.index("s.require_workspace(&workspace_id)?;"), publish.index(stored))
        self.assertNotIn("rehome_workflow_audit(&revision.workflow.id, &workspace_id)", main)

    def test_a_backup_never_replaces_a_file(self):
        backup = read("src/backup.rs")
        self.assertIn("place(&temporary, destination, |from, to| fs::hard_link(from, to))?;", backup)
        place = backup[backup.index("fn place("):backup.index("#[cfg(test)]")]
        self.assertIn("Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(io(error)),", place)
        self.assertIn("options.write(true).create_new(true);", place)
        self.assertIn("options.mode(0o600);", place)

    def test_lists_redraw(self):
        credentials = read("web/credential-profiles.js")
        self.assertIn("redraw(false)", credentials)
        self.assertIn("redraw(true)", credentials)
        self.assertIn("message?.(error.message, true)", read("web/published-apps.js"))

    def test_forms_keep_what_is_typed_and_read_their_own_fields(self):
        human = read("web/human-input-studio.js")
        self.assertIn("function syncCards(host, tasks, hostKind) {", human)
        self.assertIn("syncCards(host, state.tasks, 'inbox')", human)
        self.assertIn("syncCards(host, tasks, id)", human)
        run = human[human.index("function renderRun(run) {"):human.index("function renderReplay(")]
        self.assertNotIn("host.replaceChildren()", run)
        tables = read("web/tables-manager.js")
        self.assertIn("createTable(create).catch(error => message(error.message, true))", tables)
        self.assertIn("form?.querySelector(`[data-field=\"${name}\"]`)", tables)
        self.assertIn("if (explorer?.querySelector('.tables-manager')) renderExplorer(explorer)", tables)

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase72_health_and_counts_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 72)", read("CHANGELOG.md"))
        self.assertIn("## Phase 72", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Recorded in Phase 72 and not fixed", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
