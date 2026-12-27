"""Probe local or remote model endpoints with bounded GET requests.

The helper reads a JSON request from stdin. API keys are taken only from the
named environment variable and are never written to stdout or stderr.
"""

from concurrent.futures import ThreadPoolExecutor, as_completed
import json
import os
import sys
import urllib.error
import urllib.request

MAX_REQUEST = 16_384
MAX_RESPONSE = 65_536
MAX_URLS = 24
MIN_TIMEOUT_MS = 200
MAX_TIMEOUT_MS = 4_000


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def fail(message):
    json.dump({"ok": False, "error": message, "results": []}, sys.stdout)
    sys.stdout.write("\n")
    return 1


def valid_url(url):
    if not isinstance(url, str) or not url.startswith(("http://", "https://")):
        return False
    host = url.split("://", 1)[-1].split("/", 1)[0]
    return bool(host) and "@" not in host and "?" not in url and "#" not in url


def fetch(url, headers, timeout_s):
    request = urllib.request.Request(url, headers=headers, method="GET")
    opener = urllib.request.build_opener(NoRedirect)
    try:
        with opener.open(request, timeout=timeout_s) as response:
            payload = response.read(MAX_RESPONSE + 1)
            status = response.status
    except urllib.error.HTTPError as error:
        payload = error.read(MAX_RESPONSE + 1) if error.fp else b""
        status = error.code
    except Exception:
        return {"ok": False, "status": 0, "error": "endpoint request failed"}
    if len(payload) > MAX_RESPONSE:
        return {"ok": False, "status": status, "error": "endpoint response exceeds 64 KiB"}
    body = None
    if payload:
        try:
            # `NaN` and `Infinity` are refused: they would be written back as invalid JSON.
            body = json.loads(payload.decode("utf-8"), parse_constant=not_json)
        except ValueError:
            body = None
    return {"ok": 200 <= status < 300, "status": status, "body": body}


def not_json(name):
    raise ValueError(f"{name} is not JSON")


def main():
    raw = sys.stdin.buffer.read(MAX_REQUEST + 1)
    if len(raw) > MAX_REQUEST:
        return fail("request exceeds 16 KiB")
    try:
        request = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return fail("invalid request JSON")
    if not isinstance(request, dict):
        return fail("invalid request JSON")
    timeout_ms = request.get("timeout_ms", 1_500)
    urls = request.get("urls")
    env_name = request.get("api_key_env")
    if type(timeout_ms) is not int or not MIN_TIMEOUT_MS <= timeout_ms <= MAX_TIMEOUT_MS:
        return fail("invalid timeout")
    if not isinstance(urls, list) or not urls or len(urls) > MAX_URLS:
        return fail("invalid discovery URL list")
    headers = {"Accept": "application/json"}
    if env_name is not None:
        if not isinstance(env_name, str) or env_name not in os.environ or not os.environ[env_name]:
            return fail("referenced secret is not configured")
        headers["Authorization"] = f"Bearer {os.environ[env_name]}"
    prepared = []
    for item in urls:
        if not isinstance(item, dict):
            return fail("invalid discovery URL list")
        ident = item.get("id")
        url = item.get("url")
        if not isinstance(ident, str) or not ident or not valid_url(url):
            return fail("invalid discovery URL")
        prepared.append((ident, url))
    timeout_s = timeout_ms / 1000
    results = []
    workers = min(8, len(prepared))
    with ThreadPoolExecutor(max_workers=workers) as pool:
        futures = {
            pool.submit(fetch, url, headers, timeout_s): ident for ident, url in prepared
        }
        for future in as_completed(futures):
            ident = futures[future]
            try:
                result = future.result()
            except Exception:
                result = {"ok": False, "status": 0, "error": "endpoint request failed"}
            result["id"] = ident
            results.append(result)
    json.dump({"ok": True, "results": results}, sys.stdout)
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
