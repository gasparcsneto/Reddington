"""Call a bounded HTTP endpoint for workflow `http` nodes.

The helper reads a JSON request from stdin. Bearer tokens are taken only from
the named environment variable and are never written to stdout or stderr.
"""

import json
import os
import sys
import time
import urllib.error
import urllib.request
from urllib.parse import urlparse

# The server starts this helper in isolated mode, which leaves its own folder
# off the import path.
sys.path.append(os.path.dirname(os.path.abspath(__file__)))
from net_guard import guarded_opener, origin, private_host  # noqa: E402

MAX_REQUEST = 65_536
MAX_RESPONSE = 32_768
HEADER_SUBSET = {
    "content-type",
    "content-length",
    "cache-control",
    "etag",
    "location",
    "x-request-id",
    # Where a paged API names its next page.
    "link",
}


def emit(answer):
    """Writes the answer as UTF-8. Escaped to ASCII, a body in another script
    took up to six bytes a character and no longer fitted what the runtime reads."""
    sys.stdout.buffer.write(json.dumps(answer, ensure_ascii=False).encode("utf-8", "replace") + b"\n")
    sys.stdout.buffer.flush()


def fail(message):
    emit({"ok_helper": False, "error": message})
    return 1


def redact_headers(headers):
    subset = {}
    for key, value in headers.items():
        lowered = key.lower()
        if "authorization" in lowered or "cookie" in lowered:
            subset[key] = "[redacted]"
        elif lowered in HEADER_SUBSET:
            subset[key] = value
    return subset


def header_map(message):
    """A response's headers by name. A header sent more than once keeps its last
    value, but `Link` is one list however many lines it came on."""
    headers = {key: value for key, value in message.items()}
    links = message.get_all("Link") or []
    if len(links) > 1:
        for key in [key for key in headers if key.lower() == "link"]:
            del headers[key]
        headers["Link"] = ", ".join(links)
    return headers


def not_json(name):
    raise ValueError(f"{name} is not JSON")


def decode_body(raw, content_type):
    """The body as a JSON value when it is one, else as text. `NaN` and
    `Infinity` are not JSON: Python reads them and writes them back, and the
    runtime then cannot read the helper's answer at all."""
    text = raw.decode("utf-8", "replace")
    try:
        return json.loads(text, parse_constant=not_json)
    except ValueError:
        return text


def apply_credential_auth(outbound, spec):
    if not isinstance(spec, dict):
        return "invalid credential profile"
    kind = str(spec.get("kind") or "")
    header_name = str(spec.get("header_name") or "Authorization")
    prefix = str(spec.get("prefix") or "")
    env_name = spec.get("env_var_name")
    secondary = spec.get("secondary_env_var_name")
    if not isinstance(env_name, str) or env_name not in os.environ or not os.environ[env_name]:
        return "referenced credential environment variable is not configured"
    if kind == "basic_auth":
        if not isinstance(secondary, str) or secondary not in os.environ or not os.environ[secondary]:
            return "referenced credential environment variable is not configured"
        import base64
        token = base64.b64encode(
            f"{os.environ[env_name]}:{os.environ[secondary]}".encode("utf-8")
        ).decode("ascii")
        outbound[header_name] = f"{prefix}{token}" if prefix else f"Basic {token}"
        return None
    outbound[header_name] = f"{prefix}{os.environ[env_name]}"
    return None


class Redirects(urllib.request.HTTPRedirectHandler):
    """A redirect is followed like a first request would be allowed, and a
    credential is never carried to another origin."""

    def __init__(self, secret_headers, allow_private):
        self.secret_headers = {name.lower() for name in secret_headers}
        self.allow_private = allow_private

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        target = urlparse(newurl)
        if target.scheme not in {"http", "https"} or not target.hostname or target.username or target.password:
            raise urllib.error.URLError("redirect to an address that is not allowed")
        if not self.allow_private and private_host(target.hostname):
            raise urllib.error.URLError("redirect to a private or loopback host")
        redirected = super().redirect_request(req, fp, code, msg, headers, newurl)
        if redirected is not None and origin(newurl) != origin(req.full_url):
            for store in (redirected.headers, redirected.unredirected_hdrs):
                for name in [name for name in store if name.lower() in self.secret_headers]:
                    del store[name]
        return redirected


