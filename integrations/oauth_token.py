"""OAuth2 token endpoint helper.

Reads one JSON request on stdin and prints one JSON reply on stdout. Client
credentials, authorization codes and refresh tokens arrive only as named
environment variables; nothing is written to disk or to stderr.
"""
import base64
import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request

# The server starts this helper in isolated mode, which leaves its own folder
# off the import path.
sys.path.append(os.path.dirname(os.path.abspath(__file__)))
from net_guard import send_fixed  # noqa: E402

MAX_REPLY = 65_536


def reply(**fields):
    sys.stdout.write(json.dumps(fields))
    return 0


def env(name):
    if not isinstance(name, str) or not name:
        return None
    return os.environ.get(name) or None


def main():
    try:
        request = json.loads(sys.stdin.read(65_536))
    except ValueError:
        return reply(ok=False, error="invalid request")
    token_url = request.get("token_url")
    grant = request.get("grant_type")
    if not isinstance(token_url, str) or not token_url.startswith(("https://", "http://")):
        return reply(ok=False, error="invalid token_url")
    parsed = urllib.parse.urlparse(token_url)
    local = parsed.hostname in {"127.0.0.1", "localhost", "::1"}
    if parsed.scheme != "https" and not local:
        return reply(ok=False, error="token_url must use https")
    client_id = env(request.get("client_id_env"))
    if not client_id:
        return reply(ok=False, error="client id environment variable is not configured")
    client_secret = env(request.get("client_secret_env"))
    form = {"grant_type": grant}
    if grant == "authorization_code":
        code = env("REDDINGTON_OAUTH_CODE")
        if not code:
            return reply(ok=False, error="missing authorization code")
        form["code"] = code
        form["redirect_uri"] = str(request.get("redirect_uri") or "")
        verifier = env("REDDINGTON_OAUTH_VERIFIER")
        if verifier:
            form["code_verifier"] = verifier
    elif grant == "refresh_token":
        refresh = env("REDDINGTON_OAUTH_REFRESH") or env(request.get("refresh_token_env"))
        if not refresh:
            return reply(ok=False, error="no refresh token is available")
        form["refresh_token"] = refresh
    elif grant == "client_credentials":
        if not client_secret:
            return reply(ok=False, error="client secret environment variable is not configured")
    else:
        return reply(ok=False, error="unsupported grant type")
    scopes = request.get("scopes")
    if isinstance(scopes, str) and scopes and grant != "refresh_token":
        form["scope"] = scopes
    headers = {"Content-Type": "application/x-www-form-urlencoded", "Accept": "application/json"}
    if client_secret:
        basic = base64.b64encode(f"{client_id}:{client_secret}".encode()).decode("ascii")
        headers["Authorization"] = f"Basic {basic}"
    else:
        form["client_id"] = client_id
    outbound = urllib.request.Request(
        token_url, data=urllib.parse.urlencode(form).encode(), headers=headers, method="POST"
    )
    try:
        with send_fixed(outbound, 15) as response:
            raw = response.read(MAX_REPLY)
    except urllib.error.HTTPError as error:
        # The provider's error code is safe to show; its body may echo secrets.
        code = ""
        try:
            code = str(json.loads(error.read(MAX_REPLY)).get("error") or "")[:80]
        except (ValueError, AttributeError):
            pass
        return reply(ok=False, error=f"token endpoint returned HTTP {error.code}" + (f" ({code})" if code else ""))
    except (urllib.error.URLError, OSError, ValueError):
        return reply(ok=False, error="token endpoint is unreachable")
    try:
        body = json.loads(raw)
    except ValueError:
        body = dict(urllib.parse.parse_qsl(raw.decode("utf-8", "replace")))
    token = body.get("access_token") if isinstance(body, dict) else None
    if not isinstance(token, str) or not token:
        return reply(ok=False, error="token endpoint returned no access_token")
    expires = body.get("expires_in")
    try:
        expires = max(30, min(int(expires), 86_400 * 30))
    except (TypeError, ValueError):
        expires = 3_600
    refresh = body.get("refresh_token")
    return reply(
        ok=True,
        access_token=token,
        expires_in=expires,
        refresh_token=refresh if isinstance(refresh, str) and refresh else None,
        scope=str(body.get("scope") or "")[:400],
    )


if __name__ == "__main__":
    sys.exit(main())
