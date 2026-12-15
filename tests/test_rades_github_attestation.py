"""Check that GitHub inventory and exact-candidate attestation stay independent."""

from contextlib import closing, redirect_stderr, redirect_stdout
from io import StringIO
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from unittest import TestCase
from unittest.mock import patch

from rades import ci_wait, handoff


PR = 104
SHA = "ad2694853ef1e9547bd0b70d32c726a7aa481d9d"
BRANCH = "feat/f1-workflow-run-retention-store"
ENTRY = {"number": PR, "state": "open", "draft": True, "head": {"sha": SHA, "ref": BRANCH}}
DIRECTIVE = {
    "id": handoff.DIRECTIVE,
    "user": {"login": handoff.OWNER},
    "author_association": "OWNER",
    "issue_url": f"https://api.github.com/repos/{handoff.REPOSITORY}/issues/2",
}
SUCCESS = ci_wait.Observation("success", 12345, "success")


class GithubAttestationTests(TestCase):
    def test_active_inventory_uses_number_only_graphql_with_pagination(self):
        results = list(range(104, 0, -1))
        with patch.object(handoff, "query", return_value=results[:100] + results[99:]) as request:
            self.assertEqual(handoff.active_pr_numbers(), results)
        arguments, options = request.call_args
        self.assertIn("--paginate", arguments)
        self.assertIn("graphql", arguments)
        self.assertIn(".data.repository.pullRequests.nodes[].number", arguments)
        graphql = next(item for item in arguments if item.startswith("query="))
        self.assertIn("after:$endCursor", graphql)
        self.assertIn("nodes { number }", graphql)
        self.assertEqual(options, {"lines": True})
        with patch.object(handoff, "query", return_value=[True]):
            with self.assertRaisesRegex(ValueError, "invalid active pull request"):
                handoff.active_pr_numbers()

    def test_candidate_is_loaded_directly_and_ci_filters_exact_sha(self):
        with patch.object(handoff, "read_pr", return_value=ENTRY) as direct, \
             patch.object(handoff, "query", return_value=DIRECTIVE), \
             patch.object(handoff, "checked_run", return_value=SUCCESS) as ci, \
             patch.object(handoff, "active_pr_numbers", return_value=list(range(1, PR + 1))) as inventory:
            selected, run, active = handoff.github(PR)
        direct.assert_called_once_with(PR)
        ci.assert_called_once_with(SHA)
        inventory.assert_called_once_with()
        self.assertEqual(selected["head"], {"sha": SHA, "ref": BRANCH})
        self.assertEqual((run, len(active)), (12345, PR))

    def test_rejects_missing_closed_or_nondraft_candidate(self):
        for bad in (ENTRY | {"number": 103}, ENTRY | {"state": "closed"}, ENTRY | {"draft": False}):
            with self.subTest(candidate=bad), patch.object(handoff, "read_pr", return_value=bad), \
                 patch.object(handoff, "query") as query:
                with self.assertRaisesRegex(ValueError, "No open draft"):
                    handoff.github(PR)
                query.assert_not_called()

    def test_rejects_nonowner_directive_before_ci_or_active_query(self):
        with patch.object(handoff, "read_pr", return_value=ENTRY), \
             patch.object(handoff, "query", return_value=DIRECTIVE | {"author_association": "MEMBER"}), \
             patch.object(handoff, "checked_run") as ci, patch.object(handoff, "active_pr_numbers") as inventory:
            with self.assertRaisesRegex(ValueError, "owner directive"):
                handoff.github(PR)
            ci.assert_not_called()
            inventory.assert_not_called()

    def test_rejects_ci_for_a_different_head_before_active_query(self):
        updated = ENTRY | {"head": {"sha": "1" * 40, "ref": BRANCH}}
        old_run = {"head_sha": SHA, "id": SUCCESS.run, "status": "completed", "conclusion": "success"}

        def query(*args):
            if args[-1].endswith(f"head_sha={updated['head']['sha']}&per_page=1"):
                return {"workflow_runs": [old_run]}
            return DIRECTIVE

        with patch.object(handoff, "read_pr", return_value=updated), patch.object(handoff, "query", side_effect=query), \
             patch.object(handoff, "active_pr_numbers") as inventory:
            with self.assertRaisesRegex(ValueError, "latest PR CI is"):
                handoff.github(PR)
            inventory.assert_not_called()

    def test_inventory_must_still_include_the_open_draft(self):
        with patch.object(handoff, "read_pr", return_value=ENTRY), \
             patch.object(handoff, "query", return_value=DIRECTIVE), \
             patch.object(handoff, "checked_run", return_value=SUCCESS), \
             patch.object(handoff, "active_pr_numbers", return_value=[1, 7]):
            with self.assertRaisesRegex(ValueError, "absent from the active pull requests"):
                handoff.github(PR)

    def test_inventory_timeout_preserves_attestation_and_resumes_without_spending_attempt(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            checkpoint, plan = root / "state.json", root / "plan.json"
            checkpoint.write_text(json.dumps({"branch": BRANCH}))
            plan.write_text("{}")
            wait = root / "wait.sqlite"
            with (patch.multiple(handoff, CHECKPOINT=checkpoint, PLAN=plan, WAIT_LEDGER=wait,
                                 LEDGER=root / "tasks.sqlite"),
                  patch("sys.argv", ["handoff", "--pr", str(PR), "--wait-ci", "0", "--claim"]),
                  patch.object(handoff, "check_checkpoint", return_value="F1-TEST"),
                  patch.object(handoff, "local_head", return_value=SHA),
                  patch.object(handoff.os, "umask"),
                  patch.object(handoff, "read_pr", return_value=ENTRY),
                  patch.object(handoff, "query", return_value=DIRECTIVE),
                  patch.object(handoff, "checked_run", return_value=SUCCESS),
                  patch.object(handoff, "active_pr_numbers",
                               side_effect=[subprocess.TimeoutExpired("graphql", 15), [PR]]),
                  patch.object(handoff, "durable_claim") as reserve):
                with self.assertRaises(SystemExit), redirect_stderr(StringIO()):
                    handoff.main()
                reserve.assert_not_called()
                self.assertFalse((root / "tasks.sqlite").exists())
                with closing(handoff.connect(wait)) as db:
                    first = ci_wait.current(db, PR, SHA)
                self.assertEqual((first["status"], first["polls"]), ("success", 1))
                reserve.return_value = {"id": "F1-TEST"}
                with redirect_stdout(StringIO()) as output:
                    handoff.main()
                self.assertEqual(json.loads(output.getvalue())["task"]["id"], "F1-TEST")
                reserve.assert_called_once()
                with closing(handoff.connect(wait)) as db:
                    self.assertEqual(ci_wait.current(db, PR, SHA), first)
