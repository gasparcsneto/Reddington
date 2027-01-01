"""Require independent GitHub Environment review before a hosted Hermes run."""

import argparse
import json
import os
from pathlib import Path
import re
import urllib.request

from integrations.acp_manifest import read_manifest
from rades.hermes_rebuild import EVIDENCE, sha

REPOSITORY = "gasparcsneto/Reddington"
OWNER = "gasparcsneto"
ENVIRONMENT = "rades-hermes-approved"
REF = "test/rades-hermes-qualification"
WORKFLOW = ".github/workflows/hermes-qualification.yml"
HEX = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")


class NotApproved(ValueError):
    """A fixed, log-safe reason for keeping the operational gate closed."""


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *arguments, **options):
        return None


def api(token, path):
    request = urllib.request.Request(
        "https://api.github.com/repos/" + REPOSITORY + path,
        headers={"Authorization": "Bearer " + token, "Accept": "application/vnd.github+json",
                 "X-GitHub-Api-Version": "2022-11-28"},
    )
    with urllib.request.build_opener(NoRedirect()).open(request, timeout=15) as response:
        data = response.read(2 * 1024 * 1024 + 1)
    if len(data) > 2 * 1024 * 1024:
        raise NotApproved("github_response_limit")
    return json.loads(data)


def review_comment(head, run_id, attempt, manifest, archive):
    return (
        f"RADES-HERMES approve repo={REPOSITORY} sha={head} run={run_id} "
        f"attempt={attempt} manifest={manifest} archive={archive} notices=reviewed signals=reviewed"
    )


def verify_review(run, environment, reviews, head, run_id, attempt, manifest, archive):
    if (not COMMIT.fullmatch(head) or not HEX.fullmatch(manifest) or not HEX.fullmatch(archive)
            or type(run_id) is not int or run_id <= 0 or type(attempt) is not int or attempt <= 0):
        raise NotApproved("candidate_binding")
    if (run.get("id") != run_id or run.get("run_attempt") != attempt
            or run.get("head_sha") != head or run.get("head_branch") != REF
            or run.get("repository", {}).get("full_name") != REPOSITORY
            or run.get("head_repository", {}).get("full_name") != REPOSITORY
            or run.get("event") != "push" or run.get("path") != WORKFLOW):
        raise NotApproved("workflow_binding")
    actors = [run.get(key, {}).get("login") for key in ("actor", "triggering_actor")]
    if any(not login or login.casefold() == OWNER for login in actors):
        raise NotApproved("reviewer_not_independent")
    rules = environment.get("protection_rules", [])
    environment_id = environment.get("id")
    if (environment.get("name") != ENVIRONMENT
            or type(environment_id) is not int or environment_id <= 0
            or not any(rule.get("type") == "required_reviewers" and rule.get("prevent_self_review") is True
                       and any(entry.get("type") == "User"
                               and entry.get("reviewer", {}).get("login", "").casefold() == OWNER
                               for entry in rule.get("reviewers", []))
                       for rule in rules)):
        raise NotApproved("review_protection")
    comment = review_comment(head, run_id, attempt, manifest, archive)
    matching = [
        review for review in reviews
        if review.get("comment") == comment
        and review.get("user", {}).get("login", "").casefold() == OWNER
        and any(item.get("name") == ENVIRONMENT and item.get("id") == environment_id
                for item in review.get("environments", []))
    ]
    if len(matching) != 1 or matching[0].get("state") != "approved":
        raise NotApproved("independent_review_missing")


def require_eligibility():
    lock = json.loads((EVIDENCE / "hermes-rebuild-notices.lock.json").read_bytes())
    if lock["missing_notices"]:
        raise NotApproved("required_notices_pending")
    if lock["qualification_blockers"]:
        raise NotApproved("attribution_review_pending")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-only", action="store_true")
    parser.add_argument("--evidence", type=Path)
    parser.add_argument("--manifest", type=Path)
    parser.add_argument("--archive", type=Path)
    args = parser.parse_args()
    files = (args.evidence, args.manifest, args.archive)
    if (args.check_only and any(files)) or (not args.check_only and not all(files)):
        parser.error("use --check-only or provide all three candidate paths")
    try:
        require_eligibility()
        if args.check_only:
            print(json.dumps({"status": "eligible_for_independent_review"}))
            return 0
        evidence = json.loads(args.evidence.read_bytes())
        if evidence.get("missing_notices") != []:
            raise NotApproved("required_notices_pending")
        if (evidence["status"] != "candidate_rebuilt_unapproved"
                or any(path.is_symlink() or not path.is_file() for path in (args.manifest, args.archive))):
            raise NotApproved("candidate_files")
        manifest, archive = sha(args.manifest), sha(args.archive)
        if (manifest, archive) != (evidence["manifest_sha256"], evidence["archive_sha256"]):
            raise NotApproved("candidate_digest")
        read_manifest(args.manifest, manifest)
        if (os.environ["GITHUB_REPOSITORY"] != REPOSITORY
                or os.environ["GITHUB_REF"] != "refs/heads/" + REF
                or os.environ["RUNNER_ENVIRONMENT"] != "github-hosted"):
            raise NotApproved("runner_binding")
        run_id = int(os.environ["GITHUB_RUN_ID"])
        attempt = int(os.environ["GITHUB_RUN_ATTEMPT"])
        token = os.environ["GH_TOKEN"]
        run = api(token, f"/actions/runs/{run_id}")
        env = api(token, "/environments/" + ENVIRONMENT)
        reviews = api(token, f"/actions/runs/{run_id}/approvals")
        verify_review(run, env, reviews, os.environ["GITHUB_SHA"], run_id, attempt, manifest, archive)
    except Exception as error:
        code = str(error) if isinstance(error, NotApproved) else type(error).__name__
        print(json.dumps({"status": "approval_unavailable", "code": code}))
        return 1
    print(json.dumps({"status": "independently_approved", "manifest_sha256": manifest,
                      "archive_sha256": archive, "run": run_id, "attempt": attempt}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
