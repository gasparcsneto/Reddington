"""Guard the shared Canvas and Chat admission paths and their test coverage."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class PartialRunContract(unittest.TestCase):
    def test_preview_and_execution_share_the_provenance_check(self):
        store = (ROOT / "src/workflow_partial_run.rs").read_text()
        self.assertIn("saved_workspace.as_deref() != Some(workspace)", store)
        self.assertIn("SqliteStore::read_workflow_workspace_id(connection, &workflow_id)? != workspace", store)
        self.assertIn("let (_, _, planned) = prepare(&tx, source, workspace, request)?;", store)
        self.assertIn("let (selected, input, planned) = prepare(", store)
        self.assertIn("s.attempt>0", store)
        self.assertIn("crate::workflow_checkpoint_resume::restore_outputs(", store)
        self.assertIn("require_content", store)

    def test_apis_are_protected_and_both_studio_surfaces_use_the_same_module(self):
        api = (ROOT / "src/workflow_partial_run_api.rs").read_text()
        self.assertIn("identity.with_live_editor", api)
        self.assertIn('"/api/runs/{id}/partial-preview"', api)
        self.assertIn('"/api/runs/{id}/partial-run"', api)
        for source in ("editor.js", "cloudroom-chat.js"):
            self.assertIn("import { partialRunButton } from './partial-run.js'", (ROOT / "web" / source).read_text())
        self.assertIn("tests/studio_phase238_partial_run_smoke.py --browser",
                      (ROOT / ".github/workflows/phase-0.yml").read_text())
