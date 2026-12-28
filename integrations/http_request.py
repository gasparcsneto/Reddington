"""Call a bounded HTTP endpoint for workflow `http` nodes.

The helper reads a JSON request from stdin. Bearer tokens are taken only from
the named environment variable and are never written to stdout or stderr.
"""

import email.message
import json
import os
import re
import secrets
import stat
import sys
import time
import urllib.error
import urllib.request
from urllib.parse import unquote, urlparse

# The server starts this helper in isolated mode, which leaves its own folder
# off the import path.
sys.path.append(os.path.dirname(os.path.abspath(__file__)))
from net_guard import guarded_opener, origin, private_host  # noqa: E402

MAX_REQUEST = 65_536
MAX_RESPONSE = 32_768
# A multipart form: how many parts, and what its files may weigh together.
MAX_PARTS = 16
MAX_PARTS_BYTES = 10 * 1024 * 1024
# A response kept as a file: what a File Vault file may weigh.
MAX_SAVE = 10 * 1024 * 1024
MEDIA_TYPE = re.compile(r"[a-z0-9!#$&^_.+-]{1,60}/[a-z0-9!#$&^_.+-]{1,60}")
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


def quotable(text, limit):
    """Text that may stand between quotes in a part's header."""
    return (isinstance(text, str) and 0 < len(text) <= limit
            and not any(ch in '"\\' or ord(ch) < 32 or ord(ch) == 127 for ch in text))


def build_multipart(parts):
    """The body of a multipart form and its Content-Type, or `(None, why)`.

    A part is `{name, value}` or `{name, path, filename, content_type}`; the
    path is one the runtime found in the workflow's own workspace. The
    boundary is random, and checked not to stand in what is sent.
    """
    if not isinstance(parts, list) or not 0 < len(parts) <= MAX_PARTS:
        return None, "multipart must be a list of 1 to 16 parts"
    pieces = []
    files_bytes = 0
    for part in parts:
        if not isinstance(part, dict) or not quotable(part.get("name"), 128):
            return None, "a multipart part needs a name"
        name = part["name"]
        if isinstance(part.get("value"), str) and "path" not in part:
            pieces.append((f'Content-Disposition: form-data; name="{name}"', None, part["value"].encode("utf-8")))
            continue
        path, filename, content_type = part.get("path"), part.get("filename"), part.get("content_type")
        if not isinstance(path, str) or not os.path.isabs(path) or not quotable(filename, 180) or "/" in filename:
            return None, "a multipart file needs a path and a file name"
        if not quotable(content_type, 100) or any(ch in content_type for ch in " ;,"):
            return None, "a multipart file needs a content type"
        try:
            # Opened without following a link, and only a regular file is read.
            descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
        except OSError:
            return None, "a multipart file could not be read"
        with os.fdopen(descriptor, "rb") as handle:
            if not stat.S_ISREG(os.fstat(handle.fileno()).st_mode):
                return None, "a multipart file could not be read"
            content = handle.read(MAX_PARTS_BYTES - files_bytes + 1)
        files_bytes += len(content)
        if files_bytes > MAX_PARTS_BYTES:
            return None, "the files of the form exceed 10 MiB"
        pieces.append((f'Content-Disposition: form-data; name="{name}"; filename="{filename}"',
                       f"Content-Type: {content_type}", content))
    for _ in range(8):
        boundary = "reddington-" + secrets.token_hex(16)
        marker = boundary.encode("ascii")
        if not any(marker in content for _, _, content in pieces):
            break
    else:
        return None, "no boundary could be chosen"
    body = bytearray()
    for disposition, type_line, content in pieces:
        body += b"--" + marker + b"\r\n" + disposition.encode("utf-8") + b"\r\n"
        if type_line:
            body += type_line.encode("ascii") + b"\r\n"
        body += b"\r\n" + content + b"\r\n"
    body += b"--" + marker + b"--\r\n"
    return bytes(body), f"multipart/form-data; boundary={boundary}"


