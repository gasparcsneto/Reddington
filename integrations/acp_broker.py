"""Serve one governed text generation over separate local Unix sockets."""

import argparse
from contextlib import contextmanager, suppress
from http import HTTPStatus
import http.client
import json
import os
from pathlib import Path
import re
import socket
import stat
from threading import Timer
from time import monotonic, time
from uuid import uuid4

from integrations.llama_stream import (
    ContextRejected,
    MAX_LINE,
    MAX_OUTPUT_TOKENS,
    MAX_PROMPT,
    admit_context,
)
from integrations.stdio import ProtocolError, parse_json

CHAT = "/v1/chat/completions"
MAX_HEADER = 8_192
MAX_BODY = 65_536
MAX_OUTPUT_BYTES = 65_536
MAX_EVENTS = 128
TURN_SECONDS = 45
CONTENT_LENGTH = re.compile(rb"(0|[1-9][0-9]{0,4})")
HEADER_NAME = re.compile(rb"[A-Za-z0-9!#$%&'*+.^_`|~-]+")


class Rejected(ValueError):
    def __init__(self, code, status=HTTPStatus.BAD_REQUEST):
        super().__init__(code)
        self.status = status


def remaining(deadline):
    seconds = deadline - monotonic()
    if seconds <= 0:
        raise TimeoutError("turn deadline exceeded")
    return seconds


def read_request(client, deadline):
    """Parse one bounded HTTP/1.1 request and close rather than reuse the connection."""
    pending = bytearray()
    while b"\r\n\r\n" not in pending:
        client.settimeout(remaining(deadline))
        chunk = client.recv(min(4096, MAX_HEADER + 1 - len(pending)))
        if not chunk:
            raise Rejected("invalid_request")
        pending.extend(chunk)
        if len(pending) > MAX_HEADER and b"\r\n\r\n" not in pending:
            raise Rejected("headers_too_large", HTTPStatus.REQUEST_HEADER_FIELDS_TOO_LARGE)
    head, _, body = pending.partition(b"\r\n\r\n")
    try:
        request, *fields = bytes(head).split(b"\r\n")
        method, target, version = request.decode("ascii").split(" ")
        if version != "HTTP/1.1" or not target.startswith("/") or any(c.isspace() for c in target):
            raise ValueError
        headers = {}
        for field in fields:
            name, value = field.split(b":", 1)
            key = name.lower()
            if (not HEADER_NAME.fullmatch(name) or key in headers
                    or any(character < 32 and character != 9 for character in value)):
                raise ValueError
            headers[key] = value.strip()
    except (ValueError, UnicodeError):
        raise Rejected("invalid_request") from None
    if any(key in headers for key in (b"transfer-encoding", b"expect", b"content-encoding")):
        raise Rejected("unsupported_transport")
    length = headers.get(b"content-length", b"0")
    if not CONTENT_LENGTH.fullmatch(length):
        raise Rejected("invalid_content_length")
    size = int(length)
    if size > MAX_BODY:
        raise Rejected("body_too_large", HTTPStatus.REQUEST_ENTITY_TOO_LARGE)
    if len(body) > size or (method == "GET" and size):
        raise Rejected("invalid_request")
    if method == "POST" and target == CHAT and headers.get(b"content-type") != b"application/json":
        raise Rejected("unsupported_media_type", HTTPStatus.UNSUPPORTED_MEDIA_TYPE)
    while len(body) < size:
        client.settimeout(remaining(deadline))
        chunk = client.recv(min(4096, size - len(body)))
        if not chunk:
            raise Rejected("incomplete_request")
        body.extend(chunk)
    return method, target, bytes(body)


def write(client, deadline, data):
    client.settimeout(remaining(deadline))
    client.sendall(data)


def respond(client, deadline, status, *, value=None):
    if value is None:
        headers = b"Content-Type: text/event-stream\r\nCache-Control: no-store\r\n"
        body = b""
    else:
        body = json.dumps(value, separators=(",", ":")).encode()
        headers = f"Content-Type: application/json\r\nContent-Length: {len(body)}\r\n".encode()
    prefix = f"HTTP/1.1 {status.value} {status.phrase}\r\nConnection: close\r\n".encode()
    write(client, deadline, prefix + headers + b"\r\n" + body)


def chat_messages(body, model):
    try:
        value = parse_json(body)
        if (not isinstance(value, dict)
                or value.keys() - {"model", "messages", "stream", "stream_options"}
                or value.get("model") != model or value.get("stream") is not True):
            raise ValueError
        options = value.get("stream_options", {"include_usage": True})
        if not isinstance(options, dict) or options.keys() != {"include_usage"} or options["include_usage"] is not True:
            raise ValueError
        messages = value["messages"]
        if not isinstance(messages, list) or not 1 <= len(messages) <= 2:
            raise ValueError
        expected_roles = ("user",) if len(messages) == 1 else ("system", "user")
        for message, role in zip(messages, expected_roles):
            if (not isinstance(message, dict) or message.keys() != {"role", "content"}
                    or message["role"] != role or not isinstance(message["content"], str)
                    or not message["content"].strip()):
                raise ValueError
            message["content"].encode("utf-8")
        if len(messages[-1]["content"].encode("utf-8")) > MAX_PROMPT:
            raise ValueError
        return messages
    except (ValueError, KeyError, ProtocolError):
        raise Rejected("text_policy") from None


