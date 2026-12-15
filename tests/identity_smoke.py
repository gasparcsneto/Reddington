"""Validate the authenticated HTTP surface and optionally the Studio login flow."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
from tempfile import TemporaryDirectory
from time import monotonic, sleep
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from effects_smoke import sink
from server_harness import launch, test_binary


def auth_file(path):
    tokens = {name: secrets.token_hex(32) for name in ("operator", "alpha", "beta")}
    records = [
        {"id": name, "role": "operator" if name == "operator" else "profile",
         "profile": None if name == "operator" else name,
         "token_sha256": hashlib.sha256(token.encode()).hexdigest()}
        for name, token in tokens.items()
    ]
    path.touch(mode=0o600)
    path.write_text(json.dumps(records))
    return tokens


def call(base, path, *, token=None, payload=None, method="GET", status=200):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    data = None if payload is None else json.dumps(payload).encode()
    try:
        response = urlopen(Request(base + path, data=data, headers=headers, method=method), timeout=5)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == status, (path, response.status, status)
        assert response.headers["Cache-Control"] == "no-store"
        body = response.read()
    return json.loads(body) if body else None


def signin(base, identity, secret, status=200):
    result = call(base, "/api/session", method="POST", status=status,
                  payload={"id": identity, "token": secret})
    return result.get("token")


def in_scope_test(base, tokens, peer, database):
    assert call(base, "/api/session") == {"required": True}
    call(base, "/api/runs/1", status=401)
    call(base, "/api/runs/1/stream", status=401)
    call(base, "/api/effects/1/audit", status=401)
    assert signin(base, "operator", "f" * 64, status=401) is None
    operator = signin(base, "operator", tokens["operator"])
    alpha = signin(base, "alpha", tokens["alpha"])
    beta = signin(base, "beta", tokens["beta"])

    for path in ("/api/workflows", "/api/runs/1", "/api/runs/1/events", "/api/runs/1/stream",
                 "/api/effects", "/api/effects/1/audit"):
        call(base, path, token=alpha, status=403)
    call(base, "/api/inference", token=alpha, method="POST", payload={"prompt": "test"}, status=403)
    call(base, "/api/memory/beta/key", token=alpha, status=403)
    call(base, "/api/memory/%62eta/key", token=alpha, status=403)
    call(base, "/api/agents/beta/s1/turns", token=alpha, status=403)
    call(base, "/api/memory/alpha/key", token=alpha, method="PUT", payload={"value": "private"})
    assert call(base, "/api/memory/alpha/key", token=alpha)["value"] == "private"
    call(base, "/api/memory/alpha/key", token=beta, method="DELETE", status=403)
    turn = call(base, "/api/agents/alpha/s1/turns", token=alpha, method="POST",
                payload={"request_key": "sample", "input": "Record a turn"})

    call(base, "/api/workflows", token=operator, method="POST", payload={"workflow": {
        "schema_version": 1, "id": "scope", "name": "Identity acceptance",
        "nodes": [{"id": "start", "kind": "manual"},
                  {"id": "result", "kind": "set", "fields": {"checked": True}}],
        "edges": [{"from": "start", "to": "result"}],
    }}, status=201)
    run = call(base, "/api/runs", token=operator, method="POST",
               payload={"workflow_id": "scope"}, status=202)["run_id"]

    headers = {"Authorization": f"Bearer {operator}"}
    with urlopen(Request(f"{base}/api/runs/{run}/stream", headers=headers), timeout=5) as stream:
        assert stream.readline().startswith(b"id: ")
        assert b"run.queued" in stream.readline()
        assert stream.readline() == b"\n"
        call(base, "/api/session", method="DELETE", token=operator)
        assert stream.read() == b""
    call(base, f"/api/runs/{run}", token=operator, status=401)
    operator = signin(base, "operator", tokens["operator"])

    with launch(test_binary(), database, ("worker",)) as _:
        deadline = monotonic() + 6
        while call(base, f"/api/runs/{run}", token=operator)["state"] != "succeeded":
            assert monotonic() < deadline
            sleep(.05)

    effect = call(base, "/api/effects", token=operator, method="POST", payload={
        "run_id": run, "turn_id": turn["id"], "request_key": "sample", "reservation": "reserved",
    })
    call(base, f'/api/effects/{effect["id"]}/approve', token=alpha, method="POST", payload={}, status=403)
    assert peer.received == []
    call(base, f'/api/effects/{effect["id"]}/approve', token=operator, method="POST", payload={})
    audit = call(base, f'/api/effects/{effect["id"]}/audit', token=operator)
    assert [(item["kind"], item["actor"]) for item in audit[:2]] == [
        ("requested", "operator"), ("approved", "operator"),
    ]
    assert not any(secret in json.dumps(audit) for secret in tokens.values())
    replacement = signin(base, "alpha", tokens["alpha"])
    assert replacement != alpha
    call(base, "/api/memory/alpha/key", token=alpha, status=401)


def browser_test(base, tokens, database):
    from playwright.sync_api import expect, sync_playwright

    with sync_playwright() as api:
        browser = api.chromium.launch(executable_path="/usr/bin/chromium", args=["--no-sandbox"])
        page = browser.new_page(viewport={"width": 390, "height": 844})

        def login(name):
            page.goto(base)
            page.get_by_label("Operator or profile ID").fill(name)
            page.get_by_label("Access token").fill(tokens[name])
            page.get_by_role("button", name="Sign in", exact=True).click()

        login("alpha")
        expect(page.get_by_role("button", name="Run workflow")).to_be_hidden()
        page.get_by_text("Local agent", exact=True).click()
        expect(page.get_by_label("Profile", exact=True)).to_have_value("alpha")
        expect(page.get_by_label("Profile", exact=True)).to_be_disabled()
        page.get_by_label("Memory key").fill("browser")
        page.get_by_label("Memory value").fill("scoped")
        page.get_by_role("button", name="Save memory").click()
        expect(page.locator("#status")).to_have_text("Saved memory browser.")
        assert page.evaluate("document.documentElement.scrollWidth === innerWidth")
        page.get_by_role("button", name="Sign out").click()
        expect(page.get_by_label("Access token")).to_be_visible()

        login("operator")
        expect(page.get_by_role("button", name="Run workflow")).to_be_visible()
        page.get_by_role("button", name="Run workflow").click()
        expect(page.locator("#events")).to_contain_text("run.queued")
        with launch(test_binary(), database, ("worker",)):
            expect(page.locator("#events")).to_contain_text("run.succeeded")
        browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="reddington-identity-") as tmp:
        root = Path(tmp)
        database = root / "db.sqlite"
        tokens = auth_file(root / "auth.json")
        policy = root / "policy.json"
        peer_socket = root / "receiver.sock"
        policy.write_text(json.dumps({"socket": str(peer_socket), "replay_safe": True, "grants": [{
            "profile": "alpha", "workflow": "scope", "revision": 1,
            "tool": "local.reservation", "compensate": False,
        }]}))
        os.environ.update(REDDINGTON_AUTH_FILE=str(root / "auth.json"), REDDINGTON_EFFECTS_POLICY=str(policy))
        with sink(peer_socket) as peer, launch(test_binary(), database, worker_mode="external") as base:
            in_scope_test(base, tokens, peer, database)
            if args.browser:
                browser_test(base, tokens, database)
    print("Identity smoke passed: profile isolation, private event streams, session revocation and operator audit.")


if __name__ == "__main__":
    main()
