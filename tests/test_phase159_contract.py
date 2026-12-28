"""Phase 159: a workflow's steps read its own workspace, or none.

The running check is `studio_phase159_workspace_or_none_smoke.py`; this one needs no server.
"""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    """Without spaces and line breaks, so a reformatting does not change what is compared."""
    return "".join(text.split())


class Phase159ContractTests(unittest.TestCase):
    def test_one_lookup_decides_and_returns_the_error(self):
        workspaces = read("src/studio_workspaces.rs")
        lookup = workspaces[workspaces.index("pub fn workspace_for_workflow("):workspaces.index("pub fn assign_checkpoint_workspace(")]
        self.assertIn("Err(Error::NotFound) => {", lookup)
        self.assertIn('"SELECT EXISTS(SELECT 1 FROM revisions WHERE workflow_id=?1)"', lookup)
        # Saved and unread is an error; only a workflow with no revision is a draft.
        self.assertLess(lookup.index("if saved {"), lookup.index("Err(Error::Storage(format!("))
        self.assertLess(lookup.index("Err(Error::Storage(format!("), lookup.index("Ok(DEFAULT_WORKSPACE.to_owned())"))
        self.assertIn("read => read,", lookup)

    def test_no_failed_lookup_becomes_the_default_workspace(self):
        after_a_lookup = re.compile(
            r"workflow_workspace_id\([^)]*\)\s*\.unwrap_or_else\(\|_\|[^)]*(DEFAULT_WORKSPACE|\"default\")")
        named = re.compile(r"\.unwrap_or_else\(\|_\|\s*\{?\s*[a-z_:]*DEFAULT_WORKSPACE")
        for path in sorted((ROOT / "src").glob("*.rs")):
            source = path.read_text()
            self.assertIsNone(after_a_lookup.search(source), path.name)
            self.assertIsNone(named.search(source), path.name)

    def test_the_places_that_fell_back_ask_the_one_lookup(self):
        uses = {
            "src/agent_runtime.rs": 1, "src/credential_profiles.rs": 1, "src/main.rs": 1,
            "src/session_checkpoints.rs": 1, "src/side_chat.rs": 1, "src/sqlite.rs": 1,
            "src/studio_dlq.rs": 1, "src/studio_expressions.rs": 2, "src/workflow_cache.rs": 1,
            "src/workflow_data_table.rs": 1, "src/workflow_knowledge.rs": 1, "src/workflow_media.rs": 1,
            "src/workflow_notify.rs": 4, "src/workflow_versions.rs": 1, "src/workflow_web_extract.rs": 1,
            "src/workspace_knowledge.rs": 1, "src/workspace_vars.rs": 1, "src/run_limits.rs": 1,
        }
        for path, count in uses.items():
            self.assertEqual(read(path).count(".workspace_for_workflow("), count, path)

    def test_a_step_without_a_workspace_reads_no_file(self):
        limits = read("src/run_limits.rs")
        self.assertIn("pub fn step_workspace(&self) -> Option<crate::model::Result<String>> {", limits)
        media = read("src/workflow_media.rs")
        context = media[media.index("pub fn multimodal_context("):media.index("pub fn multimodal_context_in(")]
        self.assertIn("Some(Err(_)) => multimodal_scoped(store, input, None),", context)
        scoped = media[media.index("fn multimodal_scoped("):media.index("pub fn append_multimodal_text(")]
        self.assertIn("None => Vec::new(),", scoped)

    def test_a_failed_variable_lookup_is_not_no_variables(self):
        for path in ("src/workflow_cache.rs", "src/workflow_data_table.rs", "src/sqlite.rs"):
            self.assertNotIn("vars_for_workflow(id).unwrap_or_default()", read(path), path)
            self.assertNotIn("vars_for_workflow(&workflow.id).unwrap_or_default()", read(path), path)
        expressions = read("src/studio_expressions.rs")
        self.assertNotIn("vars_for_workflow(workflow_id).unwrap_or(vars)", expressions)
        # Phase 162-R separates saved-workflow ownership from draft history.
        self.assertIn("self.workspace_for_workflow(id)?;", expressions)
        self.assertIn("let linked = self.workspace_for_workflow(workflow_id)?;", expressions)
        self.assertIn("requested != linked", expressions)
        self.assertIn("let mut vars = self.variable_map(workspace_id)?;", expressions)
        self.assertIn("if saved_workflow && let Some(workflow_id)", expressions)

    def test_it_is_written_down_and_in_ci(self):
        self.assertIn("python3 tests/studio_phase159_workspace_or_none_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 159)", read("CHANGELOG.md"))
        self.assertIn('### Limits of "its own workspace, or none" (Phase 159)', read("docs/RELEASE_READINESS.md"))
        self.assertIn("## Phase 159:", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))


if __name__ == "__main__":
    unittest.main()
