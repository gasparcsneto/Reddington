"""Chromium tests for scoped failure-handler configuration and run navigation."""

from contextlib import closing
from hashlib import sha256
import json
import os
from pathlib import Path
import secrets
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from effects_smoke import sink
from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in
from studio_workflow_wait_smoke import action_for_run
from workflow_call_smoke import child, parent
from workflow_expressions_smoke import field, workflow
from workflow_failure_handler_api_smoke import BINDING, update

VIEWPORTS = [(1440, 900), (390, 844)]
TITLE = "Failure source"


def source_document():
    return workflow({"required": field("absent")}) | {"id": "source", "name": TITLE}


def fixtures(base, tokens):
    operator = signin(base, "operator", tokens["operator"])
    for definition in (source_document(), child(314), parent(1)):
        call(base, "/api/workflows", token=operator, method="POST", status=201, payload={"workflow":definition})
    call(base, "/api/workflows", token=operator, method="POST", status=201,
         payload={"workflow":child(999), "expected_revision":1})


def open_source(page, base, tokens, identity="operator"):
    token = sign_in(page, base, tokens, identity)
    page.get_by_role("navigation", name="Saved workflows").get_by_role("button", name=TITLE, exact=True).press("Enter")
    expect(page.locator("#status")).to_have_text("Opened revision 1.")
    page.get_by_text("Failure handling", exact=True).press("Enter")
    expect(page.locator("#failure-handler-prepare")).to_be_enabled()
    return token


def prepare(page, target="child", revision="1"):
    page.get_by_label("Handler workflow ID").fill(target)
    page.get_by_label("Handler revision").fill(revision)
    page.get_by_role("button", name="Review binding", exact=True).press("Enter")


def response_to(page, button, status):
    with page.expect_response(lambda response: response.url.endswith(BINDING) and response.request.method == "PUT") as put:
        page.get_by_role("button", name=button, exact=True).press("Enter")
    assert put.value.status == status
    return put.value


def hold_admission(database, enabled):
    with closing(sqlite3.connect(database)) as fixture, fixture:
        fixture.execute("""
            CREATE TRIGGER studio_hold_failure_handler BEFORE UPDATE ON workflow_failure_deliveries
            WHEN NEW.state='admitted' BEGIN SELECT raise(ABORT,'controlled hold'); END;
        """ if enabled else "DROP TRIGGER studio_hold_failure_handler")


