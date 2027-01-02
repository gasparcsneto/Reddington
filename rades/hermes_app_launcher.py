"""Launch the single approved Hermes commit as the dedicated GitHub App."""

import argparse
import base64
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode
from urllib.request import HTTPRedirectHandler, Request, build_opener

from rades import hermes_ruleset_attestation as attest

REPOSITORY = "gasparcsneto/Reddington"
REPOSITORY_ID = 1495832542
PREVIOUS_CANDIDATE = "323a8e60139cd2e90086f150ae2f8b9473bcb278"
PREVIOUS_RUN = 53224576980
CANDIDATE = "973ad4008b163efb6624846060e364ef112cfbaa"
CANDIDATE_PR = 456
BRANCH = "test/rades-hermes-qualification"
REF = "refs/heads/" + BRANCH
WORKFLOW = "hermes-qualification.yml"
OWNER = "gasparcsneto"
ENVIRONMENT = "rades-hermes-approved"
LAUNCHER_ENVIRONMENT = "rades-hermes-app-launcher"
LAUNCHER_ENVIRONMENT_ID = 32907881148
QUALIFICATION_ENVIRONMENT_ID = 32900019983
LAUNCHER_WORKFLOW = ".github/workflows/hermes-app-launcher.yml"
REVIEW_ISSUE = 452
EXPECTED_BYPASS = [{"actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "always"}]
LAUNCHER_BRANCH = "ops/rades-hermes-launcher"
LAUNCHER_REVIEW_BRANCH = "fix/rades-hermes-launcher-runtime-mount"
LAUNCHER_RULESET = 31059138
APP_KEY_ENV = "RADES_HERMES_APP_PRIVATE_KEY"
RULESET_READ_TOKEN_ENV = "RADES_HERMES_RULESET_READ_TOKEN"
APPROVED_SHA_ENV = "RADES_HERMES_LAUNCHER_APPROVED_SHA"
PROTECTED_REFS = ("refs/heads/main", "refs/heads/consolidate/v0.1-editor", "refs/heads/" + LAUNCHER_BRANCH)
REQUIRED_RULES = {"creation", "update", "deletion", "non_fast_forward"}
APP_ID = 6500354
APP_SLUG = "reddington-rades-hermes-qualifier"
INSTALLATION_ID = 200323986
REMOTE = "https://github.com/" + REPOSITORY + ".git"
API = "https://api.github.com"
REPO_API = "/repos/" + REPOSITORY
CI_RUNS = {53225509269: "pull_request", 53225484498: "push"}
PERMISSIONS = {"contents": "write", "metadata": "read"}
MAX_RESPONSE = 2 * 1024 * 1024


class Refused(RuntimeError):
    """A fixed diagnostic that is safe to print in task output."""


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):
        return None


def api(path, *, method="GET", credential=None, payload=None, allowed=()):
    headers = {"Accept": "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28"}
    if credential:
        headers["Authorization"] = "Bearer " + credential
    if payload is not None:
        headers["Content-Type"] = "application/json"
    request = Request(API + path, headers=headers, method=method,
                      data=json.dumps(payload).encode() if payload is not None else None)
    try:
        with build_opener(NoRedirect()).open(request, timeout=15) as response:
            data = response.read(MAX_RESPONSE + 1)
    except HTTPError as error:
        if error.code in allowed:
            return None
        reason = ("github_rate_limit" if error.code == 403 and error.headers.get("X-RateLimit-Remaining") == "0"
                  else f"github_request_http_{error.code}")
        raise Refused(reason) from None
    except (URLError, TimeoutError):
        raise Refused("github_request_unavailable") from None
    if len(data) > MAX_RESPONSE:
        raise Refused("github_response_limit")
    return json.loads(data) if data else None


def current_ref(read_token=None):
    try:
        return api(REPO_API + "/git/ref/" + REF.removeprefix("refs/"),
                   credential=read_token, allowed=(404,))
    except Refused as error:
        raise Refused(f"qualification_ref_{error}") from None


def require_previous_ref(read_token=None):
    ref = current_ref(read_token)
    if not ref or ref["ref"] != REF or ref["object"]["sha"] != PREVIOUS_CANDIDATE:
        raise Refused("qualification_predecessor_mismatch")


def verify_previous_qualification(read_token=None):
    path = REPO_API + f"/actions/runs/{PREVIOUS_RUN}"
    try:
        run = api(path, credential=read_token)
    except Refused as error:
        raise Refused(f"previous_qualification_run_{error}") from None
    app_actor = APP_SLUG + "[bot]"
    if (run["id"] != PREVIOUS_RUN or run["head_sha"] != PREVIOUS_CANDIDATE
            or run["head_branch"] != BRANCH or run["path"] != ".github/workflows/" + WORKFLOW
            or run["event"] != "push" or run["repository"]["full_name"] != REPOSITORY
            or run["actor"]["login"] != app_actor or run["triggering_actor"]["login"] != app_actor
            or run["run_attempt"] != 1 or run["status"] != "completed" or run["conclusion"] != "failure"):
        raise Refused("previous_qualification_not_reconciled")
    try:
        jobs = api(path + "/attempts/1/jobs", credential=read_token)["jobs"]
    except Refused as error:
        raise Refused(f"previous_qualification_jobs_{error}") from None
    qualifications = [job for job in jobs if job["name"] == "qualify"]
    if len(qualifications) != 1 or qualifications[0]["conclusion"] != "failure":
        raise Refused("previous_qualification_not_reconciled")
    steps = {step["name"]: step["conclusion"] for step in qualifications[0]["steps"]}
    if (steps.get("Verify the required independent approval for the measured candidate") != "success"
            or steps.get("Qualify a real isolated turn with cancellation and recovery") != "failure"
            or steps.get("Remove candidate and any remaining qualification unit") != "success"):
        raise Refused("previous_qualification_cleanup_unverified")


def preflight(read_token=None, *, hosted=False):
    require_previous_ref(read_token)
    verify_previous_qualification(read_token)
    try:
        pr = api(REPO_API + f"/pulls/{CANDIDATE_PR}", credential=read_token)
    except Refused as error:
        raise Refused(f"candidate_pr_{error}") from None
    if (pr.get("state") != "open" or not pr.get("draft") or pr["head"]["sha"] != CANDIDATE
            or pr["head"]["repo"]["full_name"] != REPOSITORY):
        raise Refused("unexpected_candidate")
    for run_id, event in CI_RUNS.items():
        try:
            run = api(REPO_API + f"/actions/runs/{run_id}", credential=read_token)
        except Refused as error:
            raise Refused(f"candidate_ci_{error}") from None
        if (run["head_sha"] != CANDIDATE or run["event"] != event
                or run["repository"]["full_name"] != REPOSITORY
                or run["status"] != "completed" or run["conclusion"] != "success"):
            raise Refused("candidate_ci_unverified")
    if hosted:
        # The mandatory hosted attestation verifies both live environments and effective rules.
        return {"candidate": CANDIDATE, "qualification_ref": REF}
    path = REPO_API + "/environments/" + ENVIRONMENT
    environment = api(path)
    reviewers = [rule for rule in environment.get("protection_rules", []) if rule.get("type") == "required_reviewers"]
    expected_owner = [("User", OWNER)]
    if (len(reviewers) != 1 or reviewers[0].get("prevent_self_review") is not True
            or [(entry["type"], entry["reviewer"].get("login")) for entry in reviewers[0]["reviewers"]] != expected_owner
            or environment.get("can_admins_bypass") is not False
            or environment.get("deployment_branch_policy") != {"protected_branches": False, "custom_branch_policies": True}):
        raise Refused("environment_protection_mismatch")
    branch_policies = api(path + "/deployment-branch-policies")["branch_policies"]
    if len(branch_policies) != 1 or branch_policies[0]["name"] != BRANCH or branch_policies[0].get("type", "branch") != "branch":
        raise Refused("environment_branch_mismatch")
    main = api(REPO_API + "/branches/main")
    return {"candidate": CANDIDATE, "qualification_ref": REF, "main_protected": main["protected"],
            "main_rules": len(api(REPO_API + "/rules/branches/main")),
            "qualification_rules": len(api(REPO_API + "/rules/branches/" + BRANCH.replace("/", "%2F"))),
            "environment_verified": True}


def environment_policy(name, identifier, branch, prevent_self_review):
    path = REPO_API + "/environments/" + name
    environment = api(path)
    policies = api(path + "/deployment-branch-policies")["branch_policies"]
    reviews = [rule for rule in environment["protection_rules"] if rule["type"] == "required_reviewers"]
    if (environment["id"] != identifier or environment["name"] != name
            or environment["can_admins_bypass"] is not False
            or environment["deployment_branch_policy"] != {"protected_branches": False, "custom_branch_policies": True}
            or sorted(rule["type"] for rule in environment["protection_rules"]) != ["branch_policy", "required_reviewers"]
            or len(policies) != 1 or policies[0]["name"] != branch or policies[0]["type"] != "branch"
            or len(reviews) != 1 or reviews[0]["prevent_self_review"] is not prevent_self_review
            or [(entry["type"], entry["reviewer"]["login"], entry["reviewer"]["id"])
                for entry in reviews[0]["reviewers"]] != [("User", OWNER, attest.OWNER_ID)]):
        raise Refused("launcher_environment_mismatch")
    return {"id": identifier, "name": name, "branch": branch, "branch_policy_id": policies[0]["id"],
            "rule_ids": sorted(rule["id"] for rule in environment["protection_rules"]),
            "updated_at": attest.timestamp(environment["updated_at"]).isoformat(),
            "prevent_self_review": prevent_self_review, "can_admins_bypass": False, "reviewer_id": attest.OWNER_ID}


def launcher_policies(read_token=None):
    ruleset = api(REPO_API + f"/rulesets/{LAUNCHER_RULESET}", credential=read_token)
    refs = ruleset["conditions"]["ref_name"]
    rules = sorted(ruleset["rules"], key=lambda item: item["type"])
    if (ruleset["id"] != LAUNCHER_RULESET or ruleset["source"] != REPOSITORY
            or ruleset["target"] != "branch" or ruleset["enforcement"] != "active"
            or refs["exclude"] != [] or set(refs["include"]) != set(PROTECTED_REFS)
            or {rule["type"] for rule in rules} != REQUIRED_RULES or len(rules) != len(REQUIRED_RULES)):
        raise Refused("launcher_ruleset_mismatch")
    effective = api(REPO_API + "/rules/branches/" + LAUNCHER_BRANCH.replace("/", "%2F"), credential=read_token)
    if not REQUIRED_RULES <= {rule["type"] for rule in effective if rule["ruleset_id"] == LAUNCHER_RULESET}:
        raise Refused("launcher_effective_rules_mismatch")
    bypass = ruleset.get("bypass_actors")
    if "bypass_actors" in ruleset and bypass != EXPECTED_BYPASS:
        raise Refused("launcher_bypass_mismatch")
    policies = {
        "ruleset": {"id": LAUNCHER_RULESET, "source": REPOSITORY, "target": "branch", "enforcement": "active",
                    "revision": attest.timestamp(ruleset["updated_at"]).isoformat(),
                    "refs": sorted(refs["include"]), "excluded_refs": refs["exclude"], "rules": rules},
        "environments": [environment_policy(LAUNCHER_ENVIRONMENT, LAUNCHER_ENVIRONMENT_ID, LAUNCHER_BRANCH, False),
                         environment_policy(ENVIRONMENT, QUALIFICATION_ENVIRONMENT_ID, BRANCH, True)],
    }
    return policies, bypass


def attestation_binding(run_id, read_token=None):
    try:
        run = api(REPO_API + f"/actions/runs/{run_id}", credential=read_token)
    except Refused as error:
        raise Refused(f"launcher_run_{error}") from None
    branch = run["head_branch"]
    sha = run["head_sha"]
    if (run["id"] != run_id or type(run["run_attempt"]) is not int or run["run_attempt"] <= 0
            or run["path"] != LAUNCHER_WORKFLOW or run["event"] != "push"
            or run["repository"]["full_name"] != REPOSITORY or run["head_repository"]["full_name"] != REPOSITORY
            or branch not in (LAUNCHER_BRANCH, LAUNCHER_REVIEW_BRANCH) or not re.fullmatch(r"[a-f0-9]{40}", sha)
            or run["actor"]["id"] != attest.OWNER_ID or run["triggering_actor"]["id"] != attest.OWNER_ID):
        raise Refused("administrative_attestation_run_binding")
    return ({"repository": REPOSITORY, "launcher_sha": sha, "launcher_ref": "refs/heads/" + branch,
             "run_id": run_id, "run_attempt": run["run_attempt"]}, attest.timestamp(run["created_at"]))


def administrative_attestation(run_id):
    if os.environ.get("GITHUB_ACTIONS") == "true":
        raise Refused("administrative_attestation_requires_cloud_authority")
    binding, _ = attestation_binding(run_id)
    head = git(["rev-parse", "HEAD"], Path.cwd())
    if head.returncode or head.stdout.strip() != binding["launcher_sha"].encode("ascii"):
        raise Refused("administrative_attestation_checkout_mismatch")
    policies, bypass = launcher_policies()
    if bypass != EXPECTED_BYPASS:
        raise Refused("administrative_bypass_list_unavailable")
    return attest.render(binding, policies, bypass)


def hosted_attestation(binding, run_created, read_token):
    start = time.monotonic()
    endpoint = REPO_API + f"/issues/{REVIEW_ISSUE}/comments?per_page=100&"
    while time.monotonic() - start < 240:
        now = datetime.now(timezone.utc)
        query = urlencode({"since": (now - attest.MAX_AGE).isoformat()})
        try:
            comments = api(endpoint + query, credential=read_token)
        except Refused as error:
            raise Refused(f"administrative_attestation_comments_{error}") from None
        result = attest.matching_attestation(comments, binding, datetime.now(timezone.utc), run_created)
        if result is not None:
            record, comment_id = result
            try:
                current, observed_bypass = launcher_policies(read_token)
            except Refused as error:
                raise Refused(f"administrative_attestation_live_policies_{error}") from None
            attest.verify_policies(record, current, observed_bypass, EXPECTED_BYPASS)
            if attest.matching_attestation(comments, binding, datetime.now(timezone.utc), run_created) is not None:
                return comment_id
        time.sleep(12)
    raise Refused("administrative_attestation_required")


def verify_launcher_ci(sha, read_token=None):
    query = urlencode({"head_sha": sha, "event": "pull_request", "branch": LAUNCHER_REVIEW_BRANCH, "per_page": 25})
    endpoint = REPO_API + "/actions/workflows/phase-0.yml/runs?" + query
    try:
        runs = api(endpoint, credential=read_token)["workflow_runs"]
    except Refused as error:
        raise Refused(f"launcher_ci_{error}") from None
    if not any(run["head_sha"] == sha and run["head_branch"] == LAUNCHER_REVIEW_BRANCH
               and run["event"] == "pull_request" and run["repository"]["full_name"] == REPOSITORY
               and run["head_repository"]["full_name"] == REPOSITORY and run["status"] == "completed"
               and run["conclusion"] == "success" for run in runs):
        raise Refused("launcher_exact_ci_unverified")


def actions_preflight(launching, read_token=None):
    ref = os.environ.get("GITHUB_REF", "")
    sha = os.environ.get("GITHUB_SHA", "")
    allowed_refs = {"refs/heads/" + LAUNCHER_BRANCH}
    if not launching:
        allowed_refs.add("refs/heads/" + LAUNCHER_REVIEW_BRANCH)
    context = {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted", "GITHUB_EVENT_NAME": "push",
               "GITHUB_REPOSITORY": REPOSITORY, "GITHUB_ACTOR": OWNER, "GITHUB_TRIGGERING_ACTOR": OWNER,
               "GITHUB_WORKFLOW_REF": f"{REPOSITORY}/.github/workflows/hermes-app-launcher.yml@{ref}",
               "GITHUB_WORKFLOW_SHA": sha, "GITHUB_JOB": "launch" if launching else "preflight"}
    if (any(os.environ.get(key) != value for key, value in context.items()) or ref not in allowed_refs
            or not re.fullmatch(r"[a-f0-9]{40}", sha)):
        raise Refused("launcher_context_mismatch")
    head = git(["rev-parse", "HEAD"], Path.cwd())
    if head.returncode or head.stdout.strip() != sha.encode("ascii"):
        raise Refused("launcher_checkout_mismatch")
    if launching and os.environ.get(APPROVED_SHA_ENV) != sha:
        raise Refused("launcher_sha_not_approved")
    run_id = int(os.environ["GITHUB_RUN_ID"])
    if read_token is None:
        read_token = os.environ.pop(RULESET_READ_TOKEN_ENV, None)
    binding, created = attestation_binding(run_id, read_token)
    if binding != {"repository": REPOSITORY, "launcher_sha": sha, "launcher_ref": ref,
                   "run_id": run_id, "run_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"])}:
        raise Refused("administrative_attestation_run_binding")
    if ref == "refs/heads/" + LAUNCHER_BRANCH:
        verify_launcher_ci(sha, read_token)
    result = preflight(read_token, hosted=True)
    comment_id = hosted_attestation(binding, created, read_token)
    return {**result, "environment_verified": True, "launcher_sha": sha, "launcher_ruleset": LAUNCHER_RULESET,
            "launcher_environment": LAUNCHER_ENVIRONMENT, "launcher_ref": ref,
            "administrative_attestation_comment": comment_id}


