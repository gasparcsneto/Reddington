"""The launcher must preserve scope, approval and credential cleanup."""

import base64
from datetime import datetime, timedelta, timezone
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from rades import hermes_app_launcher as launch
from rades import hermes_ruleset_attestation as attest


class LaunchTests(unittest.TestCase):
    def test_preflight_requires_exact_environment_and_exact_ci(self):
        environment = {
            "can_admins_bypass": False,
            "deployment_branch_policy": {"protected_branches": False, "custom_branch_policies": True},
            "protection_rules": [{"type": "required_reviewers", "prevent_self_review": True,
                                  "reviewers": [{"type": "User", "reviewer": {"login": launch.OWNER}}]}],
        }
        routes = {
            "/git/ref/" + launch.REF.removeprefix("refs/"): {
                "ref": launch.REF, "object": {"sha": launch.PREVIOUS_CANDIDATE}},
            f"/pulls/{launch.CANDIDATE_PR}": {"state": "open", "draft": True,
                           "head": {"sha": launch.CANDIDATE, "repo": {"full_name": launch.REPOSITORY}}},
            "/environments/" + launch.ENVIRONMENT: environment,
            "/environments/" + launch.ENVIRONMENT + "/deployment-branch-policies": {
                "branch_policies": [{"name": launch.BRANCH, "type": "branch"}]},
            "/branches/main": {"protected": False}, "/rules/branches/main": [],
            "/rules/branches/" + launch.BRANCH.replace("/", "%2F"): [],
        }
        for identifier, event in launch.CI_RUNS.items():
            routes[f"/actions/runs/{identifier}"] = {"head_sha": launch.CANDIDATE, "event": event,
                                                    "repository": {"full_name": launch.REPOSITORY},
                                                    "status": "completed", "conclusion": "success"}
        with (patch.object(launch, "api", side_effect=lambda path, **_: routes[path.removeprefix(launch.REPO_API)]),
              patch.object(launch, "verify_previous_qualification") as previous):
            result = launch.preflight()
            previous.assert_called_once()
            self.assertEqual(result["candidate"], launch.CANDIDATE)
            self.assertFalse(result["main_protected"])
            environment["can_admins_bypass"] = True
            with self.assertRaisesRegex(launch.Refused, "environment_protection_mismatch"):
                launch.preflight()
            environment["can_admins_bypass"] = False
            routes[f"/actions/runs/{next(iter(launch.CI_RUNS))}"]["head_sha"] = "a" * 40
            with self.assertRaisesRegex(launch.Refused, "candidate_ci_unverified"):
                launch.preflight()

    def test_launcher_policies_read_both_revisions_and_reject_an_app_bypass(self):
        rules = [{"type": rule, "ruleset_id": launch.LAUNCHER_RULESET} for rule in launch.REQUIRED_RULES]
        ruleset = {"id": launch.LAUNCHER_RULESET, "target": "branch", "enforcement": "active",
                   "source": launch.REPOSITORY, "updated_at": "2027-01-01T19:00:11.160-03:00",
                   "conditions": {"ref_name": {"include": list(launch.PROTECTED_REFS), "exclude": []}},
                   "bypass_actors": launch.EXPECTED_BYPASS, "rules": rules}

        def environment(identifier, name, branch, prevent):
            return [{"id": identifier, "name": name, "updated_at": "2027-01-01T22:00:42Z",
                     "can_admins_bypass": False,
                     "deployment_branch_policy": {"protected_branches": False, "custom_branch_policies": True},
                     "protection_rules": [{"id": 1, "type": "required_reviewers", "prevent_self_review": prevent,
                                           "reviewers": [{"type": "User", "reviewer": {"login": launch.OWNER,
                                                          "id": attest.OWNER_ID}}]},
                                          {"id": 2, "type": "branch_policy"}]},
                    {"branch_policies": [{"id": 3, "name": branch, "type": "branch"}]}]

        launch_env = environment(launch.LAUNCHER_ENVIRONMENT_ID, launch.LAUNCHER_ENVIRONMENT,
                                 launch.LAUNCHER_BRANCH, False)
        qualification = environment(launch.QUALIFICATION_ENVIRONMENT_ID, launch.ENVIRONMENT,
                                    launch.BRANCH, True)
        with patch.object(launch, "api", side_effect=[ruleset, rules, *launch_env, *qualification]):
            snapshot, bypass = launch.launcher_policies()
            self.assertEqual(bypass, launch.EXPECTED_BYPASS)
            self.assertEqual(len(snapshot["environments"]), 2)
            self.assertEqual(snapshot["ruleset"]["revision"], "2027-01-01T22:00:11.160000+00:00")
        unauthorized = {**ruleset, "bypass_actors": launch.EXPECTED_BYPASS + [{"actor_type": "Integration"}]}
        with patch.object(launch, "api", side_effect=[unauthorized, rules]):
            with self.assertRaisesRegex(launch.Refused, "launcher_bypass_mismatch"):
                launch.launcher_policies()
        with patch.object(launch, "api", side_effect=[ruleset, rules, launch_env[0], {"branch_policies": []}]):
            with self.assertRaisesRegex(launch.Refused, "launcher_environment_mismatch"):
                launch.launcher_policies()
        without_list = {key: value for key, value in ruleset.items() if key != "bypass_actors"}
        with patch.object(launch, "api", side_effect=[without_list, rules, *launch_env, *qualification]):
            self.assertIsNone(launch.launcher_policies()[1])

    def test_actions_launch_binds_repo_ref_job_sha_and_owner(self):
        sha = "a" * 40
        ref = "refs/heads/" + launch.LAUNCHER_BRANCH
        context = {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted", "GITHUB_EVENT_NAME": "push",
                   "GITHUB_REPOSITORY": launch.REPOSITORY, "GITHUB_ACTOR": launch.OWNER,
                   "GITHUB_TRIGGERING_ACTOR": launch.OWNER, "GITHUB_REF": ref, "GITHUB_SHA": sha,
                   "GITHUB_WORKFLOW_REF": f"{launch.REPOSITORY}/.github/workflows/hermes-app-launcher.yml@{ref}",
                   "GITHUB_WORKFLOW_SHA": sha, "GITHUB_JOB": "launch", launch.APPROVED_SHA_ENV: sha,
                   "GITHUB_RUN_ID": "42", "GITHUB_RUN_ATTEMPT": "1",
                   launch.RULESET_READ_TOKEN_ENV: "synthetic-workflow-read-token"}
        binding = {"repository": launch.REPOSITORY, "launcher_ref": ref, "launcher_sha": sha,
                   "run_id": 42, "run_attempt": 1}
        with (patch.dict(os.environ, context, clear=True),
              patch.object(launch, "attestation_binding", return_value=(binding, datetime.now(timezone.utc))),
              patch.object(launch, "hosted_attestation", return_value=123456),
              patch.object(launch, "preflight", return_value={}), patch.object(launch, "verify_launcher_ci") as ci,
              patch.object(launch, "git", return_value=subprocess.CompletedProcess([], 0, stdout=sha.encode()))):
            self.assertEqual(launch.actions_preflight(launching=True)["launcher_sha"], sha)
            ci.assert_called_once_with(sha, "synthetic-workflow-read-token")
            for name, value in (("GITHUB_REF", "refs/heads/main"), ("GITHUB_JOB", "unapproved-job"),
                                ("GITHUB_TRIGGERING_ACTOR", "other-user"), ("GITHUB_WORKFLOW_SHA", "b" * 40)):
                with patch.dict(os.environ, {name: value}), self.assertRaisesRegex(launch.Refused, "launcher_context"):
                    launch.actions_preflight(launching=True)
            with patch.dict(os.environ, {launch.APPROVED_SHA_ENV: "b" * 40}):
                with self.assertRaisesRegex(launch.Refused, "launcher_sha_not_approved"):
                    launch.actions_preflight(launching=True)

    def test_launcher_requires_exact_successful_pr_ci(self):
        sha = "a" * 40
        repository = {"full_name": launch.REPOSITORY}
        run = {"head_sha": sha, "head_branch": launch.LAUNCHER_REVIEW_BRANCH, "event": "pull_request",
               "repository": repository, "head_repository": repository, "status": "completed", "conclusion": "success"}
        with patch.object(launch, "api", return_value={"workflow_runs": [run]}) as github:
            launch.verify_launcher_ci(sha, "synthetic-workflow-read-token")
            self.assertEqual(github.call_args.kwargs, {"credential": "synthetic-workflow-read-token"})
            for changes in ({"head_sha": "b" * 40}, {"conclusion": "failure"},
                            {"head_repository": {"full_name": "outside/repository"}}):
                with patch.dict(run, changes), self.assertRaisesRegex(launch.Refused, "launcher_exact_ci_unverified"):
                    launch.verify_launcher_ci(sha)

    def test_workflow_confines_credential_to_protected_environment(self):
        workflow = (Path(__file__).resolve().parents[1] / ".github/workflows/hermes-app-launcher.yml").read_text()
        preflight, launch_job = workflow.split("  launch:\n", 1)
        self.assertNotIn("secrets.", preflight)
        self.assertIn("environment: rades-hermes-app-launcher", launch_job)
        self.assertIn("github.ref == 'refs/heads/ops/rades-hermes-launcher'", launch_job)
        self.assertEqual(workflow.count("secrets." + launch.APP_KEY_ENV), 1)
        self.assertEqual(workflow.count("persist-credentials: false"), 2)

    def test_environment_key_is_private_and_removed_before_installation(self):
        fixture = "synthetic private key material"
        paths = []

        def sign(path):
            paths.append(path)
            self.assertNotIn(launch.APP_KEY_ENV, os.environ)
            self.assertEqual(path.read_text(), fixture)
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            return "synthetic-app-jwt"

        def install(_jwt, _root, _hooks):
            self.assertFalse(paths[0].exists())

        with (patch.object(sys, "argv", ["launcher", "--actions-launch"]),
              patch.dict(os.environ, {launch.APP_KEY_ENV: fixture}), patch.object(launch, "actions_preflight"),
              patch.object(launch, "prepare_git"), patch.object(launch, "signed_app_jwt", side_effect=sign),
              patch.object(launch, "check_app"), patch.object(launch, "install_and_push", side_effect=install),
              patch.object(launch, "operational_run", return_value={}), patch.object(launch.signal, "signal"),
              patch("builtins.print") as output):
            old_umask = os.umask(0o077)
            try:
                self.assertEqual(launch.main(), 0)
            finally:
                os.umask(old_umask)
            self.assertNotIn(fixture, str(output.call_args_list))
        self.assertFalse(paths[0].parent.exists())

    def test_fast_forward_hook_refuses_unknown_predecessor_or_extra_ref(self):
        with tempfile.TemporaryDirectory() as directory:
            hook = launch.fast_forward_hook(Path(directory) / "hooks") / "pre-push"
            line = f"existing {launch.CANDIDATE} {launch.REF} {launch.PREVIOUS_CANDIDATE}\n"
            for value, accepted in ((line, True), (line * 2, False), ("", False),
                                    (line.replace(launch.REF, "refs/heads/main"), False),
                                    (line.replace(launch.PREVIOUS_CANDIDATE, "0" * 40), False)):
                with self.subTest(accepted=accepted, length=len(value)):
                    result = subprocess.run(["/bin/sh", str(hook)], input=value, text=True, check=False)
                    self.assertEqual(result.returncode == 0, accepted)

    def test_git_token_is_host_scoped_and_absent_from_arguments(self):
        token = "fake with spaces: fixture"
        with patch.object(launch.subprocess, "run") as invoke, patch.dict(os.environ, {"GIT_TRACE_CURL": "1"}):
            launch.git(["push", launch.REMOTE], Path("/dev/shm/session"), token=token)
        args, = invoke.call_args.args
        self.assertNotIn(token, " ".join(args))
        env = invoke.call_args.kwargs["env"]
        self.assertNotIn("GIT_TRACE_CURL", env)
        self.assertEqual(env["GIT_CONFIG_KEY_0"], "http." + launch.REMOTE + ".extraHeader")
        base64_value = env["GIT_CONFIG_VALUE_0"].removeprefix("Authorization: Basic ")
        self.assertEqual(base64.b64decode(base64_value).decode(), "x-access-token:" + token)

    def test_token_is_revoked_when_creation_fails_or_scope_drifts(self):
        for permissions, reason in (({"contents": "write", "metadata": "read"}, "workflows_write_required_stop"),
                                    ({"contents": "write", "actions": "write"}, "installed_token_scope_or_expiry")):
            expires = (datetime.now(timezone.utc) + timedelta(minutes=59)).isoformat()

            def replies(path, **_options):
                if path.endswith("/access_tokens"):
                    return {"token": "synthetic-app-token", "permissions": permissions, "expires_at": expires}
                if path == "/installation/repositories":
                    return {"total_count": 1, "repositories": [
                        {"id": launch.REPOSITORY_ID, "full_name": launch.REPOSITORY}]}
                if path == "/installation/token":
                    return None
                self.fail("unrecognized endpoint")

            with self.subTest(reason=reason), patch.object(launch, "api", side_effect=replies) as api:
                with patch.object(launch, "push", side_effect=launch.Refused("workflows_write_required_stop")):
                    with self.assertRaisesRegex(launch.Refused, reason):
                        launch.install_and_push("synthetic-app-jwt", None, None)
                first, last = api.call_args_list[0], api.call_args_list[-1]
                self.assertEqual(first.kwargs["payload"], {"repository_ids": [launch.REPOSITORY_ID],
                                                           "permissions": {"contents": "write"}})
                self.assertEqual(last.args, ("/installation/token",))
                self.assertEqual(last.kwargs, {"method": "DELETE", "credential": "synthetic-app-token"})

    def test_push_refuses_missing_workflows_without_retries(self):
        result = subprocess.CompletedProcess([], returncode=1, stdout=b"",
                    stderr=b"refusing to allow a GitHub App to create a workflow without workflows permission")
        with patch.object(launch, "require_previous_ref"), patch.object(launch, "git", return_value=result) as git:
            with self.assertRaisesRegex(launch.Refused, "workflows_write_required_stop"):
                launch.push(None, None, "synthetic-app-token")
            git.assert_called_once()
            args = git.call_args.args[0]
            self.assertEqual(args, ["push", "--porcelain", launch.REMOTE, f"{launch.CANDIDATE}:{launch.REF}"])

    def test_app_identity_rejects_new_permissions_and_events(self):
        app = {"id": launch.APP_ID, "slug": launch.APP_SLUG, "owner": {"login": launch.OWNER},
               "events": [], "permissions": {"contents": "write", "metadata": "read"}}
        installation = {"id": launch.INSTALLATION_ID, "app_id": launch.APP_ID,
                        "account": {"login": launch.OWNER}, "repository_selection": "selected",
                        "permissions": {"contents": "write", "metadata": "read"}}
        with patch.object(launch, "api", side_effect=lambda path, **_: app if path == "/app" else installation):
            launch.check_app("synthetic-app-jwt")
            app["events"] = ["push"]
            with self.assertRaisesRegex(launch.Refused, "app_or_installation_scope_mismatch"):
                launch.check_app("synthetic-app-jwt")
            app["events"] = []
            installation["permissions"]["workflows"] = "write"
            with self.assertRaisesRegex(launch.Refused, "app_or_installation_scope_mismatch"):
                launch.check_app("synthetic-app-jwt")

    def test_successful_push_is_not_repeated_while_the_ref_is_invisible(self):
        accepted = subprocess.CompletedProcess(
            [], returncode=0,
            stdout=f" \t{launch.CANDIDATE}:{launch.REF}\told..new\n".encode(), stderr=b"",
        )
        old = {"ref": launch.REF, "object": {"sha": launch.PREVIOUS_CANDIDATE}}
        with (patch.object(launch, "current_ref", return_value=old) as ref,
              patch.object(launch, "git", return_value=accepted) as git):
            launch.push(None, None, "synthetic-app-token")
            git.assert_called_once()
            ref.assert_called_once()

    def test_ref_read_only_wait_is_bounded_and_checks_the_exact_sha(self):
        exact = {"ref": launch.REF, "object": {"sha": launch.CANDIDATE}}
        old = {"ref": launch.REF, "object": {"sha": launch.PREVIOUS_CANDIDATE}}
        with (patch.object(launch, "current_ref", side_effect=[old, exact]) as ref,
              patch.object(launch.time, "sleep") as sleep):
            launch.verify_qualification_ref()
            self.assertEqual(ref.call_count, 2)
            sleep.assert_called_once_with(4)
        with (patch.object(launch, "current_ref", return_value=None) as ref,
              patch.object(launch.time, "sleep") as sleep):
            with self.assertRaisesRegex(launch.Refused, "qualification_ref_not_yet_reported"):
                launch.verify_qualification_ref()
            self.assertEqual(ref.call_count, 8)
            self.assertEqual(sleep.call_count, 7)

    def test_previous_qualification_requires_the_independent_failed_run_and_cleanup(self):
        app = {"login": launch.APP_SLUG + "[bot]"}
        run = {"id": launch.PREVIOUS_RUN, "head_sha": launch.PREVIOUS_CANDIDATE,
               "head_branch": launch.BRANCH, "path": ".github/workflows/" + launch.WORKFLOW,
               "event": "push", "repository": {"full_name": launch.REPOSITORY},
               "actor": app, "triggering_actor": app, "run_attempt": 1, "status": "completed",
               "conclusion": "failure"}
        cleanup = {"name": "Remove candidate and any remaining qualification unit", "conclusion": "success"}
        jobs = {"jobs": [{"name": "qualify", "conclusion": "failure", "steps": [
            {"name": "Verify the required independent approval for the measured candidate", "conclusion": "success"},
            {"name": "Qualify a real isolated turn with cancellation and recovery", "conclusion": "failure"},
            cleanup,
        ]}]}
        with patch.object(launch, "api", side_effect=[run, jobs]) as github:
            launch.verify_previous_qualification("synthetic-workflow-read-token")
            self.assertTrue(all(call.kwargs == {"credential": "synthetic-workflow-read-token"}
                                for call in github.call_args_list))
        cleanup["conclusion"] = "failure"
        with patch.object(launch, "api", side_effect=[run, jobs]):
            with self.assertRaisesRegex(launch.Refused, "previous_qualification_cleanup_unverified"):
                launch.verify_previous_qualification()
        with patch.object(launch, "api", return_value={**run, "status": "in_progress"}):
            with self.assertRaisesRegex(launch.Refused, "previous_qualification_not_reconciled"):
                launch.verify_previous_qualification()

    def test_push_rejects_an_unexpected_current_ref_without_invoking_git(self):
        for ref in (None, {"ref": launch.REF, "object": {"sha": launch.CANDIDATE}}):
            with (patch.object(launch, "current_ref", return_value=ref),
                  patch.object(launch, "git") as git):
                with self.assertRaisesRegex(launch.Refused, "qualification_predecessor_mismatch"):
                    launch.push(None, None, "synthetic-app-token")
                git.assert_not_called()

    def test_inspection_refuses_wrong_sha_before_listing_runs(self):
        with (patch.object(launch, "current_ref", return_value={"ref": launch.REF, "object": {"sha": "a" * 40}}),
              patch.object(launch, "api") as github):
            with self.assertRaisesRegex(launch.Refused, "qualification_ref_verification_failed"):
                launch.operational_run()
            github.assert_not_called()

    def test_run_must_be_started_and_triggered_by_the_app(self):
        creator = launch.APP_SLUG + "[bot]"
        run = {"id": 8, "run_attempt": 1, "event": "push", "head_sha": launch.CANDIDATE,
               "head_branch": launch.BRANCH, "repository": {"full_name": launch.REPOSITORY},
               "actor": {"login": creator}, "triggering_actor": {"login": creator}}
        ref = {"ref": launch.REF, "object": {"sha": launch.CANDIDATE}}
        with (patch.object(launch, "current_ref", return_value=ref),
              patch.object(launch, "api", return_value={"workflow_runs": [run]})):
            self.assertEqual(launch.operational_run()["initiator"], creator)
            run["triggering_actor"]["login"] = launch.OWNER
            with self.assertRaisesRegex(launch.Refused, "run_actor_independence_unverified"):
                launch.operational_run()


if __name__ == "__main__":
    unittest.main()
