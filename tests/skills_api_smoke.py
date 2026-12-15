"""Exercise the skill registry through real authenticated loopback HTTP requests."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary

SKILL = "outline-notes"
REVISIONS = "/api/skills/revisions"
DRAFTS = REVISIONS + "?expected_head="
PUBLICATIONS = "/api/skills/publications"
EVENTS = "/api/skills/events"
GRANT = f"/api/skills/grants/alpha/{SKILL}"
CATALOG = "/api/agents/alpha/skills"
READ = CATALOG + "/read"
FIXTURE = (Path(__file__).with_name("fixtures") / "skill-package-v1.json").read_bytes()
FIXTURE_DIGEST = "64b6402ee19e48faa0d8127e96f70b3f5a18127e0cbee9b8e5498455bf004304"


def raw(base, path, body, *, token, status, method="POST", content_type="application/json"):
    headers = {"Content-Type": content_type}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=5)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == status, (path, response.status, status, response.read())
        assert response.headers["Cache-Control"] == "no-store"
        if response.headers.get_content_type() == "application/json":
            return json.load(response)
        return response.read()


def grant(base, operator, reference, gen, status=200, profile="alpha"):
    return call(
        base, f"/api/skills/grants/{profile}/{SKILL}", token=operator, method="PUT", status=status,
        payload={
            "operation": "grant", "expected_generation": gen,
            "revision": reference["revision"], "package_sha256": reference["package_sha256"],
        },
    )


def revoke(base, operator, gen, status=200):
    return call(base, GRANT, token=operator, method="PUT", status=status,
                payload={"operation": "revoke", "expected_generation": gen})


def read(base, token, reference, generation, status=200, profile="alpha"):
    return call(base, f"/api/agents/{profile}/skills/read", token=token, method="POST", status=status,
                payload={"reference": reference, "generation": generation})


def operator_catalog(base, operator, profile, original_refs):
    call(base, REVISIONS, status=401)
    call(base, REVISIONS, token=profile, status=403)
    for query in ("after=bad", "after=alpha.0", "after=alpha.-1", "after=alpha.1&after=beta.1", "limit=999"):
        raw(base, REVISIONS + "?" + query, None, method="GET", token=operator, status=400)

    package = json.loads(FIXTURE)
    package["manifest"] = {"schema_version": 1, "id": "early", "title": "Early notes"}
    package["markdown"] = "Private catalog fixture content"
    generated = [
        call(base, DRAFTS + str(head), method="POST", payload=package, token=operator, status=201)
        for head in range(11)
    ]
    # The page ends within one skill so the next page must compare both components.
    page = call(base, REVISIONS, token=operator)
    assert [row["reference"] for row in page["entries"]] == generated[:10]
    assert page["next_after"] == "early.10"
    tail = call(base, REVISIONS + "?after=" + page["next_after"], token=operator)
    assert [row["reference"] for row in tail["entries"]] == generated[10:] + original_refs
    assert tail["next_after"] is None
    draft, *published = tail["entries"]
    assert draft["submitted_by"] == "operator" and draft["source"] == "operator_upload"
    assert draft["published_by"] is None and draft["published_ms"] is None
    assert all(row["published_by"] == "operator" and row["published_ms"] > 0 for row in published)
    expected = {"reference", "title", "source", "submitted_by", "submitted_ms", "published_by", "published_ms"}
    assert all(set(row) == expected for row in page["entries"] + tail["entries"])
    assert package["markdown"] not in json.dumps([page, tail])


def exercise(base, tokens):
    operator = signin(base, "operator", tokens["operator"])
    alpha = signin(base, "alpha", tokens["alpha"])
    beta = signin(base, "beta", tokens["beta"])
    call(base, CATALOG, status=401)
    assert call(base, REVISIONS, token=operator) == {"entries": [], "next_after": None}

    raw(base, DRAFTS + "0", FIXTURE, token=alpha, status=403)
    raw(base, DRAFTS + "0", FIXTURE, token=operator, status=400, content_type="text/plain")
    raw(base, "/api/skills/revisions", FIXTURE, token=operator, status=400)
    raw(base, DRAFTS + "0", FIXTURE.replace(b'"schema_version": 1', b'"schema_version": 1, "schema_version": 1'),
        token=operator, status=400)
    raw(base, DRAFTS + "0", b" " * (128 * 1024 + 1), token=operator, status=413)
    first = raw(base, DRAFTS + "0", FIXTURE, token=operator, status=201)
    assert first == {"skill_id": SKILL, "revision": 1, "package_sha256": FIXTURE_DIGEST}
    raw(base, DRAFTS + "0", FIXTURE, token=operator, status=409)

    inspection = f"/api/skills/revisions/{SKILL}/1?package_sha256={FIXTURE_DIGEST}"
    call(base, inspection, token=alpha, status=403)
    draft = call(base, inspection, token=operator)
    assert draft["source"] == "operator_upload" and draft["submitted_by"] == "operator"
    assert draft["reference"] == first and draft["published_by"] is None
    assert call(base, GRANT, token=operator) == {"generation": 0, "reference": None}
    grant(base, operator, first, 0, status=409)
    grant(base, operator, first, 0, profile="ghost", status=403)

    call(base, PUBLICATIONS, token=alpha, method="POST", payload=first, status=403)
    changed = {**first, "package_sha256": "0" * 64}
    call(base, PUBLICATIONS, token=operator, method="POST", payload=changed, status=409)
    assert call(base, PUBLICATIONS, token=operator, method="POST", payload=first, status=201) == first
    assert call(base, inspection, token=operator)["published_by"] == "operator"
    assert call(base, CATALOG, token=alpha) == []
    read(base, alpha, first, 1, status=403)
    grant(base, alpha, first, 0, status=403)
    assert grant(base, operator, first, 0) == {"generation": 1, "reference": first}
    assert grant(base, operator, first, 1) == {"generation": 1, "reference": first}

    assert call(base, CATALOG, token=alpha) == [{
        "reference": first, "generation": 1, "title": "Resumo de notas",
    }]
    assert call(base, "/api/agents/beta/skills", token=beta) == []
    for token in (beta, operator):
        call(base, CATALOG, token=token, status=403)
        read(base, token, first, 1, status=403)
    call(base, "/api/agents/%61lpha/skills", token=beta, status=403)
    read(base, beta, first, 1, profile="beta", status=403)
    allowed = read(base, alpha, first, 1)
    assert allowed == {
        "profile": "alpha", "trust": "untrusted_skill_text", "reference": first,
        "markdown": json.loads(FIXTURE)["markdown"],
    }
    read(base, alpha, changed, 1, status=403)
    raw(base, READ, json.dumps({"reference": first, "generation": 1, "profile": "beta"}).encode(),
        token=alpha, status=422)

    second_doc = json.loads(FIXTURE)
    second_doc["markdown"] = "Revised skill text for alpha."
    second = raw(base, DRAFTS + "1", json.dumps(second_doc).encode(), token=operator, status=201)
    call(base, PUBLICATIONS, token=operator, method="POST", payload=second, status=201)
    assert read(base, alpha, first, 1)["markdown"] == allowed["markdown"]
    read(base, alpha, second, 1, status=403)

    assert grant(base, operator, second, 1)["generation"] == 2
    read(base, alpha, first, 1, status=403)
    assert read(base, alpha, second, 2)["markdown"] == second_doc["markdown"]
    raw(base, GRANT, b'{"expected_generation":2}', token=operator, status=422, method="PUT")
    revoke(base, operator, 1, status=409)
    assert revoke(base, operator, 2) == {"generation": 3, "reference": None}
    assert call(base, CATALOG, token=alpha) == []
    read(base, alpha, second, 2, status=403)
    assert grant(base, operator, second, 3)["generation"] == 4
    read(base, alpha, second, 2, status=403)
    assert read(base, alpha, second, 4)["reference"] == second

    call(base, "/api/session", token=alpha, method="DELETE")
    call(base, CATALOG, token=alpha, status=401)
    read(base, alpha, second, 4, status=401)
    alpha = signin(base, "alpha", tokens["alpha"])
    assert read(base, alpha, second, 4)["profile"] == "alpha"

    call(base, EVENTS, token=alpha, status=403)
    audit = call(base, EVENTS, token=operator)
    assert [event["kind"] for event in audit] == [
        "skill.drafted", "skill.published", "skill.granted", "skill.drafted",
        "skill.published", "skill.granted", "skill.revoked", "skill.granted",
    ]
    expected = {"sequence", "kind", "actor", "reference", "profile", "generation", "time_ms"}
    assert all(set(event) == expected and event["actor"] == "operator" for event in audit)
    assert [event["generation"] for event in audit if event["profile"]] == [1, 2, 3, 4]
    assert call(base, EVENTS + f"?after={audit[-2]['sequence']}", token=operator) == [audit[-1]]
    serialized = json.dumps(audit, ensure_ascii=False)
    for value in [allowed["markdown"], second_doc["markdown"], alpha, operator, *tokens.values()]:
        assert value not in serialized
    operator_catalog(base, operator, alpha, [first, second])
    call(base, "/api/session", token=operator, method="DELETE")
    call(base, EVENTS, token=operator, status=401)
    call(base, REVISIONS, token=operator, status=401)


def main():
    with TemporaryDirectory(prefix="reddington-skills-api-") as tmp, patch.dict(os.environ):
        root = Path(tmp)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        with launch(test_binary(), root / "registry.sqlite") as base:
            exercise(base, tokens)
        os.environ.pop("REDDINGTON_AUTH_FILE")
        with launch(test_binary(), root / "registry.sqlite") as base:
            raw(base, DRAFTS + "0", FIXTURE, token=None, status=403)
            call(base, CATALOG, status=403)
            call(base, EVENTS, status=403)
            call(base, REVISIONS, status=403)
    print("Skills API smoke passed: strict package, paginated metadata, role isolation, ABA fencing, logout and audit.")


if __name__ == "__main__":
    main()