def blob(value):
    return base64.urlsafe_b64encode(value).rstrip(b"=")


def signed_app_jwt(path):
    parent = path.parent.stat()
    if (path.resolve(strict=True) != path or not path.is_relative_to("/dev/shm")
            or parent.st_uid != os.getuid() or stat.S_IMODE(parent.st_mode) != 0o700):
        raise Refused("private_key_directory_required")
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as key:
        info = os.fstat(key.fileno())
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_nlink != 1
                or stat.S_IMODE(info.st_mode) not in {0o400, 0o600} or not 0 < info.st_size <= 65_536):
            raise Refused("private_key_permissions_required")
        now = int(time.time())
        claims = json.dumps({"iss": str(APP_ID), "iat": now - 60, "exp": now + 240}, separators=(",", ":")).encode()
        message = blob(b'{"alg":"RS256","typ":"JWT"}') + b"." + blob(claims)
        signed = subprocess.run(["/usr/bin/openssl", "dgst", "-sha256", "-sign", f"/proc/self/fd/{key.fileno()}",
                                 "-passin", "pass:"], input=message, capture_output=True,
                                pass_fds=(key.fileno(),), timeout=8, check=False, env={"PATH": "/usr/bin:/bin"})
    if signed.returncode or not signed.stdout:
        raise Refused("app_jwt_signing_failed")
    return (message + b"." + blob(signed.stdout)).decode("ascii")