def exercise(page, base, tokens, database, extended):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    operator = open_source(page, base, tokens)
    state = page.locator("#failure-handler-binding")
    status = page.locator("#failure-handler-status")
    expect(state).to_have_text("No handler bound to this revision.")
    prepare(page, "parent")
    expect(status).to_have_text("Choose a pure publication without subworkflows or protected tools.")
    expect(page.get_by_role("heading", name="Confirm failure handler change")).to_be_hidden()
    prepare(page)
    apply = page.get_by_role("button", name="Bind handler", exact=True)
    expect(apply).to_be_focused()
    expect(page.locator("#failure-handler-review-scope")).to_have_text("source r1 → child r1 · Generation 0")
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")
    if extended:
        posts = []

        page.route(f"**{BINDING}", lambda route: route.abort("failed"), times=1)
        apply.press("Enter")
        expect(status).to_have_text("Generation unchanged. Confirm the reviewed request again to retry.")
        expect(apply).to_be_enabled()
        assert call(base, BINDING, token=operator) is None

        def lose_acknowledgement(route):
            response = route.fetch()
            assert response.status == 200
            posts.append(json.loads(route.request.post_data))
            route.abort("failed")

        page.route(f"**{BINDING}", lose_acknowledgement, times=1)
        apply.press("Enter")
        expect(status).to_have_text("Current binding loaded. Review and confirm any further change.")
        assert len(posts) == 1 and posts[0] == update(1,0)
        expect(apply).to_be_hidden()
        prepare(page, "child", "2")
        expect(apply).to_be_focused()
        supervisor = signin(base, "supervisor", tokens["supervisor"])
        assert call(base,BINDING,token=supervisor,method="PUT",payload=update(2,1))["generation"] == 2
        response_to(page,"Bind handler",409)
        expect(status).to_have_text("Current binding loaded. Review and confirm any further change.")
        expect(state).to_have_text("Generation 2 · child · Revision 2")
        expect(apply).to_be_hidden()
    else:
        response_to(page,"Bind handler",200)
        expect(state).to_have_text("Generation 1 · child · Revision 1")

    hold_admission(database, True)
    source, _ = action_for_run(page, "Run workflow", "/api/runs")
    expect(page.locator("#run-state")).to_have_text(f"#{source['run_id']} · dead letter")
    expect(page.get_by_text("Failure handler awaiting admission.")).to_be_visible()
    hold_admission(database, False)
    link = page.get_by_role("button", name="Open failure handler run", exact=False)
    expect(link).to_be_visible()
    original = call(base, f"/api/runs/{source['run_id']}", token=operator)
    handler = original["failure_delivery"]["handler_run"]
    link.press("Enter")
    expect(page.locator("#run-state")).to_have_text(f"#{handler} · succeeded")
    expect(page.get_by_role("heading", name="Related runs")).to_be_focused()
    expect(page.locator("#replay-run")).to_be_hidden()
    expect(page.locator("#effect-request")).to_be_disabled()
    run = call(base, f"/api/runs/{handler}", token=operator)
    assert run["failure_source"] == source["run_id"]
    assert run["output"]["leaf"]["value"] == (999 if extended else 314)
    assert "redact" not in json.dumps(run["input"])
    page.get_by_role("button", name=f"Open failed source run #{source['run_id']}", exact=True).press("Enter")
    expect(page.locator("#run-state")).to_have_text(f"#{source['run_id']} · dead letter")

    page.get_by_role("button", name="Review revocation").press("Enter")
    expect(page.get_by_text("Handlers already admitted continue after revocation.")).to_be_visible()
    response_to(page,"Revoke handler",200)
    expect(status).to_have_text("Failure handler revoked.")
    expect(link).to_be_visible()

    prepare(page)
    response_to(page,"Bind handler",200)
    expect(status).to_have_text("Failure handler bound.")
    hold_admission(database, True)
    second, _ = action_for_run(page, "Run workflow", "/api/runs")
    expect(page.get_by_text("Failure handler awaiting admission.")).to_be_visible()
    page.get_by_role("button", name="Review revocation").press("Enter")
    response_to(page,"Revoke handler",200)
    expect(page.get_by_text("Binding revoked before handler admission.")).to_be_visible()
    expect(link).to_be_hidden()
    hold_admission(database, False)
    assert call(base,f"/api/runs/{second['run_id']}",token=operator)["failure_delivery"]["state"] == "disarmed"
    if extended:
        verify_expired_delivery(page, database)
        verify_audit_pagination(page, base, operator)
        change_revision_during_write(page, base, operator)
    assert not errors, errors
    return source["run_id"], handler


def verify_expired_delivery(page, database):
    prepare(page)
    response_to(page, "Bind handler", 200)
    hold_admission(database, True)
    source, _ = action_for_run(page, "Run workflow", "/api/runs")
    expect(page.get_by_text("Failure handler awaiting admission.")).to_be_visible()
    with closing(sqlite3.connect(database)) as fixture, fixture:
        fixture.execute("UPDATE workflow_failure_deliveries SET due_ms=0,expires_ms=0 WHERE source_run=?",
                        (source["run_id"],))
    expect(page.get_by_text("Failure handler delivery expired.")).to_be_visible()
    expect(page.get_by_role("button", name="Open failure handler run", exact=False)).to_be_hidden()
    hold_admission(database, False)


def verify_audit_pagination(page, base, operator):
    initial = call(base,BINDING,token=operator)["generation"]
    for gen in range(initial, initial+7):
        call(base,BINDING,token=operator,method="PUT",payload=update(1,gen))
    page.get_by_role("button", name="Refresh binding").press("Enter")
    expect(page.locator("#failure-handler-binding")).to_contain_text(f"Generation {initial+7}")
    page.get_by_text("Binding audit", exact=True).press("Enter")
    audit = page.get_by_role("list", name="Binding audit events")
    expect(audit.get_by_role("listitem")).to_have_count(10)
    expect(audit).to_contain_text("supervisor")
    page.get_by_role("button", name="More binding changes").press("Enter")
    expect(audit.get_by_role("listitem")).to_have_count(initial+7)


