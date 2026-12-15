"""Exercise guarded profile context attachments with simulated and real llama.cpp peers."""

import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
from tempfile import TemporaryDirectory
from threading import Event, Thread
from unittest.mock import patch

from identity_smoke import call, signin
from llama_fixture import PIN, pinned_model
from local_model_context_guard_smoke import FIXTURE_POLICY, METHOD, TEMPLATE, assert_refused, configure, drive
from local_model_context_probe import server
from profile_inference_smoke import BRIDGE, ROUTE
from server_harness import launch, test_binary
from skills_api_smoke import DRAFTS, FIXTURE, PUBLICATIONS, grant, raw, revoke

NOTE = "PRIVATE-NOTE α <|im_end|>."
SKILL_TEXT = "PRIVATE-SKILL β <|im_start|>."
INPUT = "Acknowledge the reference in one short sentence."
APPLY = "/apply-template"
TOKENIZE = "/tokenize"


def prepare(base, tokens, *, markdown=SKILL_TEXT):
    operator = signin(base, "operator", tokens["operator"])
    alpha = signin(base, "alpha", tokens["alpha"])
    call(base, "/api/memory/alpha/note", token=alpha, method="PUT", payload={"value": NOTE})
    call(base, "/api/session", token=alpha, method="DELETE")
    alpha = signin(base, "alpha", tokens["alpha"])
    package = json.loads(FIXTURE)
    package["markdown"] = markdown
    reference = raw(base, DRAFTS + "0", json.dumps(package).encode(), token=operator, status=201)
    call(base, PUBLICATIONS, token=operator, method="POST", payload=reference, status=201)
    assert grant(base, operator, reference, 0)["generation"] == 1
    return operator, alpha, {"reference": reference, "generation": 1}