def narrow_permissions(values):
    return values.get("contents") == "write" and all(PERMISSIONS.get(key) == value for key, value in values.items())


def check_app(jwt):
    app = api("/app", credential=jwt)
    installation = api(f"/app/installations/{INSTALLATION_ID}", credential=jwt)
    if (app["id"] != APP_ID or app["slug"] != APP_SLUG or app["owner"]["login"] != OWNER
            or app.get("events") != [] or app.get("public") is True or not narrow_permissions(app["permissions"])
            or installation["id"] != INSTALLATION_ID or installation["app_id"] != APP_ID
            or installation["account"]["login"] != OWNER or installation["repository_selection"] != "selected"
            or installation.get("suspended_at") or not narrow_permissions(installation["permissions"])):
        raise Refused("app_or_installation_scope_mismatch")


def git(args, root, *, token=None, hooks=None):
    forwarded = {key: value for key, value in os.environ.items() if key.lower() in {
        "http_proxy", "https_proxy", "no_proxy", "ssl_cert_file", "ssl_cert_dir", "curl_ca_bundle"}}
    forwarded.update({"PATH": "/usr/bin:/bin", "LC_ALL": "C", "GIT_CONFIG_NOSYSTEM": "1",
                      "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_TERMINAL_PROMPT": "0"})
    if token is not None:
        basic = base64.b64encode(("x-access-token:" + token).encode()).decode()
        forwarded.update({"GIT_CONFIG_COUNT": "1", "GIT_CONFIG_KEY_0": "http." + REMOTE + ".extraHeader",
                          "GIT_CONFIG_VALUE_0": "Authorization: Basic " + basic})
    options = ["-c", "credential.helper=", "-c", "http.followRedirects=false", "-c", f"core.hooksPath={hooks or '/dev/null'}"]
    return subprocess.run(["/usr/bin/git", *options, *args], cwd=root, capture_output=True,
                          env=forwarded, timeout=80, check=False)


