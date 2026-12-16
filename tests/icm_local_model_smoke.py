"""Measure selective attachments with an offline llama.cpp and pinned GGUF."""

import argparse
import json
import os
from pathlib import Path
import socket
from tempfile import TemporaryDirectory
from unittest.mock import patch

from icm_context_routing_smoke import route
from identity_smoke import call, signin
from llama_fixture import PIN, pinned_model
from local_model_context_guard_smoke import configure, drive
from local_model_context_probe import server
from profile_context_attachments_smoke import NOTE, prepare
from profile_inference_smoke import ROUTE
from server_harness import launch, test_binary
from skills_api_smoke import revoke

SKILL = "# Synthetic writing guide\n" + "\n".join(
    f"- Example {index}: Write a numbered step with one optional note." for index in range(1, 9)
)
PROMPT = "Respond in one very short sentence using the synthetic note, if present."


def take_turn(base, alpha, task, **attachments):
    events, turn = drive(base, alpha, task, PROMPT, **attachments)
    assert events[-1]["type"] == "finished"
    assert any(event["type"] == "text" for event in events)
    assert turn["state"] == "succeeded"
    usage = turn["result"]["usage"]
    for key in ("prompt_tokens", "completion_tokens"):
        assert type(usage[key]) is int and usage[key] > 0
        assert usage[key] == events[-1]["usage"][key]
    return turn, usage


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repetitions", type=int, choices=(1, 2, 3), default=3)
    args = parser.parse_args()
    assert [name for _, name in socket.if_nameindex()] == ["lo"], "use isolated loopback"
    evidence = (Path(__file__).resolve().parents[1]
                / "docs/phase-1/evidence/local-model-context-guard.json")
    policy = json.loads(evidence.read_text())["policy"]
    cases = []
    with TemporaryDirectory(prefix="reddington-icm-llama-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        program, weights = pinned_model(root)
        log = root / "peer.log"
        with server(program, weights, log, ["--alias", policy["model_alias"], "--no-context-shift"]) as port:
            tokens = configure(root, port, policy)
            database = root / "test.sqlite"
            binary = test_binary()
            with launch(binary, database) as base:
                _, _, skill = prepare(base, tokens, markdown=SKILL)
            full = route("resume-full", key="note", skill=skill)
            selective = route("resume", key="note")
            (root / "context.json").write_text(json.dumps(policy | {"context_routes": [full, selective]}))
            with launch(binary, database) as base:
                alpha = signin(base, "alpha", tokens["alpha"])
                operator = signin(base, "operator", tokens["operator"])
                for repetition in range(1, args.repetitions + 1):
                    names = {
                        "manual_full": {"recall_key": "note", "skill": skill},
                        "routed_full": {"context_route": "resume-full"},
                        "routed_selective": {"context_route": "resume"},
                    }
                    records = {name: take_turn(base, alpha, f"{name}-{repetition}", **request)
                               for name, request in names.items()}
                    manual, full, selected = [records[name][0] for name in names]
                    expected = len(NOTE.encode())
                    assert full["context"]["context_route"]["content_bytes"] == expected + len(SKILL.encode())
                    assert selected["context"]["context_route"]["content_bytes"] == expected
                    assert selected["context"]["skill"] is None
                    assert manual["context"]["memory"] == full["context"]["memory"] == selected["context"]["memory"]
                    assert manual["context"]["skill"] == full["context"]["skill"] == skill
                    used = {name: record[1] for name, record in records.items()}
                    baseline = used["manual_full"]["prompt_tokens"]
                    assert baseline == used["routed_full"]["prompt_tokens"]
                    assert baseline > used["routed_selective"]["prompt_tokens"]
                    cases.append(used)

                revoke(base, operator, 1)
                call(base, ROUTE, token=alpha, method="POST", status=403, payload={
                    "request_key": "revoked", "input": PROMPT, "context_route": "resume-full",
                })
        assert log.read_text().count("POST /v1/chat/completions") == 3 * args.repetitions
    print(json.dumps({
        "llama_cpp": PIN["llama_cpp"], "llama_archive_sha256": PIN["llama_archive_sha256"],
        "weights_sha256": PIN["weights_sha256"], "context_tokens": policy["context_tokens"],
        "build": test_binary().parent.name, "synthetic_only": True, "loopback_only": True,
        "source_bytes": {"manual_full": len((NOTE + SKILL).encode()),
                         "routed_full": len((NOTE + SKILL).encode()), "routed_selective": len(NOTE.encode())},
        "provider_reported_tokens": cases, "revocation_prevented_generation": True,
    }, indent=2))


if __name__ == "__main__":
    main()