def suggested_name(headers, url):
    """A file name for a kept response: what `Content-Disposition` says, else the
    end of the address. Only letters, digits, dots, dashes, underscores and
    spaces are handed on, and never a folder."""
    name = ""
    disposition = next((value for key, value in headers.items() if key.lower() == "content-disposition"), "")
    if disposition:
        try:
            message = email.message.Message()
            message["Content-Disposition"] = disposition
            name = message.get_filename() or ""
        except Exception:
            name = ""
    if not isinstance(name, str) or not name:
        name = unquote(urlparse(url).path.rsplit("/", 1)[-1])
    name = name.replace("\\", "/").rsplit("/", 1)[-1]
    name = "".join(ch if ch.isascii() and (ch.isalnum() or ch in "._- ") else "_" for ch in name)
    return name.strip().strip(".")[:180] or None


def keep(path, content):
    """Writes a response into the file the runtime made for it; it is not created here."""
    try:
        descriptor = os.open(path, os.O_WRONLY | os.O_NOFOLLOW | os.O_TRUNC)
        with os.fdopen(descriptor, "wb") as handle:
            if not stat.S_ISREG(os.fstat(handle.fileno()).st_mode):
                return False
            handle.write(content)
    except OSError:
        return False
    return True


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
    save_to = request.get("save_to")
    if save_to is not None and (not isinstance(save_to, str) or not os.path.isabs(save_to)):
        return fail("invalid save_to")
    data = None
    multipart = request.get("multipart")
    if body is not None and multipart is not None:
        return fail("a request has one body")
    if body is not None:
        if not isinstance(body, str):
            return fail("body must be text")
        data = body.encode("utf-8")
        outbound.setdefault("Content-Type", "application/json")
    if multipart is not None:
        if any(key.lower() == "content-type" for key in outbound):
            return fail("a multipart form sets its own Content-Type")
        data, built = build_multipart(multipart)
        if data is None:
            return fail(built)
        outbound["Content-Type"] = built
    started = time.monotonic()
    http_request = urllib.request.Request(url, data=data, headers=outbound, method=method)
    kept = None
    try:
        opener = guarded_opener(Redirects(secret_headers, allow_private), allow_private=allow_private)
        with opener.open(http_request, timeout=timeout_ms / 1000) as response:
            status = response.status
            response_headers = header_map(response.headers)
            final_url = response.geturl()
            if save_to is not None and 200 <= status < 300:
                # Kept as a file: read whole, up to what a file may weigh.
                kept = response.read(MAX_SAVE + 1)
                payload = b""
            else:
                payload = response.read(max_response + 1)
    except urllib.error.HTTPError as error:
        payload = error.read(max_response + 1)
        status = error.code
        response_headers = header_map(error.headers) if error.headers else {}
    except Exception:
        return fail("HTTP request failed")
    content_type = response_headers.get("Content-Type") or response_headers.get("content-type")
    if kept is not None:
        if len(kept) > MAX_SAVE:
            return fail("HTTP response exceeds the file size limit")
        if not keep(save_to, kept):
            return fail("the response could not be kept")
        media = str(content_type or "").split(";")[0].strip().lower()
        emit({
            "ok_helper": True,
            "status": status,
            "ok": True,
            "headers_subset": redact_headers(response_headers),
            "body_json_or_text": None,
            "duration_ms": int((time.monotonic() - started) * 1000),
            "saved_bytes": len(kept),
            "content_type": media if MEDIA_TYPE.fullmatch(media) else None,
            "suggested_filename": suggested_name(response_headers, final_url),
        })
        return 0
    truncated = len(payload) > max_response
    if truncated:
        # Half a JSON document is of no use to the next step. A page or other text is
        # handed on cut, and says so.
        if "json" in str(content_type or "").lower() or payload.lstrip()[:1] in (b"{", b"["):
            return fail("HTTP response exceeds the size limit")
        body = payload[:max_response].decode("utf-8", "ignore")
    elif request.get("document_text") is True:
        # The spec importer must see the original JSON object keys before
        # json.loads could silently overwrite a duplicate.
        try:
            body = payload.decode("utf-8")
        except UnicodeDecodeError:
            return fail("invalid document encoding")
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