def main():
    raw = sys.stdin.buffer.read(MAX_REQUEST + 1)
    if len(raw) > MAX_REQUEST:
        return fail("request exceeds 64 KiB")
    try:
        request = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return fail("invalid request JSON")
    if not isinstance(request, dict):
        return fail("invalid request JSON")
    method = str(request.get("method", "GET")).upper()
    url = request.get("url")
    headers = request.get("headers") or {}
    body = request.get("body")
    env_name = request.get("auth_env_var")
    credential_auth = request.get("credential_auth")
    timeout_ms = request.get("timeout_ms", 10_000)
    # Spec imports ask for a larger reply; workflow nodes keep the 32 KiB default.
    max_response = request.get("max_response", MAX_RESPONSE)
    if type(max_response) is not int or not 1_024 <= max_response <= 1_048_576:
        return fail("invalid max_response")
    allow_private = bool(request.get("allow_private_hosts"))
    if method not in {"GET", "POST", "PUT", "PATCH", "DELETE"}:
        return fail("invalid HTTP method")
    if not isinstance(url, str) or not url.startswith(("http://", "https://")):
        return fail("invalid HTTP URL")
    parsed = urlparse(url)
    if parsed.username or parsed.password:
        return fail("HTTP URL must not include credentials")
    host = parsed.hostname or ""
    if not host:
        return fail("HTTP URL is missing a host")
    if not allow_private and private_host(host):
        return fail("private or loopback hosts require allow_private_hosts")
    if not isinstance(headers, dict):
        return fail("headers must be an object")
    if type(timeout_ms) is not int or not 100 <= timeout_ms <= 30_000:
        return fail("invalid timeout")
    outbound = {}
    secret_headers = {"authorization", "proxy-authorization", "cookie"}
    for key, value in headers.items():
        if not isinstance(key, str) or not isinstance(value, str):
            return fail("headers must be strings")
        if key.lower() in {"authorization", "proxy-authorization", "cookie"}:
            return fail("raw authorization headers are not allowed")
        outbound[key] = value
    if env_name is not None:
        if not isinstance(env_name, str) or env_name not in os.environ or not os.environ[env_name]:
            return fail("referenced secret is not configured")
        outbound["Authorization"] = f"Bearer {os.environ[env_name]}"
    if credential_auth is not None:
        applied = apply_credential_auth(outbound, credential_auth)
        if applied:
            return fail(applied)
        secret_headers.add(str(credential_auth.get("header_name") or "Authorization").lower())
    data = None
    if body is not None:
        if not isinstance(body, str):
            return fail("body must be text")
        data = body.encode("utf-8")
        outbound.setdefault("Content-Type", "application/json")
    started = time.monotonic()
    http_request = urllib.request.Request(url, data=data, headers=outbound, method=method)
    try:
        opener = guarded_opener(Redirects(secret_headers, allow_private), allow_private=allow_private)
        with opener.open(http_request, timeout=timeout_ms / 1000) as response:
            payload = response.read(max_response + 1)
            status = response.status
            response_headers = header_map(response.headers)
    except urllib.error.HTTPError as error:
        payload = error.read(max_response + 1)
        status = error.code
        response_headers = header_map(error.headers) if error.headers else {}
    except Exception:
        return fail("HTTP request failed")
    content_type = response_headers.get("Content-Type") or response_headers.get("content-type")
    truncated = len(payload) > max_response
    if truncated:
        # Half a JSON document is of no use to the next step. A page or other text is
        # handed on cut, and says so.
        if "json" in str(content_type or "").lower() or payload.lstrip()[:1] in (b"{", b"["):
            return fail("HTTP response exceeds the size limit")
        body = payload[:max_response].decode("utf-8", "ignore")
    else:
        body = decode_body(payload, content_type)
    answer = {
        "ok_helper": True,
        "status": status,
        "ok": 200 <= status < 300,
        "headers_subset": redact_headers(response_headers),
        "body_json_or_text": body,
        "duration_ms": int((time.monotonic() - started) * 1000),
    }
    if truncated:
        answer["truncated"] = True
    emit(answer)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
