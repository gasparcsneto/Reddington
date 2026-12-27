"""Import cURL against a real server: a pasted command becomes the binding of
an HTTP node, the node sends what curl would send, and no credential of the
command is returned, stored or sent. The credential comes back through an
env var, as for every node."""

import json
import os
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import parse_qsl, urlsplit

from server_harness import launch, test_binary
from studio_phase41_access_roles_smoke import call as signed_call, new_member
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step

# What a person would paste, and what must never come back.
SECRETS = ("tok_live_5d41402abc4b2a76", "hunter2-p101", "sess-p101-9911", "key-P101-AAAABBBB")
ENV_TOKEN = "env-token-p101-from-the-environment"
seen = []


class Echo(BaseHTTPRequestHandler):
    """Records each request as it arrived and answers with a small JSON."""

    def log_message(self, *args):
        return

    def answer(self):
        length = int(self.headers.get("Content-Length") or 0)
        parts = urlsplit(self.path)
        seen.append({
            "method": self.command, "path": parts.path, "query": sorted(parse_qsl(parts.query, keep_blank_values=True)),
            "headers": {name.lower(): value for name, value in self.headers.items()},
            "body": self.rfile.read(length).decode() if length else "",
        })
        body = json.dumps({"received": True}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = answer


def read(base, command, status=200):
    reply = call(base, "/api/integrations/curl/import", method="POST", payload={"command": command}, status=status)
    text = json.dumps(reply)
    for secret in SECRETS:
        assert secret not in text, (secret, text)
    return reply


def sent(base, identity, binding):
    """Saves an HTTP node with this binding, runs it, and returns the request the site received."""
    node = {"id": "call", "kind": "http", "http": {**binding, "allow_private_hosts": True, "timeout_ms": 5000}}
    call(base, "/api/workflows", method="POST", status=201,
         payload={"expected_revision": None, "workflow": chain(identity, [node])})
    before = len(seen)
    run = run_to_end(base, identity, {})
    assert run["state"] == "succeeded", run
    assert step(run, "call")["output"]["status"] == 200, step(run, "call")
    assert len(seen) == before + 1, seen[before:]
    return seen[-1]


def in_files(database, needle):
    return any(needle.encode() in path.read_bytes() for path in Path(database).parent.glob(Path(database).name + "*"))


def main():
    binary = test_binary()
    site = ThreadingHTTPServer(("127.0.0.1", 0), Echo)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    target = f"http://127.0.0.1:{site.server_address[1]}"
    saved = {name: os.environ.get(name) for name in ("P101_TOKEN", "REDDINGTON_AUTH_FILE")}
    os.environ["P101_TOKEN"] = ENV_TOKEN
    os.environ.pop("REDDINGTON_AUTH_FILE", None)
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase101.sqlite"
            with launch(binary, database) as base:
                # A command as an API's documentation gives it, with every kind of credential.
                imported = read(base, f"""curl -X POST '{target}/v1/items?page=2&api_key={SECRETS[3]}' \\
  -u admin:{SECRETS[1]} \\
  -H 'Authorization: Bearer {SECRETS[0]}' \\
  -H 'Content-Type: application/json' \\
  -H 'X-Trace: p101' \\
  -b 'session={SECRETS[2]}' \\
  --data-raw '{{"name":"cup","tags":["a","b"],"price":12.5}}' \\
  --compressed -sS | jq .""")
                assert imported["http"] == {
                    "method": "POST", "url": f"{target}/v1/items",
                    "headers": {"Content-Type": "application/json", "X-Trace": "p101"},
                    "query_params": {"page": "2"},
                    "body_json": {"name": "cup", "tags": ["a", "b"], "price": 12.5},
                    "timeout_ms": 10000, "allow_private_hosts": False,
                }, imported["http"]
                assert [(item["kind"], item["name"]) for item in imported["left_out"]] == [
                    ("user", "-u"), ("header", "Cookie"), ("header", "Authorization"), ("query", "api_key")], imported
                assert all(item["reason"] == "credential" for item in imported["left_out"])
                assert imported["credential"] == {"kind": "basic", "name": None, "profile_kind": "basic_auth"}
                assert imported["ignored"] == ["--compressed", "-s", "-S"], imported["ignored"]
                notes = " ".join(imported["notes"])
                assert "private network" in notes and "left out" in notes, notes

                # The node sends what curl would send, less the credentials.
                got = sent(base, "p101-json", imported["http"])
                assert (got["method"], got["path"], got["query"]) == ("POST", "/v1/items", [("page", "2")]), got
                assert json.loads(got["body"]) == {"name": "cup", "tags": ["a", "b"], "price": 12.5}, got
                assert got["headers"]["content-type"] == "application/json" and got["headers"]["x-trace"] == "p101", got
                assert "authorization" not in got["headers"] and "cookie" not in got["headers"], got["headers"]

                # The credential comes back the way a workflow holds one: by the name of an env var.
                got = sent(base, "p101-auth", {**imported["http"], "auth_env_var": "P101_TOKEN"})
                assert got["headers"]["authorization"] == f"Bearer {ENV_TOKEN}", got["headers"]

                # Form data is joined as curl joins it and marked as curl marks it.
                form = read(base, f"curl {target}/login -d user=ana -d 'city=são paulo' --data-urlencode 'note=a&b c'")
                assert form["http"]["method"] == "POST" and form["left_out"] == [], form
                got = sent(base, "p101-form", form["http"])
                assert got["body"] == "user=ana&city=são paulo&note=a%26b%20c", got["body"]
                assert got["headers"]["content-type"] == "application/x-www-form-urlencoded", got["headers"]

                # -G moves the data into the query; short options may be joined.
                query = read(base, f"curl -sSG -m 3 {target}/search -d q=green+tea --data-urlencode 'near=são paulo' -A probe/1")
                assert query["http"]["method"] == "GET" and query["http"]["timeout_ms"] == 3000, query
                got = sent(base, "p101-query", query["http"])
                assert got["method"] == "GET" and got["body"] == "", got
                assert got["query"] == [("near", "são paulo"), ("q", "green tea")], got["query"]
                assert got["headers"]["user-agent"] == "probe/1", got["headers"]

                # A browser's "Copy as cURL (bash)".
                copied = read(base, f"curl '{target}/api/cart' \\\n  -H 'accept: */*' \\\n  -H 'cookie: sid={SECRETS[2]}' \\\n"
                                    f"  -H 'Host: shop.example.com' \\\n  --data-raw $'{{\"note\":\"it\\'s \\u00e9\"}}' \\\n  --insecure")
                assert copied["http"]["body_json"] == {"note": "it's é"}, copied
                assert copied["http"]["headers"] == {"accept": "*/*"}, copied
                assert any("always checks it" in note for note in copied["notes"]), copied["notes"]
                got = sent(base, "p101-copied", copied["http"])
                assert json.loads(got["body"]) == {"note": "it's é"} and "cookie" not in got["headers"], got

                # What cannot be imported is refused with a reason that repeats nothing pasted.
                for command, part in (
                        (f"curl -I {target}/x", "HEAD"),
                        (f"curl --frobnicate {target}/x", "--frobnicate"),
                        (f"curl {target}/x -H 'Authorization: Bearer {SECRETS[0]}", "quote"),
                        (f"wget {target}/x --header 'Authorization: Bearer {SECRETS[0]}'", "does not start with curl"),
                        (f"curl {target}/a {target}/b -u a:{SECRETS[1]}", "more than one address"),
                        (f"curl ftp://u:{SECRETS[1]}@example.com/x", "only http and https"),
                        ("", "no command"),
                ):
                    refused = read(base, command, status=400)
                    assert part in refused["message"], (command, refused)
                call(base, "/api/integrations/curl/import", method="POST", payload={"command": 7}, status=400)
                call(base, "/api/integrations/curl/import", method="POST", payload={}, status=400)

                # Importing stores nothing: no workflow, no audit entry, no run.
                audit = json.dumps(call(base, "/api/audit?limit=200"))
                assert "curl" not in audit.lower(), audit[:400]
                for secret in SECRETS:
                    assert secret not in audit
            for secret in SECRETS:
                assert not in_files(database, secret), f"{secret} is in the database files"
            # The env var's value is not there either: only its name is.
            assert not in_files(database, ENV_TOKEN) and in_files(database, "P101_TOKEN")
            # Nothing pasted reached the site.
            everything = json.dumps(seen)
            for secret in SECRETS:
                assert secret not in everything, secret

            # With sign-in on, a viewer cannot import; an editor can.
            entries, tokens = [], {}
            for member_id, role in (("olga", "owner"), ("edu", "editor"), ("vera", "viewer")):
                entry, tokens[member_id] = new_member(binary, member_id, role)
                entries.append(entry)
            auth = Path(tmp) / "auth.json"
            auth.touch(mode=0o600)
            auth.write_text(json.dumps(entries))
            os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
            with launch(binary, database) as base:
                body = {"command": f"curl {target}/x"}
                signed_call(base, "/api/integrations/curl/import", method="POST", payload=body, status=401)
                session = {member: signed_call(base, "/api/session", method="POST",
                                                payload={"id": member, "token": tokens[member]})["token"]
                           for member in tokens}
                signed_call(base, "/api/integrations/curl/import", token=session["vera"], method="POST", payload=body, status=403)
                allowed = signed_call(base, "/api/integrations/curl/import", token=session["edu"], method="POST", payload=body)
                assert allowed["http"]["url"] == f"{target}/x", allowed
    finally:
        site.shutdown()
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
    print("phase 101 curl import smoke: ok", json.dumps({"requests_sent": len(seen)}))


if __name__ == "__main__":
    main()