def stop_socket(descriptor):
    with suppress(OSError):
        descriptor.shutdown(socket.SHUT_RDWR)


class UnixBackend(http.client.HTTPConnection):
    def __init__(self, path, deadline):
        super().__init__("localhost")
        self.path = path
        self.deadline = deadline
        self.watchdog = None

    def connect(self):
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as descriptor:
            descriptor.settimeout(remaining(self.deadline))
            descriptor.connect(self.path)
            self.sock = descriptor.dup()
        self.watchdog = Timer(remaining(self.deadline), stop_socket, args=(self.sock,))
        self.watchdog.daemon = True
        self.watchdog.start()

    def finish(self):
        if self.watchdog:
            self.watchdog.cancel()
        self.close()


def checked_usage(usage, prompt_tokens):
    if (not isinstance(usage, dict)
            or type(usage.get("prompt_tokens")) is not int or usage["prompt_tokens"] != prompt_tokens
            or type(usage.get("completion_tokens")) is not int
            or not 0 <= usage["completion_tokens"] <= MAX_OUTPUT_TOKENS):
        raise ValueError("inconsistent provider usage")
    total = prompt_tokens + usage["completion_tokens"]
    if "total_tokens" in usage and (type(usage["total_tokens"]) is not int or usage["total_tokens"] != total):
        raise ValueError("inconsistent provider usage")
    return {"prompt_tokens": prompt_tokens, "completion_tokens": usage["completion_tokens"],
            "total_tokens": total}


def downstream_stream(response, emit, model, prompt_tokens):
    """Project provider events onto the text-only OpenAI streaming shape."""
    metadata = {"id": "chatcmpl-" + uuid4().hex, "model": model,
                "object": "chat.completion.chunk", "created": int(time())}
    finish = None
    usage = None
    text_bytes = 0
    for _ in range(MAX_EVENTS):
        line = response.readline(MAX_LINE + 1)
        if (not line.startswith(b"data:") or not line.endswith(b"\n") or len(line) > MAX_LINE
                or response.readline(3) not in (b"\n", b"\r\n")):
            raise ValueError("incomplete or oversized stream frame")
        frame = line[5:].strip()
        if frame == b"[DONE]":
            if finish is None:
                raise ValueError("completion missing accepted terminal state")
            emit({**metadata, "choices": [{"index": 0, "delta": {}, "finish_reason": finish}]})
            if usage is not None:
                emit({**metadata, "choices": [], "usage": usage})
            emit(None)
            return {"status": "succeeded", "finish_reason": finish, "usage": usage}
        event = parse_json(frame)
        if (not isinstance(event, dict) or ("model" in event and event["model"] != model)
                or "error" in event):
            raise ValueError("invalid stream frame")
        choices = event.get("choices")
        if not isinstance(choices, list) or len(choices) > 1 or (finish is not None and choices):
            raise ValueError("invalid stream choice")
        if choices:
            choice = choices[0]
            delta = choice["delta"]
            if (choice.keys() - {"index", "delta", "finish_reason", "logprobs"}
                    or type(choice.get("index")) is not int or choice["index"] != 0
                    or not isinstance(delta, dict) or delta.keys() - {"role", "content"}
                    or delta.get("role", "assistant") != "assistant"):
                raise ValueError("invalid text delta")
            content = delta.get("content")
            if content is not None:
                if not isinstance(content, str):
                    raise ValueError("invalid text delta")
                text_bytes += len(content.encode("utf-8"))
                if text_bytes > MAX_OUTPUT_BYTES:
                    raise ValueError("stream text too large")
            reason = choice.get("finish_reason")
            if reason is not None and reason not in ("stop", "length"):
                raise ValueError("invalid completion reason")
            finish = reason
            if delta:
                emit({**metadata, "choices": [{"index": 0, "delta": delta, "finish_reason": None}]})
        if event.get("usage") is not None:
            if finish is None or usage is not None:
                raise ValueError("usage is not from a unique completed generation")
            usage = checked_usage(event["usage"], prompt_tokens)
        if not choices and event.get("usage") is None:
            raise ValueError("empty stream frame")
    raise ValueError("stream frame budget exhausted")


