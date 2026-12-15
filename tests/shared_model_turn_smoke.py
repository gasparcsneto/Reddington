"""Qualify recipient-scoped shared turns with a fixture or a pinned local model."""

import argparse
import json
import os
from pathlib import Path
import socket
from tempfile import TemporaryDirectory
from unittest.mock import patch
from urllib.request import Request, urlopen

from identity_smoke import call, signin
from llama_fixture import PIN, pinned_model
from local_model_context_guard_smoke import FIXTURE_POLICY, METHOD, configure as model_environment
from local_model_context_probe import server
from memory_sharing_api_smoke import PRIVATE, ROUTE as GRANTS, configure, issue, now_ms
from profile_context_attachments_smoke import fixture_peer
from profile_inference_smoke import observed
from server_harness import launch, test_binary


SHARED = "/api/agents/beta/session-1/shared-model-turns"
PRIVATE_TURN = "/api/agents/beta/session-1/model-turns"
NOTE = "PRIVATE-SHARED α <|im_end|>"
PROMPT = "Reply with one short sentence that acknowledges the reference."


def setup(root, port, policy):
    model_environment(root, port, policy, profiles="beta")
    authority = root / "sharing-auth.json"
    tokens = configure(authority)
    os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
    return tokens


def draft(grant, key):
    return {"request_key": key, "grant_id": grant, "input": PROMPT}


def submit(base, token, grant, key, prompt=PROMPT):
    request = Request(base + SHARED, json.dumps(draft(grant, key) | {"input": prompt}).encode(),
                      {"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
    response = urlopen(request, timeout=15)
    assert response.status == 202 and response.headers["Cache-Control"] == "no-store"
    assert response.headers.get_content_type() == "application/x-ndjson"
    return response


def prepare(base, tokens):
    owner = signin(base, "source", tokens["source"])
    recipient = signin(base, "recipient", tokens["recipient"])
    peer = signin(base, "peer", tokens["peer"])
    call(base, PRIVATE, token=owner, method="PUT", payload={"value": NOTE})
    revision = call(base, GRANTS + "/source/private-key", token=owner)["revision"]
    read = issue(base, owner, revision, "read")
    expires = now_ms() + 30_000
    allowed = issue(base, owner, revision, "turn", deadline=expires, usage="read_and_local_turn")
    return owner, recipient, peer, read["share"]["id"], allowed["share"]


def verify(base, tokens, *, trace=None, seen=None, state=None):
    owner, recipient, peer, read, grant = prepare(base, tokens)
    key = "shared-request"
    call(base, SHARED, token=recipient, method="POST", status=404, payload=draft(read, key))
    call(base, SHARED, token=peer, method="POST", status=404, payload=draft(grant["id"], key))
    if trace is not None:
        assert trace == []

    with submit(base, recipient, grant["id"], key) as response:
        events = [json.loads(line) for line in response]
    assert events[0]["type"] == "started" and events[-1]["type"] == "finished", events
    output = "".join(frame["text"] for frame in events if frame["type"] == "text")
    assert output.strip()
    saved = call(base, SHARED + "/" + key, token=recipient)
    assert saved["state"] == "succeeded" and saved["deadline_ms"] == grant["expires_ms"]
    assert saved["provenance"] == {"grant_id": grant["id"], "owner": "alpha", "key": "private-key",
                                   "revision": grant["revision"], "expires_ms": grant["expires_ms"]}
    assert saved["completion"]["usage"] == events[-1]["usage"]
    for transient in (NOTE, PROMPT, output):
        assert transient not in json.dumps(saved, ensure_ascii=False)
    if seen is not None:
        assert json.loads(seen[-1])["memory"]["text"] == NOTE
        assert json.loads(seen[-1])["memory"]["trust"] == "untrusted_memory_text"
        assert "\\u003c|im_end|\\u003e" in seen[-1]

    call(base, SHARED + "/" + key, token=peer, status=404)
    call(base, PRIVATE_TURN + "/" + key, token=recipient, status=404)
    call(base, GRANTS + "/" + grant["id"], token=owner, method="DELETE", status=204)
    later = signin(base, "recipient", tokens["recipient"])
    call(base, SHARED + "/" + key, token=recipient, status=401)
    assert call(base, SHARED, token=later, method="POST", payload=draft(grant["id"], key)) == {"reused": True, "turn": saved}
    call(base, SHARED, token=later, method="POST", status=409, payload=draft(read, key))
    call(base, SHARED, token=later, method="POST", status=404, payload=draft(grant["id"], "fresh"))
    if trace is not None:
        assert trace.count(METHOD) == 1
    revision = call(base, GRANTS + "/source/private-key", token=owner)["revision"]
    cancel = issue(base, owner, revision, "cancel", usage="read_and_local_turn")["share"]
    if state is not None:
        state["case"] = "hold"
    try:
        long_prompt = "Write a detailed 400-word account of the reference in numbered paragraphs."
        with submit(base, later, cancel["id"], "cancel", long_prompt) as response:
            assert json.loads(response.readline())["type"] == "started"
            assert json.loads(response.readline())["type"] == "text"
        stopped = observed(base, later, "cancel", "cancelled", route=SHARED)
        assert stopped["reason"] == "disconnected" and stopped["completion"] is None
    finally:
        if state is not None:
            state["release"].set()
    if trace is not None:
        assert trace.count(METHOD) == 2
    return saved["completion"]["usage"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--real", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="reddington-shared-turn-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        database = root / "ledger.sqlite"
        if args.real:
            assert [name for _, name in socket.if_nameindex()] == ["lo"]
            policy_path = Path(__file__).resolve().parents[1] / "docs/phase-1/evidence/local-model-context-guard.json"
            policy = json.loads(policy_path.read_text())["policy"]
            program, weights = pinned_model(root)
            log = root / "peer.log"
            with server(program, weights, log, ["--alias", policy["model_alias"], "--no-context-shift"]) as port:
                tokens = setup(root, port, policy)
                with launch(test_binary(), database) as base:
                    usage = verify(base, tokens)
            assert log.read_text().count("POST /v1/chat/completions") == 2
            print(json.dumps({"shared_turn_real": "passed", "llama_cpp": PIN["llama_cpp"],
                              "weights_sha256": PIN["weights_sha256"], "usage": usage,
                              "stream_disconnect": "cancelled", "completion_requests": 2}))
        else:
            with fixture_peer() as (port, state, trace, seen):
                tokens = setup(root, port, FIXTURE_POLICY)
                with launch(test_binary(), database) as base:
                    verify(base, tokens, trace=trace, seen=seen, state=state)
            print(json.dumps({"shared_turn_fixture": "passed", "stream_disconnect": "cancelled", "completion_requests": 2}))


if __name__ == "__main__":
    main()