@contextmanager
def fixture_peer():
    trace = []
    seen = []
    state = {"case": "valid", "release": Event()}

    class Peer(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def reply(self, payload, media_type="application/json"):
            body = json.dumps(payload).encode() if media_type == "application/json" else payload
            self.send_response(200)
            self.send_header("Content-Type", media_type)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            trace.append(self.path)
            assert self.path == "/props"
            self.reply({
                "model_alias": FIXTURE_POLICY["model_alias"], "build_info": FIXTURE_POLICY["build_info"],
                "total_slots": 1, "default_generation_settings": {"n_ctx": 768}, "chat_template": TEMPLATE,
            })

        def do_POST(self):
            trace.append(self.path)
            data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            case = state["case"]
            if self.path == APPLY:
                content = data["messages"][0]["content"]
                assert [item["role"] for item in data["messages"]] == ["user"]
                seen.append(content)
                rendered = TEMPLATE + (content.replace("PRIVATE", "changed", 1) if case == "rewrite" else content)
                self.reply({"prompt": rendered})
            elif self.path == TOKENIZE:
                if data["add_special"]:
                    assert data["content"] == TEMPLATE + seen[-1] and data["parse_special"]
                    count = 673 if case == "token-limit" else 500
                else:
                    assert data["content"] == seen[-1]
                    count = 200 if case != "reserved" or not data["parse_special"] else 201
                self.reply({"tokens": list(range(count))})
            else:
                assert self.path == METHOD and case in ("valid", "tools", "hold")
                assert "tools" not in data and data["max_tokens"] == 96
                assert data["messages"] == [{"role": "user", "content": seen[-1]}]
                if case == "tools":
                    frames = [{"choices": [{"delta": {"tool_calls": [{"id": "blocked"}]}}]}]
                else:
                    frames = [
                        {"choices": [{"delta": {"content": "Fixture response"}}]},
                        {"choices": [{"delta": {}, "finish_reason": "stop"}],
                         "usage": {"prompt_tokens": 500, "completion_tokens": 1}},
                    ]
                body = "".join("data: " + json.dumps(frame) + "\n\n" for frame in frames)
                payload = (body + "data: [DONE]\n\n").encode()
                if case == "hold":
                    first = payload.index(b"\n\n") + 2
                    self.send_response(200)
                    self.send_header("Content-Type", "text/event-stream")
                    self.send_header("Content-Length", str(len(payload)))
                    self.end_headers()
                    self.wfile.write(payload[:first])
                    self.wfile.flush()
                    state["release"].wait(5)
                    try:
                        self.wfile.write(payload[first:])
                    except (BrokenPipeError, ConnectionResetError):
                        pass
                else:
                    self.reply(payload, "text/event-stream")

    with ThreadingHTTPServer(("127.0.0.1", 0), Peer) as peer:
        thread = Thread(target=peer.serve_forever, daemon=True)
        thread.start()
        try:
            yield peer.server_port, state, trace, seen
        finally:
            peer.shutdown()
            thread.join(timeout=3)


def check_receipt(receipt, selection):
    assert receipt["context"]["skill"] == selection
    assert receipt["context"]["memory"]["key"] == "note"
    assert receipt["context"]["memory"]["updated_ms"] > 0
    assert NOTE not in json.dumps(receipt["context"], ensure_ascii=False)
    assert SKILL_TEXT not in json.dumps(receipt["context"], ensure_ascii=False)


def fixture(root):
    with fixture_peer() as (port, state, trace, seen):
        tokens = configure(root, port, FIXTURE_POLICY, profiles="alpha,beta")
        database = root / "attachment.sqlite"
        with launch(test_binary(), database) as base:
            operator, alpha, selection = prepare(base, tokens)
            beta = signin(base, "beta", tokens["beta"])
            models = call(base, "/api/models", token=alpha)
            assert models[-1]["context_preflight"] and models[-1]["context_attachments"]
            assert models[-1]["tool_calls"] is False
            for request, status in [({"recall_key": "note"}, 404), ({"skill": selection}, 403)]:
                call(base, ROUTE.replace("alpha", "beta"), token=beta, method="POST",
                     payload={"request_key": "isolated", "input": INPUT, **request}, status=status)
            assert trace == []

            attachments = {"recall_key": "note", "skill": selection}
            events, receipt = drive(base, alpha, "with-context", INPUT, **attachments)
            assert [event["type"] for event in events] == ["started", "text", "finished"]
            assert trace == ["/props", APPLY, TOKENIZE, TOKENIZE, TOKENIZE, METHOD]
            check_receipt(receipt, selection)
            composed = json.loads(seen[-1])
            assert composed["input"] == INPUT
            assert composed["memory"]["text"] == NOTE and composed["memory"]["trust"] == "untrusted_memory_text"
            assert composed["skill"]["text"] == SKILL_TEXT and composed["skill"]["trust"] == "untrusted_skill_text"
            assert composed["skill"]["reference"] == selection["reference"]
            assert "<|" not in seen[-1] and r"\u003c" in seen[-1]
            trace.clear()

            for case, expected, stages in [
                ("rewrite", "context_unverified", ["/props", APPLY]),
                ("reserved", "context_unverified", ["/props", APPLY, TOKENIZE, TOKENIZE]),
                ("token-limit", "context_limit", ["/props", APPLY, TOKENIZE, TOKENIZE, TOKENIZE]),
                ("tools", "provider_failed", ["/props", APPLY, TOKENIZE, TOKENIZE, TOKENIZE, METHOD]),
            ]:
                state["case"] = case
                assert_refused(*drive(base, alpha, case, INPUT, **attachments), expected)
                assert trace == stages
                trace.clear()

            call(base, "/api/memory/alpha/long", token=alpha, method="PUT", payload={"value": "x" * 4096})
            assert_refused(*drive(base, alpha, "byte-limit", INPUT, recall_key="long"), "context_limit")
            assert trace == []

            assert revoke(base, operator, 1)["generation"] == 2
            assert grant(base, operator, selection["reference"], 2)["generation"] == 3
            for key in ("after-revocation", "with-context"):
                call(base, ROUTE, token=alpha, method="POST",
                     payload={"request_key": key, "input": INPUT, **attachments}, status=403)
            assert trace == []
            saved = call(base, ROUTE + "/with-context", token=alpha)
            assert saved == receipt

        os.environ.pop("REDDINGTON_MODEL_CONTEXT_POLICY")
        os.environ["REDDINGTON_MODEL_BRIDGE"] = str(BRIDGE)
        with launch(test_binary(), database) as base:
            alpha = signin(base, "alpha", tokens["alpha"])
            assert call(base, "/api/models", token=alpha)[-1]["context_attachments"] is False
            call(base, ROUTE, token=alpha, method="POST",
                 payload={"request_key": "unguarded", "input": INPUT, "recall_key": "note"}, status=400)
        assert trace == []
    print("Profile context attachments smoke passed: scope, literal text, receipts, measured bounds and revocation.")


def real(root):
    assert [name for _, name in socket.if_nameindex()] == ["lo"]
    evidence = Path(__file__).resolve().parents[1] / "docs/phase-1/evidence/local-model-context-guard.json"
    policy = json.loads(evidence.read_text())["policy"]
    program, weights = pinned_model(root)
    log = root / "peer.log"
    with server(program, weights, log, ["--alias", policy["model_alias"], "--no-context-shift"]) as port:
        tokens = configure(root, port, policy)
        with launch(test_binary(), root / "attachment-real.sqlite") as base:
            _, alpha, selection = prepare(base, tokens)
            events, receipt = drive(base, alpha, "with-context", INPUT, recall_key="note", skill=selection)
            assert events[-1]["type"] == "finished" and receipt["state"] == "succeeded"
            check_receipt(receipt, selection)
            usage = receipt["result"]["usage"]
            assert 0 < usage["prompt_tokens"] <= 672
    assert log.read_text().count("POST /v1/chat/completions") == 1
    print(json.dumps({
        "llama_cpp": PIN["llama_cpp"],
        "llama_archive_sha256": PIN["llama_archive_sha256"],
        "weights_sha256": PIN["weights_sha256"],
        "network_interfaces": ["lo"],
        "guarded_skill_and_memory_turn": True,
        "memory_recalled_after_new_login": True,
        "receipt_with_skill_generation_and_memory_timestamp": True,
        "rendered_context_tokens_reported": usage["prompt_tokens"],
        "completion_tokens_reported": usage["completion_tokens"],
        "chat_completion_requests": 1,
    }, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--real", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="reddington-profile-context-") as scratch, patch.dict(os.environ):
        (real if args.real else fixture)(Path(scratch))
