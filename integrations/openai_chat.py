"""Call a bounded OpenAI-compatible chat completions endpoint.

The helper reads a JSON request from stdin. API keys are taken only from the
named environment variable and are never written to stdout or stderr.
"""

import datetime
import email.utils
import json
import os
import sys
import time
import urllib.error
import urllib.request

# The server starts this helper in isolated mode, which leaves its own folder
# off the import path.
sys.path.append(os.path.dirname(os.path.abspath(__file__)))
from net_guard import send_fixed  # noqa: E402

MAX_REQUEST = 262_144
MAX_RESPONSE = 32_768
MAX_TEXT = 32_768
MAX_IMAGES = 4
MAX_STREAM_BYTES = 1_048_576
MAX_LINE = 65_536
MAX_STREAM_MS = 300_000


def emit(value):
    json.dump(value, sys.stdout)
    sys.stdout.write("\n")
    sys.stdout.flush()


def stream_completion(http_request, timeout_ms, completion):
    """Relay OpenAI-compatible SSE deltas as NDJSON lines, then the full text."""
    deadline = time.monotonic() + MAX_STREAM_MS / 1000
    parts = []
    size = 0
    consumed = 0
    finished = False
    try:
        with send_fixed(http_request, timeout_ms / 1000) as response:
            if "text/event-stream" not in (response.headers.get("Content-Type") or ""):
                payload = response.read(MAX_RESPONSE + 1)
                if len(payload) > MAX_RESPONSE:
                    return fail("provider response exceeds 32 KiB")
                try:
                    text = json.loads(payload.decode("utf-8"))["choices"][0]["message"]["content"]
                except (UnicodeDecodeError, json.JSONDecodeError, KeyError, IndexError, TypeError):
                    return fail("provider response is not a chat completion")
                if not isinstance(text, str) or len(text.encode("utf-8")) > MAX_TEXT:
                    return fail("provider text is invalid")
                if text:
                    emit({"delta": text})
                emit({"ok": True, "text": text})
                return 0
            while True:
                # One line at a time and never more than a line's worth: a
                # stream without line breaks is not read into memory whole.
                raw = response.readline(MAX_LINE + 1)
                if not raw:
                    break
                consumed += len(raw)
                if len(raw) > MAX_LINE or consumed > MAX_STREAM_BYTES or time.monotonic() > deadline:
                    return fail("provider stream exceeds its bounds")
                line = raw.decode("utf-8", "replace").strip()
                if not line.startswith("data:"):
                    continue
                data = line[5:].strip()
                if data == "[DONE]":
                    finished = True
                    break
                try:
                    frame = json.loads(data)
                except json.JSONDecodeError:
                    continue
                if isinstance(frame, dict) and frame.get("error"):
                    # Sent in place of the rest of the answer. What came
                    # before it is half an answer, not a result.
                    return fail("provider reported an error while answering")
                try:
                    choice = frame["choices"][0]
                    delta = choice.get("delta", {}).get("content")
                    finished = finished or choice.get("finish_reason") is not None
                except (KeyError, IndexError, TypeError, AttributeError):
                    continue
                if not isinstance(delta, str) or not delta:
                    continue
                size += len(delta.encode("utf-8"))
                if size > MAX_TEXT:
                    return fail("provider text is invalid")
                parts.append(delta)
                emit({"delta": delta})
    except urllib.error.HTTPError as error:
        if refused_temperature(error, completion):
            return REFUSED_TEMPERATURE
        return fail(f"provider returned HTTP {error.code}", asked_wait_ms(error))
    except Exception:
        return fail("provider request failed")
    if not finished:
        return fail("provider stream ended before the answer was complete")
    emit({"ok": True, "text": "".join(parts)})
    return 0


def fail(message, wait_ms=None):
    answer = {"ok": False, "error": message}
    if wait_ms:
        answer["retry_after_ms"] = wait_ms
    json.dump(answer, sys.stdout)
    sys.stdout.write("\n")
    return 1


# The longest wait this helper can report: as many seconds as its caller
# counts. A provider's wait is never reported as shorter than it asked;
# one longer than this is reported as this, which no step waits for.
MAX_WAIT_MS = 4_294_967_295_000


def asked_wait_ms(error, now=None):
    """How long a provider that refused for now asked to wait, in milliseconds.

    Read from an answer with status 429 or 503: `retry-after-ms`, or
    `Retry-After` as whole seconds or as an HTTP date. None when the answer
    names no wait, or names one that cannot be read.
    """
    if error.code not in (429, 503) or error.headers is None:
        return None
    try:
        exact = error.headers.get("retry-after-ms")
        plain = error.headers.get("Retry-After")
        if exact is not None and exact.strip().isdigit():
            wait = int(exact.strip())
        elif plain is None:
            return None
        elif plain.strip().isdigit():
            wait = int(plain.strip()) * 1000
        else:
            until = email.utils.parsedate_to_datetime(plain.strip())
            if until.tzinfo is None:
                until = until.replace(tzinfo=datetime.timezone.utc)
            now = now or datetime.datetime.now(datetime.timezone.utc)
            wait = int((until - now).total_seconds() * 1000)
    except (TypeError, ValueError, OverflowError):
        return None
    return min(wait, MAX_WAIT_MS) if wait > 0 else None


