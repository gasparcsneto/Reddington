"""Ensure draft storage cannot publish or admit a workflow."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class WorkflowDraftContract(unittest.TestCase):
    def test_drafts_are_private_and_are_never_executed(self):
        store = (ROOT / "src/workflow_drafts.rs").read_text()
        self.assertIn("PRIMARY KEY(workspace_id,actor_id,workflow_id)", store)
        self.assertIn("prior.as_ref().map(|draft| draft.summary.generation) != update.expected_generation", store)
        self.assertIn("reject_secrets(&update.document)?;", store)
        self.assertNotIn("enqueue_run(", store)
        self.assertNotIn("WorkflowStore::publish(", store)
        self.assertNotIn("trigger_registrations", store)
        self.assertIn("crate::sqlite::revision(&tx, workflow, None)", store)
        self.assertIn("Some(revision.revision) == draft.summary.base_revision", store)

    def test_publication_and_admission_share_the_pinned_revision(self):
        triggers = (ROOT / "src/studio_triggers.rs").read_text()
        queue = (ROOT / "src/sqlite.rs").read_text()
        publish = triggers.split("pub fn publish_trigger_revision(", 1)[1].split("pub fn unpublish_trigger_revision(", 1)[0]
        self.assertLess(publish.index("let tx = self.write()?;"), publish.index("Self::upsert_trigger_in("))
        self.assertLess(publish.index("Self::upsert_trigger_in("), publish.index("tx.commit()?;"))
        self.assertIn("current.publication_revision != registration.publication_revision", triggers)
        self.assertIn("revision: registration.publication_revision", triggers)
        self.assertLess(queue.index("Self::publication_still_admitted(&tx"), queue.index("let run_id = enqueue_run(&tx"))
        self.assertIn("publish a saved revision to update these triggers", triggers)

    def test_editor_and_browser_coverage_share_the_draft_route(self):
        access = (ROOT / "src/access_roles.rs").read_text()
        api = (ROOT / "src/workflow_drafts_api.rs").read_text()
        self.assertIn('("/api/workflow-drafts", Editor, Editor)', access)
        self.assertIn('identity.with_live_editor(&access, |actor| operation(store, &format!("@{actor}")))', api)
        self.assertIn('"/api/workflow-drafts/{id}"', api)
        jobs = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("tests/studio_phase237_workflow_drafts_smoke.py --browser", jobs)
        draft_ui = (ROOT / "web/workflow-drafts.js").read_text()
        self.assertIn("expected_generation: owned.get(key) ?? null", draft_ui)
        self.assertNotIn("expected_generation: drafts.get(key)", draft_ui)