class TextBroker:
    """Keep one admission for the lifetime of the operator's attempt."""

    def __init__(self, backend, policy, deadline):
        self.backend = backend
        self.policy = policy
        self.deadline = deadline
        self.used = False
        self.receipt = None

    def handle(self, client):
        try:
            method, target, body = read_request(client, self.deadline)
            if (method, target) == ("GET", "/v1/models"):
                model = {"id": self.policy["model_alias"], "object": "model", "owned_by": "local"}
                respond(client, self.deadline, HTTPStatus.OK, value={"object": "list", "data": [model]})
            elif (method, target) == ("POST", CHAT):
                if self.used:
                    raise Rejected("generation_already_admitted", HTTPStatus.CONFLICT)
                self.used = True
                self.generate(client, body)
            else:
                raise Rejected("route_unavailable", HTTPStatus.NOT_FOUND)
        except Rejected as error:
            with suppress(OSError):
                respond(client, self.deadline, error.status, value={"error": {"code": str(error)}})
        except OSError:
            pass

    def generate(self, client, body):
        connection = UnixBackend(self.backend, self.deadline)
        model = self.policy["model_alias"]
        started = False
        try:
            messages = chat_messages(body, model)
            prompt_tokens = admit_context(connection, messages, self.policy, contextual=False)
            payload = {"model": model, "messages": messages, "stream": True,
                       "stream_options": {"include_usage": True},
                       "max_tokens": MAX_OUTPUT_TOKENS, "temperature": 0}
            connection.request("POST", CHAT, json.dumps(payload), {
                "Content-Type": "application/json", "Accept": "text/event-stream",
            })
            with connection.getresponse() as response:
                if response.status != 200 or response.headers.get_content_type() != "text/event-stream":
                    raise ValueError("unexpected model response")
                started = True
                respond(client, self.deadline, HTTPStatus.OK)

                def emit(event):
                    data = (b"[DONE]" if event is None
                            else json.dumps(event, ensure_ascii=False, separators=(",", ":")).encode("utf-8"))
                    frame = b"data: " + data + b"\n\n"
                    if len(frame) > MAX_LINE:
                        raise ValueError("projected frame too large")
                    write(client, self.deadline, frame)

                self.receipt = downstream_stream(response, emit, model, prompt_tokens)
        except ContextRejected as error:
            self.receipt = {"status": "failed", "code": error.code}
            status = (HTTPStatus.UNPROCESSABLE_ENTITY if error.code == "context_limit"
                      else HTTPStatus.BAD_GATEWAY)
            raise Rejected(error.code, status) from None
        except Rejected as error:
            self.receipt = {"status": "failed", "code": str(error)}
            raise
        except (OSError, ValueError, KeyError, TypeError, AttributeError,
                ProtocolError, http.client.HTTPException):
            self.receipt = {"status": "failed", "code": "model_stream"}
            if not started:
                raise Rejected("model_stream", HTTPStatus.BAD_GATEWAY) from None
        finally:
            connection.finish()


def validate_policy(policy):
    if (not isinstance(policy, dict)
            or policy.keys() != {"version", "model_alias", "build_info", "context_tokens", "template_sha256"}
            or type(policy["version"]) is not int or policy["version"] != 1
            or not isinstance(policy["model_alias"], str) or not re.fullmatch(r"[A-Za-z0-9_.-]{1,64}", policy["model_alias"])
            or not isinstance(policy["build_info"], str) or not re.fullmatch(r"[A-Za-z0-9_.-]{1,64}", policy["build_info"])
            or type(policy["context_tokens"]) is not int or not MAX_OUTPUT_TOKENS < policy["context_tokens"] <= 4096
            or not isinstance(policy["template_sha256"], str) or not re.fullmatch(r"[0-9a-f]{64}", policy["template_sha256"])):
        raise Rejected("invalid_policy")
    return policy


def read_policy(path):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise Rejected("invalid_policy")
    with path.open("rb") as file:
        data = file.read(MAX_HEADER + 1)
    if len(data) > MAX_HEADER:
        raise Rejected("invalid_policy")
    return validate_policy(parse_json(data))


def private_socket_path(path):
    owner = path.parent.stat()
    if (not path.is_absolute() or path.parent != path.parent.resolve()
            or owner.st_uid != os.geteuid() or stat.S_IMODE(owner.st_mode) & 0o077):
        raise Rejected("socket_directory_not_private")


@contextmanager
def listener(path):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
        server.bind(str(path))
        try:
            path.chmod(0o600)
            server.listen(1)
            yield server
        finally:
            path.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--listen", required=True, type=Path)
    parser.add_argument("--backend", required=True, type=Path)
    parser.add_argument("--policy", required=True, type=Path)
    args = parser.parse_args()
    try:
        private_socket_path(args.listen)
        private_socket_path(args.backend)
        if args.listen.parent == args.backend.parent or not stat.S_ISSOCK(args.backend.lstat().st_mode):
            raise Rejected("invalid_backend_socket")
        policy = read_policy(args.policy)
        deadline = monotonic() + TURN_SECONDS
        broker = TextBroker(str(args.backend), policy, deadline)
        with listener(args.listen) as server:
            while broker.receipt is None:
                server.settimeout(remaining(deadline))
                client, _ = server.accept()
                with client:
                    broker.handle(client)
        print(json.dumps(broker.receipt, separators=(",", ":")))
        return 0 if broker.receipt["status"] == "succeeded" else 1
    except TimeoutError:
        print('{"status":"failed","code":"deadline"}')
    except (OSError, Rejected, ProtocolError):
        print('{"status":"failed","code":"unavailable"}')
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