def main():
    raw = sys.stdin.buffer.read(MAX_REQUEST + 1)
    if len(raw) > MAX_REQUEST:
        return fail("request exceeds 256 KiB")
    try:
        request = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return fail("invalid request JSON")
    if not isinstance(request, dict):
        return fail("invalid request JSON")
    url = request.get("url")
    model = request.get("model")
    prompt = request.get("prompt")
    env_name = request.get("api_key_env")
    timeout_ms = request.get("timeout_ms", 35_000)
    if not isinstance(url, str) or not url.startswith(("http://", "https://")):
        return fail("invalid provider URL")
    if "@" in url.split("://", 1)[-1].split("/", 1)[0]:
        return fail("provider URL must not include credentials")
    if not isinstance(model, str) or not model.strip() or not isinstance(prompt, str) or not prompt.strip():
        return fail("model and prompt are required")
    if type(timeout_ms) is not int or not 1_000 <= timeout_ms <= 40_000:
        return fail("invalid timeout")
    headers = {"Content-Type": "application/json", "Accept": "application/json"}
    if env_name is not None:
        if not isinstance(env_name, str) or env_name not in os.environ or not os.environ[env_name]:
            return fail("referenced secret is not configured")
        headers["Authorization"] = f"Bearer {os.environ[env_name]}"
    images = request.get("images") or []
    if images and not isinstance(images, list):
        return fail("images must be a list of data URIs")
    content = prompt
    if images:
        blocks = [{"type": "text", "text": prompt}]
        for item in images[:MAX_IMAGES]:
            if not isinstance(item, str) or not item.startswith("data:image/"):
                return fail("vision images must be image data URIs")
            blocks.append({"type": "image_url", "image_url": {"url": item}})
        content = blocks
    stream = request.get("stream", False)
    if type(stream) is not bool:
        return fail("stream must be a boolean")
    system = request.get("system")
    if system is not None and (not isinstance(system, str) or len(system) > 8_192):
        return fail("invalid system prompt")
    messages = [{"role": "user", "content": content}]
    if system and system.strip():
        messages.insert(0, {"role": "system", "content": system})
    completion = {
        "model": model,
        "messages": messages,
        "temperature": 0,
    }
    most = request.get("max_tokens")
    if most is not None:
        if type(most) is not int or not 1 <= most <= 32_768:
            return fail("invalid max_tokens")
        completion["max_tokens"] = most
    if stream:
        completion["stream"] = True
        headers["Accept"] = "text/event-stream, application/json"
    outcome = ask(url, completion, headers, stream, timeout_ms)
    if outcome is REFUSED_TEMPERATURE:
        # Some models accept only their default temperature. The answer is
        # worth more than the setting: ask once more without it.
        del completion["temperature"]
        outcome = ask(url, completion, headers, stream, timeout_ms)
        if outcome is REFUSED_TEMPERATURE:
            return fail("provider returned HTTP 400")
    return outcome


REFUSED_TEMPERATURE = object()


def refused_temperature(error, completion):
    """True when a 400 answer is about the temperature we sent."""
    if error.code != 400 or "temperature" not in completion:
        return False
    try:
        detail = error.read(4_096).decode("utf-8", "replace") if error.fp else ""
    except Exception:
        return False
    return "temperature" in detail.lower()


def ask(url, completion, headers, stream, timeout_ms):
    body = json.dumps(completion).encode("utf-8")
    http_request = urllib.request.Request(url, data=body, headers=headers, method="POST")
    if stream:
        return stream_completion(http_request, timeout_ms, completion)
    try:
        with send_fixed(http_request, timeout_ms / 1000) as response:
            payload = response.read(MAX_RESPONSE + 1)
    except urllib.error.HTTPError as error:
        if refused_temperature(error, completion):
            return REFUSED_TEMPERATURE
        return fail(f"provider returned HTTP {error.code}", asked_wait_ms(error))
    except Exception:
        return fail("provider request failed")
    if len(payload) > MAX_RESPONSE:
        return fail("provider response exceeds 32 KiB")
    try:
        decoded = json.loads(payload.decode("utf-8"))
        text = decoded["choices"][0]["message"]["content"]
    except (UnicodeDecodeError, json.JSONDecodeError, KeyError, IndexError, TypeError):
        return fail("provider response is not a chat completion")
    if not isinstance(text, str) or len(text.encode("utf-8")) > MAX_TEXT:
        return fail("provider text is invalid")
    json.dump({"ok": True, "text": text}, sys.stdout)
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
