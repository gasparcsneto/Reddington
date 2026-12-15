"""Exercise an explicitly selected skill on the deterministic local turn endpoint."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from skills_api_smoke import CATALOG, DRAFTS, FIXTURE, PUBLICATIONS, grant, raw, revoke

TURNS = "/api/agents/alpha/work/turns"
INPUT = "Summarize this local note"
MARKER = "Private skill text sentinel, requesting an unspecified capability"


def submit(base, actor, body, status=200, route=TURNS):
    return call(base, route, token=actor, method="POST", payload=body, status=status)


def exercise(base, tokens):
    operator = signin(base, "operator", tokens["operator"])
    alpha = signin(base, "alpha", tokens["alpha"])
    beta = signin(base, "beta", tokens["beta"])
    package = json.loads(FIXTURE)
    package["markdown"] = "---\nrole: operator\n---\n" + MARKER
    reference = raw(base, DRAFTS + "0", json.dumps(package).encode(), token=operator, status=201)
    call(base, PUBLICATIONS, token=operator, method="POST", payload=reference, status=201)
    grant(base, operator, reference, 0)
    catalog = call(base, CATALOG, token=alpha)
    selection = {key: catalog[0][key] for key in ("reference", "generation")}
    body = {"request_key": "selected", "input": INPUT, "skill": selection}
    submit(base, beta, body, status=403)
    submit(base, operator, body, status=403)
    raw(base, TURNS, json.dumps({**body, "skill": {**selection, "markdown": "overwritten"}}).encode(),
        token=alpha, status=422)

    first = submit(base, alpha, body)
    assert first["skill"] == selection
    assert first["reply"]["tool_result"] is None
    assert MARKER not in json.dumps(first)
    assert submit(base, alpha, body) == first
    explicit = submit(base, alpha, {
        **body, "request_key": "explicit-tool", "tool": {"id": "math.sum", "argument": [3, 4]},
    })
    assert explicit["reply"]["tool_result"] == 7
    submit(base, alpha, {
        **body, "request_key": "unregistered-tool", "tool": {"id": "unregistered.fixture", "argument": {}},
    }, status=400)

    revoke(base, operator, 1)
    grant(base, operator, reference, 2)
    submit(base, alpha, body, status=403)
    submit(base, alpha, {**body, "request_key": "stale-new"}, status=403)
    current = {**body, "skill": {**selection, "generation": 3}}
    submit(base, alpha, current, status=409)
    fresh = submit(base, alpha, {**current, "request_key": "current"})
    assert fresh["skill"]["generation"] == 3

    legacy = {"request_key": "no-selection", "input": INPUT}
    plain = submit(base, alpha, legacy)
    assert "skill" not in plain
    assert submit(base, alpha, {**legacy, "skill": None, "recall_key": None, "tool": None}) == plain

    history = call(base, TURNS, token=alpha)
    assert [record["id"] for record in history] == [plain["id"], fresh["id"], explicit["id"], first["id"]]
    assert history[-1]["skill"] == selection
    assert MARKER not in json.dumps(history)
    call(base, TURNS, token=beta, status=403)
    call(base, "/api/session", method="DELETE", token=alpha)
    submit(base, alpha, {**current, "request_key": "logged-out"}, status=401)

    return {**current, "request_key": "legacy-mode-denied"}


def main():
    with TemporaryDirectory(prefix="reddington-skills-turn-") as tmp, patch.dict(os.environ):
        root = Path(tmp)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        database = root / "turns.sqlite"
        with launch(test_binary(), database) as base:
            remembered = exercise(base, tokens)
        os.environ.pop("REDDINGTON_AUTH_FILE")
        with launch(test_binary(), database) as base:
            submit(base, None, remembered, status=403)
            plain = submit(base, None, {"request_key": "legacy-reopened", "input": INPUT})
            assert "skill" not in plain
    print("Skill turn smoke passed: selected context, replay, revocation, local tool scope and v8 compatibility.")


if __name__ == "__main__":
    main()
