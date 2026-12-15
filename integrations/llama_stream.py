"""Stream bounded text from an operator-selected llama.cpp port on IPv4 loopback."""

import http.client
import json
import signal
import sys

MAX_LINE = 16_384
MAX_PROMPT = 4_096
MAX_OUTPUT_TOKENS = 96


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


def stream(port, prompt):
    payload = {
        "messages": [{"role": "user", "content": prompt}],
        "stream": True,
        "stream_options": {"include_usage": True},
        "max_tokens": MAX_OUTPUT_TOKENS,
        "temperature": 0,
    }
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=15)
    try:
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
        stream(int(sys.argv[1]), prompt.decode())
    except (OSError, ValueError, TypeError, AttributeError, IndexError, http.client.HTTPException):
        sys.exit(1)