def change_revision_during_write(page, base, operator):
    outstanding = []

    def hold(route):
        accepted = route.fetch()
        assert accepted.status == 200
        outstanding.append((route, accepted))
        page.locator("html").evaluate("element => element.dataset.testBindingReceipt = 'held'")

    call(base,"/api/workflows",token=operator,method="POST",status=201,
         payload={"workflow":source_document(),"expected_revision":1})
    page.route(f"**{BINDING}",hold,times=1)
    prepare(page)
    page.get_by_role("button", name="Bind handler", exact=True).press("Enter")
    expect(page.locator("html")).to_have_attribute("data-test-binding-receipt","held")
    page.locator("#workflows").get_by_role("button",name=TITLE,exact=True).press("Enter")
    expect(page.locator("#revision-label")).to_have_text("Revision 2")
    expect(page.locator("#failure-handler-binding")).to_have_text("No handler bound to this revision.")
    route, response = outstanding[0]
    route.fulfill(response=response)
    expect(page.locator("#failure-handler-binding")).to_have_text("No handler bound to this revision.")
    expect(page.get_by_role("heading", name="Confirm failure handler change")).to_be_hidden()


def verify_logout_fences_read(page, base, tokens, expected_revision):
    sign_in(page, base, tokens, "operator")
    page.locator("#workflows").get_by_role("button",name=TITLE,exact=True).press("Enter")
    expect(page.locator("#revision-label")).to_have_text(f"Revision {expected_revision}")
    outstanding = []

    def hold(route):
        outstanding.append((route, route.fetch()))
        page.locator("html").evaluate("element => element.dataset.testBindingRead = 'held'")

    path = BINDING.replace("/revisions/1/", f"/revisions/{expected_revision}/")
    page.route(f"**{path}",hold,times=1)
    page.get_by_text("Failure handling",exact=True).press("Enter")
    expect(page.locator("html")).to_have_attribute("data-test-binding-read","held")
    page.get_by_role("button",name="Sign out",exact=True).press("Enter")
    expect(page.locator("#signin")).to_be_visible()
    route, response = outstanding[0]
    route.fulfill(response=response)
    sign_in(page, base, tokens, "alpha")
    expect(page.get_by_text("Failure handling",exact=True)).to_be_hidden()


def main():
    with TemporaryDirectory(prefix="reddington-studio-handler-") as directory, patch.dict(os.environ), sync_playwright() as app:
        root = Path(directory)
        authority = root/"auth.json"
        tokens = auth_file(authority)
        tokens["supervisor"] = secrets.token_hex(32)
        records = json.loads(authority.read_text())
        records.append({"id":"supervisor","role":"operator","profile":None,
                        "token_sha256":sha256(tokens["supervisor"].encode()).hexdigest()})
        authority.write_text(json.dumps(records))
        effect_socket, policy = root/"fx.sock", root/"effects.json"
        policy.write_text(json.dumps({"socket":str(effect_socket),"replay_safe":True,"grants":[
            {"profile":"alpha","workflow":"child","revision":1,"tool":"local.reservation","compensate":False},
        ]}))
        os.environ.update(REDDINGTON_AUTH_FILE=str(authority), REDDINGTON_EFFECTS_POLICY=str(policy))
        browser = app.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM","/usr/bin/chromium"),
                                      args=["--no-sandbox"])
        binary = test_binary()
        with sink(effect_socket) as peer:
            for width,height in VIEWPORTS:
                database = root/f"{width}.sqlite"
                with launch(binary,database,worker_mode="external",stderr=subprocess.DEVNULL) as base, launch(
                    binary,database,("worker",),stderr=subprocess.DEVNULL,
                ):
                    fixtures(base,tokens)
                    page = browser.new_page(viewport={"width":width,"height":height},is_mobile=width<500,has_touch=width<500)
                    page.set_default_timeout(8_000)
                    source, handler = exercise(page,base,tokens,database,extended=width>=500)
                    page.context.close()
                with launch(binary,database,stderr=subprocess.DEVNULL) as base:
                    page = browser.new_page(viewport={"width":width,"height":height})
                    sign_in(page,base,tokens,"operator")
                    page.locator("#workflows").get_by_role("button",name=TITLE,exact=True).press("Enter")
                    page.locator("#runs").get_by_role("button",name=f"#{source} · dead letter",exact=True).press("Enter")
                    expect(page.get_by_role("button",name=f"Open failure handler run #{handler}",exact=True)).to_be_visible()
                    page.context.close()
                    page = browser.new_page()
                    verify_logout_fences_read(page,base,tokens,expected_revision=2 if width>=500 else 1)
                    page.context.close()
            assert not peer.received
        print(json.dumps({"studio_workflow_failure_handler":"passed","chromium":browser.version,"viewports":VIEWPORTS,
                          "late_receipt_via_sse":True,"two_operators":True,"reopened_history":True}))
        browser.close()


if __name__ == "__main__":
    main()