def fast_forward_hook(directory):
    directory.mkdir(mode=0o700)
    hook = directory / "pre-push"
    hook.write_text("#!/bin/sh\n"
                    "IFS=' ' read -r local sha ref old || exit 1\n"
                    f"[ \"$sha\" = '{CANDIDATE}' ] && [ \"$ref\" = '{REF}' ] && "
                    f"[ \"$old\" = '{PREVIOUS_CANDIDATE}' ] || exit 1\n"
                    "if IFS= read -r extra; then exit 1; fi\n")
    hook.chmod(0o700)
    return directory


def prepare_git(root):
    if (git(["init", "--bare", "--template=", "-q"], root).returncode
            or git(["fetch", "--no-tags", "--depth=8", REMOTE, CANDIDATE], root).returncode
            or git(["cat-file", "-t", CANDIDATE], root).stdout != b"commit\n"):
        raise Refused("approved_commit_fetch_failed")
    if git(["merge-base", "--is-ancestor", PREVIOUS_CANDIDATE, CANDIDATE], root).returncode:
        raise Refused("qualification_push_not_fast_forward")
    return fast_forward_hook(root / "private-hooks")


def push(root, hooks, token):
    require_previous_ref(token)
    result = git(["push", "--porcelain", REMOTE, f"{CANDIDATE}:{REF}"], root, token=token, hooks=hooks)
    if result.returncode:
        reason = result.stderr.lower() + result.stdout.lower()
        if b"without" in reason and b"workflow" in reason and b"permission" in reason:
            raise Refused("workflows_write_required_stop")
        raise Refused("qualification_push_refused")
    records = [line for line in result.stdout.splitlines() if b"\t" in line]
    if len(records) != 1 or not records[0].startswith(f" \t{CANDIDATE}:{REF}\t".encode()):
        raise Refused("qualification_ref_update_unconfirmed")


