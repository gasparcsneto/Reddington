"""Contract checks: imports that stop halfway, exports a spreadsheet would run, switches that undo themselves."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase69ContractTests(unittest.TestCase):
    def test_a_bundle_is_rehearsed_before_it_is_written(self):
        bundle = read("src/workspace_bundle.rs")
        head = bundle[bundle.index("pub fn import_workspace_bundle("):bundle.index("self.import_providers(")]
        self.assertIn("if !request.dry_run {", head)
        self.assertIn("dry_run: true,", head)
        evals = bundle[bundle.index("fn import_evals("):bundle.index("fn eval_id_taken(")]
        self.assertLess(evals.index(".validate()?;"), evals.index("self.delete_eval_suite("))
        self.assertIn("which is neither in the bundle nor registered", evals)
        knowledge = bundle[bundle.index("fn import_knowledge("):bundle.index("fn knowledge_id_taken(")]
        self.assertLess(knowledge.index(".checked()?;"), knowledge.index("self.delete_knowledge_document("))
        self.assertIn("let (source_type, tags) = draft.checked()?;", read("src/workspace_knowledge.rs"))

    def test_variables_are_matched_by_key_and_renamed_workflows_keep_their_callers(self):
        bundle = read("src/workspace_bundle.rs")
        self.assertIn("fn variable_key_owner(&self, workspace_id: &str, key: &str) -> Option<String> {", bundle)
        self.assertIn("(None, Some(owner)) => Ok(owner),", bundle)
        workflows = bundle[bundle.index("fn import_workflows("):]
        self.assertIn("binding.workflow_id = target.clone();", workflows)
        self.assertIn("next.error_workflow_id = Some(target.clone());", workflows)

    def test_the_filesystem_preset_has_no_default_folder(self):
        hub = read("src/integrations_hub.rs")
        self.assertNotIn("server-filesystem .\"", hub)
        self.assertIn("never the folder that holds the Reddington database", hub)

    def test_csv_cells_are_not_formulas(self):
        tables = read("src/workspace_tables.rs")
        self.assertIn("value.starts_with(['=', '+', '-', '@', '\\t', '\\r'])", tables)
        self.assertIn('format!("{field} (column)")', tables)
        self.assertIn("use crate::workspace_tables::csv_escape;", read("src/studio_audit.rs"))

    def test_eval_runs_outlive_their_request_and_their_server(self):
        api = read("src/eval_suites_api.rs")
        self.assertIn("crate::spawn_as_caller(evaluate(store, prepared))", api)
        main = read("src/main.rs")
        self.assertIn("database.fail_interrupted_eval_runs(now_ms())?;", main)
        self.assertIn("Ok(actor) => tokio::spawn(REQUEST_ACTOR.scope(actor, work)),", main)
        self.assertIn("crate::spawn_as_caller(async move {", read("src/compute_api.rs"))

    def test_a_rollback_does_not_switch_a_skill_on(self):
        memory = read("src/agent_memory.rs")
        rollback = memory[memory.index("pub fn rollback_skill("):memory.index("pub fn agent_skill_save(")]
        self.assertIn("let tx = self.write()?;", rollback)
        self.assertIn("skill_version_on(&tx, skill_id, version)", rollback)
        self.assertIn("crate::skill_registry::update_skill_on(", rollback)
        self.assertRegex(rollback, r"enabled: false,\s*\},\s*true,")
        self.assertIn("enabled=CASE WHEN ?10 THEN enabled ELSE ?8 END", read("src/skill_registry.rs"))
        self.assertLess(rollback.index("insert_skill_version(&tx"), rollback.index("tx.commit()?;"))
        self.assertNotIn("enabled: snapshot.enabled,", rollback)
        self.assertIn('"DELETE FROM studio_skill_versions WHERE skill_id=?1"', read("src/skill_registry.rs"))

    def test_small_identities(self):
        self.assertIn('format!("perm-{turn_mark:x}-{asked}")', read("src/harness.rs"))
        self.assertIn('(Some(channel), Some(ts)) => Some(format!("{channel}:{ts}")),', read("src/channel_gateways.rs"))
        agents = read("src/agent_profiles.rs")
        rule = agents[agents.index("pub fn can_dispatch("):agents.index("#[cfg(test)]", agents.index("pub fn can_dispatch("))]
        self.assertIn("provider.base_url.is_some()\n                || std::env::var(\"REDDINGTON_LLAMA_PORT\")", rule)

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase69_imports_safety_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 69)", read("CHANGELOG.md"))
        self.assertIn("## Phase 69", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))


if __name__ == "__main__":
    unittest.main()
