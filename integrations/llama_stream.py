"""Stream bounded text from an operator-selected llama.cpp port on IPv4 loopback."""

import hashlib
import http.client
import json
import signal
import sys

MAX_LINE = 16_384
MAX_PROMPT = 4_096
MAX_OUTPUT_TOKENS = 96
MAX_CONTROL_RESPONSE = 128 * 1024


class ContextRejected(ValueError):
    def __init__(self, code):
        super().__init__(code)
        self.code = code


def emit(**event):
    print(json.dumps(event, ensure_ascii=False), flush=True)


def counters(usage):
    if not isinstance(usage, dict):
        return None
    measured = {
        key: usage[key]
        for key in ("prompt_tokens", "completion_tokens")
        if type(usage.get(key)) is int and usage[key] >= 0
    }
    return measured or None


def control(connection, peer, path, payload=None):
    if connection.sock is not peer:
        raise ContextRejected("context_unverified")
    if payload is None:
        connection.request("GET", path)
    else:
        connection.request("POST", path, json.dumps(payload),
                           {"Content-Type": "application/json"})
    with connection.getresponse() as response:
        if (response.status != 200 or response.will_close
                or response.headers.get_content_type() != "application/json"):
            raise ContextRejected("context_unverified")
        data = response.read(MAX_CONTROL_RESPONSE + 1)
    if len(data) > MAX_CONTROL_RESPONSE or connection.sock is not peer:
        raise ContextRejected("context_unverified")
    return json.loads(data)


def token_ids(connection, peer, text, *, add_special, parse_special):
    ids = control(connection, peer, "/tokenize", {
        "content": text, "add_special": add_special, "parse_special": parse_special,
    })["tokens"]
    if not isinstance(ids, list) or not ids or any(type(item) is not int or item < 0 for item in ids):
        raise ContextRejected("context_unverified")
    return ids


def admit_context(connection, messages, expected, contextual):
    try:
        connection.connect()
        connection.auto_open = False
        peer = connection.sock
        props = control(connection, peer, "/props")
        capacity = props["default_generation_settings"]["n_ctx"]
        slots = props["total_slots"]
        template = props["chat_template"]
        if (type(capacity) is not int or capacity != expected["context_tokens"]
                or type(slots) is not int or slots != 1
                or props["model_alias"] != expected["model_alias"]
                or props["build_info"] != expected["build_info"]
                or not isinstance(template, str) or not template
                or hashlib.sha256(template.encode()).hexdigest() != expected["template_sha256"]):
            raise ContextRejected("context_unverified")
        rendered = control(connection, peer, "/apply-template", {"messages": messages})["prompt"]
        if not isinstance(rendered, str) or not rendered:
            raise ContextRejected("context_unverified")
        if contextual:
            content = messages[0]["content"]
            if rendered.count(content) != 1:
                raise ContextRejected("context_unverified")
            literal = token_ids(connection, peer, content, add_special=False, parse_special=False)
            parsed = token_ids(connection, peer, content, add_special=False, parse_special=True)
            if literal != parsed:
                raise ContextRejected("context_unverified")
        ids = token_ids(connection, peer, rendered, add_special=True, parse_special=True)
    except ContextRejected:
        raise
    except (OSError, ValueError, TypeError, KeyError, AttributeError, http.client.HTTPException):
        raise ContextRejected("context_unverified") from None
    if len(ids) + MAX_OUTPUT_TOKENS > capacity:
        raise ContextRejected("context_limit")
    return len(ids)


def stream(port, prompt, expected=None, contextual=False):
    payload = {
        "messages": [{"role": "user", "content": prompt}],
        "stream": True,
        "stream_options": {"include_usage": True},
        "max_tokens": MAX_OUTPUT_TOKENS,
        "temperature": 0,
    }
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=15)
    try:
        measured_prompt = None
        if expected is not None:
            measured_prompt = admit_context(connection, payload["messages"], expected, contextual)
            payload["model"] = expected["model_alias"]
        connection.request("POST", "/v1/chat/completions", json.dumps(payload),
                           {"Content-Type": "application/json", "Accept": "text/event-stream"})
        response = connection.getresponse()
        if response.status != 200 or not response.getheader("content-type", "").startswith("text/event-stream"):
            raise ValueError("unexpected model response")
        usage = None
        finish = None
        for _ in range(1024):
            line = response.readline(MAX_LINE + 1)
            if not line or len(line) > MAX_LINE:
                raise ValueError("incomplete or oversized model stream")
            if not line.startswith(b"data:"):
                continue
            frame = line[5:].strip()
            if frame == b"[DONE]":
                if finish not in ("stop", "length"):
                    raise ValueError("model did not report an accepted completion")
                if measured_prompt is not None and usage is not None:
                    if (usage.get("prompt_tokens", measured_prompt) != measured_prompt
                            or usage.get("completion_tokens", 0) > MAX_OUTPUT_TOKENS):
                        raise ValueError("model usage diverged from the admitted budget")
                emit(type="finished", reason=finish, usage=usage)
                return
            chunk = json.loads(frame)
            usage = counters(chunk.get("usage")) or usage
            choices = chunk.get("choices", [])
            if not choices:
                continue
            choice = choices[0]
            delta = choice.get("delta", {})
            if delta.get("tool_calls"):
                raise ValueError("model suggested an unavailable capability")
            content = delta.get("content")
            if isinstance(content, str) and content:
                emit(type="text", text=content)
            if choice.get("finish_reason"):
                finish = choice["finish_reason"]
        raise ValueError("event budget exhausted")
    finally:
        connection.close()


if __name__ == "__main__":
    signal.alarm(45)
    try:
        prompt = sys.stdin.buffer.read(MAX_PROMPT + 1)
        if not prompt.strip() or len(prompt) > MAX_PROMPT:
            raise ValueError("invalid prompt")
        expected = json.loads(sys.argv[2]) if len(sys.argv) > 2 else None
        contextual = len(sys.argv) > 3 and sys.argv[3] == "attached"
        stream(int(sys.argv[1]), prompt.decode(), expected, contextual)
    except ContextRejected as rejected:
        emit(type="error", code=rejected.code, message="Local model context was not admitted")
    except (OSError, ValueError, TypeError, AttributeError, IndexError, http.client.HTTPException):
        sys.exit(1)
