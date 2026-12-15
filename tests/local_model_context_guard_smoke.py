"""Verify guarded local model admission before generation, with an optional real peer."""

import argparse
from contextlib import contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
from tempfile import TemporaryDirectory
from threading import Thread
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from llama_fixture import PIN, pinned_model
from local_model_context_probe import match_target, server
from profile_inference_smoke import ROUTE, submit
from server_harness import launch, test_binary

TEMPLATE = "guard fixture chat template"
FIXTURE_POLICY = {
    "model_alias": "fixture-guard",
    "build_info": "fixture-build",
    "context_tokens": 768,
    "template_sha256": hashlib.sha256(TEMPLATE.encode()).hexdigest(),
}
METHOD = "/v1/chat/completions"


@contextmanager
def fixture_server():
    connections = []
    requests = []
    state = {"case": "edge"}

    class Peer(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def reply(self, payload, media_type, *, close=False):
            self.send_response(200)
            self.send_header("Content-Type", media_type)
            self.send_header("Content-Length", str(len(payload)))
            if close:
                self.send_header("Connection", "close")
                self.close_connection = True
            self.end_headers()
            self.wfile.write(payload)

        def check(self):
            requests.append(self.path)
            connections.append(self)

        def do_GET(self):
            self.check()
            assert self.path == "/props"
            case = state["case"]
            payload = {
                "model_alias": "another-peer" if case == "alias" else FIXTURE_POLICY["model_alias"],
                "build_info": "other-build" if case == "build" else FIXTURE_POLICY["build_info"],
                "total_slots": 2 if case == "slots" else 1,
                "chat_template": "different" if case == "template" else TEMPLATE,
                "default_generation_settings": {"n_ctx": 769 if case == "capacity" else 768},
            }
            self.reply(json.dumps(payload).encode(), "application/json", close=case == "connection")

        def do_POST(self):
            self.check()
            data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            case = state["case"]
            if self.path == "/apply-template":
                assert data == {"messages": [{"role": "user", "content": case}]}
                self.reply(json.dumps({"prompt": TEMPLATE + case}).encode(), "application/json")
            elif self.path == "/tokenize":
                assert data == {"content": TEMPLATE + case, "add_special": True, "parse_special": True}
                count = 673 if case == "over" else 672
                tokens = [True] if case == "unmeasured" else list(range(count))
                self.reply(json.dumps({"tokens": tokens}).encode(), "application/json")
            else:
                assert self.path == METHOD and case in ("edge", "usage-drift")
                assert data["messages"] == [{"role": "user", "content": case}]
                assert data["model"] == FIXTURE_POLICY["model_alias"]
                assert data["max_tokens"] == 96 and data["stream"] is True
                frames = [
                    {"choices": [{"delta": {"content": "Admitted"}}]},
                    {"choices": [{"delta": {}, "finish_reason": "stop"}],
                     "usage": {"prompt_tokens": 673 if case == "usage-drift" else 672,
                               "completion_tokens": 1}},
                ]
                body = "".join("data: " + json.dumps(frame) + "\n\n" for frame in frames)
                self.reply((body + "data: [DONE]\n\n").encode(), "text/event-stream")

    with ThreadingHTTPServer(("127.0.0.1", 0), Peer) as instance:
        thread = Thread(target=instance.serve_forever, daemon=True)
        thread.start()
        try:
            yield instance.server_port, state, requests, connections
        finally:
            instance.shutdown()
            thread.join(timeout=3)


def configure(root, port, policy, profiles="alpha"):
    auth = root / "auth.json"
    tokens = auth_file(auth)
    policy_path = root / "context.json"
    policy_path.write_text(json.dumps(policy))
    os.environ.update(
        REDDINGTON_AUTH_FILE=str(auth),
        REDDINGTON_LLAMA_PORT=str(port),
        REDDINGTON_MODEL_PROFILES=profiles,
        REDDINGTON_MODEL_CONTEXT_POLICY=str(policy_path),
    )
    # A guarded turn must use the bundled guard even if the external path is invalid.
    os.environ["REDDINGTON_MODEL_BRIDGE"] = "/no-such-external-bridge.py"
    return tokens


def drive(base, token, key, text, **attachments):
    with submit(base, token, key, text, **attachments) as response:
        events = [json.loads(line) for line in response]
    receipt = call(base, ROUTE + "/" + key, token=token)
    assert events[0] == {"type": "started", "turn_id": receipt["id"]}
    return events, receipt


def assert_refused(events, receipt, code):
    assert [event["type"] for event in events] == ["started", "error"]
    assert events[-1]["code"] == code
    assert receipt["state"] == "failed" and receipt["reason"] == code
    assert receipt["result"] is None


def fixture(root):
    with fixture_server() as (port, control, requests, connections):
        tokens = configure(root, port, FIXTURE_POLICY)
        with launch(test_binary(), root / "context.sqlite") as base:
            token = signin(base, "alpha", tokens["alpha"])
            models = call(base, "/api/models", token=token)
            assert models[-1]["context_preflight"] is True
            assert models[-1]["context_tokens"] is None
            assert models[-1]["context_attachments"] is True
            for case, code, path_count in [
                ("over", "context_limit", 3),
                ("alias", "context_unverified", 1),
                ("build", "context_unverified", 1),
                ("template", "context_unverified", 1),
                ("slots", "context_unverified", 1),
                ("capacity", "context_unverified", 1),
                ("connection", "context_unverified", 1),
                ("unmeasured", "context_unverified", 3),
            ]:
                control["case"] = case
                assert_refused(*drive(base, token, case, case), code)
                assert requests == ["/props", "/apply-template", "/tokenize"][:path_count]
                requests.clear()
                connections.clear()
            control["case"] = "edge"
            events, receipt = drive(base, token, "edge", "edge")
            assert [event["type"] for event in events] == ["started", "text", "finished"]
            assert receipt["state"] == "succeeded"
            assert requests == ["/props", "/apply-template", "/tokenize", METHOD]
            assert all(handler is connections[0] for handler in connections)
            control["case"] = "usage-drift"
            events, receipt = drive(base, token, "usage-drift", "usage-drift")
            assert [event["type"] for event in events] == ["started", "text", "error"]
            assert receipt["state"] == "failed" and receipt["result"] is None
    print("Local model context guard smoke passed: exact edge, no completion on refusal, pinned peer and socket.")


def real(root):
    assert [name for _, name in socket.if_nameindex()] == ["lo"]
    evidence = Path(__file__).resolve().parents[1] / "docs/phase-1/evidence/local-model-context-probe.json"
    probe = json.loads(evidence.read_text())
    verified = next(mode for mode in probe["modes"] if mode["mode"] == "no_context_shift")
    policy = {
        "model_alias": "smollm2-guard",
        "build_info": "b7966-8872ad212",
        "context_tokens": verified["slot_context_tokens"],
        "template_sha256": verified["template_sha256"],
    }
    program, weights = pinned_model(root)
    log = root / "peer.log"
    with server(program, weights, log, ["--alias", policy["model_alias"], "--no-context-shift"]) as port:
        tokens = configure(root, port, policy)
        with launch(test_binary(), root / "context-real.sqlite") as base:
            token = signin(base, "alpha", tokens["alpha"])
            for target in (672, 673):
                prompt = match_target(port, target)[0]["content"]
                events, receipt = drive(base, token, f"tokens-{target}", prompt)
                if target == 672:
                    assert receipt["state"] == "succeeded" and events[-1]["type"] == "finished"
                    assert receipt["result"]["usage"]["prompt_tokens"] == 672
                    usage = receipt["result"]["usage"]
                else:
                    assert_refused(events, receipt, "context_limit")
    assert log.read_text().count("POST /v1/chat/completions") == 1
    print(json.dumps({
        "llama_cpp": PIN["llama_cpp"], "llama_archive_sha256": PIN["llama_archive_sha256"],
        "weights_sha256": PIN["weights_sha256"], "policy": policy, "network_interfaces": ["lo"],
        "edge_reported_usage": usage, "over_budget_reason": "context_limit",
        "chat_completion_requests": 1,
    }, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--real", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="reddington-context-guard-") as scratch, patch.dict(os.environ):
        (real if args.real else fixture)(Path(scratch))