def install_and_push(jwt, root, hooks):
    token = None
    try:
        issued = api(f"/app/installations/{INSTALLATION_ID}/access_tokens", method="POST", credential=jwt,
                     payload={"repository_ids": [REPOSITORY_ID], "permissions": {"contents": "write"}})
        token = issued["token"]
        expiry = datetime.fromisoformat(issued["expires_at"].replace("Z", "+00:00"))
        seconds = (expiry - datetime.now(timezone.utc)).total_seconds()
        if not 0 < seconds <= 3660 or not narrow_permissions(issued["permissions"]):
            raise Refused("installed_token_scope_or_expiry")
        repositories = api("/installation/repositories", credential=token)
        if (repositories["total_count"] != 1 or len(repositories["repositories"]) != 1
                or repositories["repositories"][0]["id"] != REPOSITORY_ID
                or repositories["repositories"][0]["full_name"] != REPOSITORY):
            raise Refused("installed_token_repository_scope")
        push(root, hooks, token)
    finally:
        if token:
            try:
                api("/installation/token", method="DELETE", credential=token)
            except Refused:
                raise Refused("token_revocation_unconfirmed_check_app_key_and_expiry") from None


def verify_qualification_ref(read_token=None):
    for attempt in range(8):
        ref = current_ref(read_token)
        if ref is not None:
            sha = ref["object"]["sha"]
            if ref["ref"] != REF or sha not in {PREVIOUS_CANDIDATE, CANDIDATE}:
                raise Refused("qualification_ref_verification_failed")
            if sha == CANDIDATE:
                return
        if attempt < 7:
            time.sleep(4)
    raise Refused("qualification_ref_not_yet_reported")


