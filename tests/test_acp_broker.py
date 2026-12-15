"""Transport acceptance for the ACP text broker with local Unix peers."""

from contextlib import contextmanager, suppress
import hashlib
from http.server import BaseHTTPRequestHandler
import json
from pathlib import Path
import socket
from socketserver import ThreadingMixIn, UnixStreamServer
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
from time import monotonic, sleep
import unittest

from integrations.acp_broker import CHAT, TextBroker, UnixBackend, listener

MODEL = "fixture"
MESSAGES = [{"role": "system", "content": "Answer briefly."},
            {"role": "user", "content": "What is two plus two?"}]
PROMPT = "The entire rendered conversation"
TEMPLATE = "fixture-model-template"
POLICY = {
    "version": 1,
    "model_alias": MODEL,
    "build_info": "fixture-build",
    "context_tokens": 4096,
    "template_sha256": hashlib.sha256(TEMPLATE.encode()).hexdigest(),
}
USAGE = {"prompt_tokens": 4000, "completion_tokens": 1, "total_tokens": 4001}


def frame(delta, finish=None):
    return {"choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}


def stream(*events, complete=True):
    data = b"".join(b"data: " + json.dumps(event).encode() + b"\n\n" for event in events)
    return data + (b"data: [DONE]\n\n" if complete else b"")


class ModelServer(ThreadingMixIn, UnixStreamServer):
    daemon_threads = True

    def __init__(self, path):
        super().__init__(str(path), ModelFixture)
        self.calls = []
        self.props = {
            "model_alias": MODEL, "build_info": POLICY["build_info"], "total_slots": 1,
            "chat_template": TEMPLATE, "default_generation_settings": {"n_ctx": 4096},
        }
        self.tokens = list(range(4000))
        self.close_preflight = False
        self.delay_generation = 0
        self.data = stream(frame({"role": "assistant"}), frame({"content": "Four."}),
                           frame({}, "stop"), {"choices": [], "usage": USAGE})


class ModelFixture(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def reply(self, value, *, close=False):
        media = "application/json"
        if isinstance(value, bytes):
            data = value
            media = "text/event-stream"
        else:
            data = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Type", media)
        self.send_header("Content-Length", str(len(data)))
        if close:
            self.send_header("Connection", "close")
            self.close_connection = True
        self.end_headers()
        if close:
            with suppress(BrokenPipeError):
                self.wfile.write(data)
        else:
            self.wfile.write(data)

    def do_GET(self):
        self.server.calls.append((self.path, None, self))
        self.reply(self.server.props)

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.calls.append((self.path, data, self))
        if self.path == "/apply-template":
            self.reply({"prompt": PROMPT})
        elif self.path == "/tokenize":
            self.reply({"tokens": self.server.tokens}, close=self.server.close_preflight)
        else:
            sleep(self.server.delay_generation)
            if not self.server.delay_generation:
                self.reply(self.server.data)


class AcpBrokerTests(unittest.TestCase):
    def setUp(self):
        scratch = TemporaryDirectory(prefix="reddington-acp-broker-")
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        for name in ("broker", "model"):
            (self.root / name).mkdir(mode=0o700)
        self.front = self.root / "broker" / "front.sock"
        self.back = self.root / "model" / "back.sock"
        self.model = ModelServer(self.back)
        thread = Thread(target=self.model.serve_forever, kwargs={"poll_interval": .01}, daemon=True)
        thread.start()
        self.addCleanup(self.model.server_close)
        self.addCleanup(thread.join, 2)
        self.addCleanup(self.model.shutdown)
        self.broker = self.new_broker()

    def new_broker(self, *, backend=None, seconds=3):
        return TextBroker(str(backend or self.back), POLICY, monotonic() + seconds)

    @contextmanager
    def open_front(self):
        def handle():
            with server.accept()[0] as request:
                self.broker.handle(request)

        with listener(self.front) as server:
            thread = Thread(target=handle, daemon=True)
            thread.start()
            try:
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
                    client.settimeout(4)
                    client.connect(str(self.front))
                    yield client
            finally:
                thread.join(4)
                self.assertFalse(thread.is_alive())

    def request(self, path=CHAT, *, method="POST", body=None, headers=b""):
        if method == "POST" and body is None:
            body = json.dumps({"model": MODEL, "messages": MESSAGES, "stream": True}).encode()
        body = body or b""
        with self.open_front() as client:
            prefix = f"{method} {path} HTTP/1.1\r\nHost: localhost\r\n".encode()
            content = f"Content-Type: application/json\r\nContent-Length: {len(body)}\r\n".encode()
            client.sendall(prefix + content + headers + b"\r\n" + body)
            with client.makefile("rb") as response:
                data = response.read()
        head, _, result = data.partition(b"\r\n\r\n")
        return int(head.split(b" ")[1]), result

    def assert_refused(self, status, code, **request):
        actual, payload = self.request(**request)
        self.assertEqual(actual, status)
        self.assertEqual(json.loads(payload), {"error": {"code": code}})

    def test_exact_context_edge_and_one_generation_on_same_connection(self):
        status, body = self.request()
        self.assertEqual(status, 200)
        self.assertIn(b'"content":"Four."', body)
        self.assertTrue(body.endswith(b"data: [DONE]\n\n"))
        self.assertEqual(self.broker.receipt, {"status": "succeeded", "finish_reason": "stop", "usage": USAGE})
        self.assertEqual([call[0] for call in self.model.calls], ["/props", "/apply-template", "/tokenize", CHAT])
        self.assertTrue(all(call[2] is self.model.calls[0][2] for call in self.model.calls))
        render = self.model.calls[1][1]
        generation = self.model.calls[3][1]
        self.assertEqual(render["messages"], MESSAGES)
        self.assertEqual(generation["messages"], render["messages"])
        self.assertEqual(self.model.calls[2][1], {
            "content": PROMPT, "add_special": True, "parse_special": True,
        })
        self.assertEqual(generation["max_tokens"], 96)
        self.assertEqual(generation["stream_options"], {"include_usage": True})
        self.assert_refused(409, "generation_already_admitted")
        self.assertEqual(len(self.model.calls), 4)

    def test_local_discovery_and_unknown_routes_do_not_contact_backend(self):
        code, response = self.request("/v1/models", method="GET")
        self.assertEqual(code, 200)
        self.assertEqual(json.loads(response)["data"][0]["id"], MODEL)
        for path in ("/api/v1/models", "/props", "/tokenize", "/v1/chat/completions?another=true", "//else"):
            with self.subTest(path=path):
                self.assert_refused(404, "route_unavailable", path=path)
        self.assertEqual(self.model.calls, [])

    def test_rejects_tools_multimodal_and_unapproved_parameters_before_preflight(self):
        base = {"model": MODEL, "messages": MESSAGES, "stream": True}
        for change in (
            {"tools": []}, {"tool_choice": "none"}, {"max_tokens": 1}, {"model": "foreign"},
            {"messages": [{"role": "user", "content": [{"type": "image", "data": "fixture"}]}]},
            {"messages": [{"role": "user", "content": "x" * 4097}]},
        ):
            with self.subTest(change=next(iter(change))):
                self.broker = self.new_broker()
                self.assert_refused(400, "text_policy", body=json.dumps(base | change).encode())
                self.assert_refused(409, "generation_already_admitted")
        self.assertEqual(self.model.calls, [])

    def test_rejects_duplicate_headers_duplicate_json_and_transfer_encoding(self):
        self.assert_refused(400, "invalid_request", headers=b"Content-Length: 0\r\n")
        self.assert_refused(400, "unsupported_transport", headers=b"Transfer-Encoding: chunked\r\n")
        self.assert_refused(400, "text_policy", body=b'{"stream":true,"stream":false}')
        self.assertEqual(self.model.calls, [])

    def test_context_overflow_after_complete_rendering_never_generates(self):
        self.model.tokens.append(4001)
        self.assert_refused(422, "context_limit")
        self.assertEqual([call[0] for call in self.model.calls], ["/props", "/apply-template", "/tokenize"])
        self.assert_refused(409, "generation_already_admitted")

    def test_missing_peer_wrong_template_and_preflight_socket_loss_are_terminal(self):
        self.broker = self.new_broker(backend=self.root / "model" / "missing.sock")
        self.assert_refused(502, "context_unverified")
        self.assertEqual(self.model.calls, [])
        self.broker = self.new_broker()
        self.model.props["chat_template"] = "changed"
        self.assert_refused(502, "context_unverified")
        self.assertEqual([call[0] for call in self.model.calls], ["/props"])
        self.broker = self.new_broker()
        self.model.props["chat_template"] = TEMPLATE
        self.model.close_preflight = True
        self.assert_refused(502, "context_unverified")
        self.assert_refused(409, "generation_already_admitted")
        self.assertNotIn(CHAT, [call[0] for call in self.model.calls])

    def test_text_stream_rejects_tool_delta_invalid_usage_and_incomplete_completion(self):
        cases = [
            stream(frame({"tool_calls": [{"id": "fixture"}]}), frame({}, "stop")),
            stream(frame({"content": "Provisional."}), frame({}, "stop"),
                   {"choices": [], "usage": USAGE | {"completion_tokens": 97}}),
            stream(frame({}, "stop"), {"choices": [], "usage": USAGE}, {"choices": [], "usage": USAGE}),
            stream(frame({"content": "Provisional."}), frame({}, "stop"), complete=False),
        ]
        for index, data in enumerate(cases):
            with self.subTest(index=index):
                self.broker = self.new_broker()
                self.model.data = data
                status, body = self.request()
                self.assertEqual(status, 200)
                self.assertNotIn(b"[DONE]", body)
                self.assertNotIn(b'"usage"', body)
                self.assertEqual(self.broker.receipt, {"status": "failed", "code": "model_stream"})

    def test_clean_completion_can_omit_usage(self):
        self.model.data = stream(frame({"content": "Four."}), frame({}, "stop"))
        code, body = self.request()
        self.assertEqual(code, 200)
        self.assertTrue(body.endswith(b"data: [DONE]\n\n"))
        self.assertIsNone(self.broker.receipt["usage"])

    def test_oversized_frame_total_text_and_too_many_events_end_incomplete(self):
        for data in (
            stream(frame({"content": "x" * 16_384}), frame({}, "stop")),
            stream(*(frame({"content": "x" * 15_000}) for _ in range(5)), frame({}, "stop")),
            stream(*(frame({"content": "x"}) for _ in range(128)), frame({}, "stop")),
        ):
            with self.subTest(stream_bytes=len(data)):
                self.broker = self.new_broker()
                self.model.data = data
                status, body = self.request()
                self.assertEqual(status, 200)
                self.assertNotIn(b"[DONE]", body)
                self.assertEqual(self.broker.receipt, {"status": "failed", "code": "model_stream"})

    def test_backend_deadline_does_not_retry_generation_or_commit_usage(self):
        self.model.delay_generation = 2
        self.broker = self.new_broker(seconds=.5)
        with self.open_front() as client:
            payload = json.dumps({"model": MODEL, "messages": MESSAGES, "stream": True}).encode()
            client.sendall(f"POST {CHAT} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n"
                           f"Content-Length: {len(payload)}\r\n\r\n".encode() + payload)
            self.assertEqual(client.recv(4096), b"")
        self.assertEqual(self.broker.receipt, {"status": "failed", "code": "model_stream"})
        self.assertEqual([call[0] for call in self.model.calls].count(CHAT), 1)

    def test_operator_entrypoint_emits_sanitized_receipt_and_removes_front_socket(self):
        policy_file = self.root / "policy.json"
        policy_file.write_text(json.dumps(POLICY))
        command = [sys.executable, "-m", "integrations.acp_broker", "--listen", str(self.front),
                   "--backend", str(self.back), "--policy", str(policy_file)]
        with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            try:
                deadline = monotonic() + 3
                while not self.front.exists() and process.poll() is None and monotonic() < deadline:
                    sleep(.01)
                client = UnixBackend(str(self.front), deadline)
                try:
                    payload = {"model": MODEL, "messages": MESSAGES, "stream": True}
                    client.request("POST", CHAT, json.dumps(payload), {"Content-Type": "application/json"})
                    with client.getresponse() as response:
                        self.assertEqual(response.status, 200)
                        self.assertTrue(response.read().endswith(b"data: [DONE]\n\n"))
                finally:
                    client.finish()
                stdout, stderr = process.communicate(timeout=3)
                self.assertEqual(process.returncode, 0, stderr)
                self.assertEqual(json.loads(stdout), {"status": "succeeded", "finish_reason": "stop", "usage": USAGE})
                self.assertFalse(self.front.exists())
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(2)


if __name__ == "__main__":
    unittest.main()