def operational_run(read_token=None):
    verify_qualification_ref(read_token)
    query = urlencode({"head_sha": CANDIDATE, "branch": BRANCH, "event": "push", "per_page": 10})
    endpoint = REPO_API + f"/actions/workflows/{WORKFLOW}/runs?" + query
    for _ in range(8):
        try:
            runs = api(endpoint, credential=read_token, allowed=(404,))
        except Refused:
            raise Refused("qualification_run_check_unavailable") from None
        candidates = [] if not runs else [r for r in runs["workflow_runs"] if r["head_sha"] == CANDIDATE and r["head_branch"] == BRANCH]
        if candidates:
            if len(candidates) != 1:
                raise Refused("ambiguous_operational_run")
            run = candidates[0]
            expected = APP_SLUG + "[bot]"
            if (run["event"] != "push" or run["repository"]["full_name"] != REPOSITORY
                    or run["actor"]["login"] != expected or run["triggering_actor"]["login"] != expected):
                raise Refused("run_actor_independence_unverified")
            return {"status": "run_created", "run": run["id"], "attempt": run["run_attempt"],
                    "initiator": expected, "approver": OWNER, "candidate": CANDIDATE}
        time.sleep(4)
    raise Refused("qualification_run_not_yet_reported")


def interrupted(_signum, _frame):
    raise InterruptedError("launcher interrupted")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--preflight", action="store_true")
    modes.add_argument("--inspect-run", action="store_true")
    modes.add_argument("--actions-preflight", action="store_true")
    modes.add_argument("--actions-launch", action="store_true")
    modes.add_argument("--administrative-attestation", type=int, metavar="RUN_ID")
    args = parser.parse_args()
    os.umask(0o077)
    signal.signal(signal.SIGTERM, interrupted)
    pem = os.environ.pop(APP_KEY_ENV, "")
    try:
        if args.administrative_attestation is not None:
            print(administrative_attestation(args.administrative_attestation))
            return 0
        if args.inspect_run:
            print(json.dumps(operational_run(), sort_keys=True))
            return 0
        if args.preflight or args.actions_preflight:
            result = preflight() if args.preflight else actions_preflight(launching=False)
            print(json.dumps(result, sort_keys=True))
            return 0
        read_token = os.environ.pop(RULESET_READ_TOKEN_ENV, None)
        actions_preflight(launching=True, read_token=read_token)
        if not pem or len(pem) > 65_536:
            raise Refused("launcher_environment_key_unavailable")
        with tempfile.TemporaryDirectory(prefix="rades-hermes-git.", dir="/dev/shm") as directory:
            root = Path(directory)
            hooks = prepare_git(root)
            key_file = root / "app.pem"
            try:
                with key_file.open("x", encoding="ascii") as handle:
                    handle.write(pem)
                del pem
                jwt = signed_app_jwt(key_file)
            finally:
                key_file.unlink(missing_ok=True)
            check_app(jwt)
            install_and_push(jwt, root, hooks)
        print(json.dumps({"status": "push_accepted_token_revoked", "candidate": CANDIDATE, "ref": REF}, sort_keys=True))
        run = operational_run(read_token)
        print(json.dumps({"status": "ref_updated_token_revoked", "candidate": CANDIDATE, "ref": REF}, sort_keys=True))
        print(json.dumps(run, sort_keys=True))
        return 0
    except (Refused, attest.InvalidAttestation) as error:
        print(json.dumps({"status": "blocked", "reason": str(error)}))
    except (KeyError, TypeError, ValueError, OSError, subprocess.SubprocessError) as error:
        print(json.dumps({"status": "blocked", "reason": type(error).__name__}))
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
