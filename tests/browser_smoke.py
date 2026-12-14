"""Exercise the built local server with an installed Chromium and Playwright."""

import os
from pathlib import Path
import re
import tempfile

from playwright.sync_api import expect, sync_playwright

from server_harness import launch, test_binary


def main():
    binary = test_binary()
    chromium = os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium")
    with tempfile.TemporaryDirectory(prefix="reddington-browser-") as directory, sync_playwright() as api:
        database = Path(directory) / "workflows.sqlite"
        browser = api.chromium.launch(executable_path=chromium, args=["--no-sandbox"])
        with launch(binary, database) as base:
            context = browser.new_context(viewport={"width":1440,"height":900})
            page = context.new_page()
            failures = []
            page.on("pageerror", lambda error: failures.append(str(error)))
            page.goto(base)
            expect(page.get_by_role("button", name="result Set fields")).to_be_visible()
            node = page.locator('[data-node="result"]')
            bounds = node.bounding_box()
            page.mouse.move(bounds["x"] + 22, bounds["y"] + 19)
            page.mouse.down()
            page.mouse.move(bounds["x"] + 83, bounds["y"] + 43, steps=12)
            page.mouse.up()
            after = node.bounding_box()
            assert after["x"] > bounds["x"] + 40, (bounds, after)
            page.get_by_role("button", name="＋ Set node").click()
            page.get_by_label("Set fields").fill('{"verified":314}')
            page.get_by_label("Workflow name").fill("Browser acceptance")
            page.get_by_role("button", name="Save revision").click()
            expect(page.get_by_text("Revision 1", exact=True)).to_be_visible()
            page.get_by_role("button", name="Run workflow").click()
            expect(page.locator("#run-state")).to_have_text("#1 · succeeded")
            expect(page.locator("#result")).to_contain_text('"verified": 314')
            expect(page.locator("#events")).to_contain_text("run.succeeded")
            stream = context.request.get(base + "/api/runs/1/stream", headers={"Last-Event-ID":"1"})
            assert stream.ok and "text/event-stream" in stream.headers["content-type"]
            assert "run.succeeded" in stream.text() and "run.queued" not in stream.text()
            denied = context.request.get(base + "/api/workflows", headers={"Origin":"http://example.invalid"})
            assert denied.status == 403
            agent = context.request.put(base + "/api/memory/team-a/favorite",
                                        data={"value":"cobalt"})
            assert agent.ok
            cross = context.request.get(base + "/api/memory/team-b/favorite")
            assert cross.status == 404
            turn = context.request.post(base + "/api/agents/team-a/session1/turns", data={
                "request_key":"acceptance1", "input":"Fixture turn", "recall_key":"favorite",
                "tool":{"id":"math.sum","argument":[2,3]},
            })
            assert turn.ok and turn.json()["reply"]["tool_result"]==5
            assert turn.json()["reply"]["recalled"]["value"]=="cobalt"
            assert turn.json()["reply"]["usage"] is None
            page.get_by_role("button",name="Replay pinned revision").click()
            expect(page.locator("#run-state")).to_have_text("#2 · succeeded")
            assert context.request.get(base + "/api/runs/2").json()["replay_of"]==1
            assert not failures, failures
            capture = os.environ.get("REDDINGTON_TEST_SCREENSHOT")
            if capture:
                page.screenshot(path=capture, full_page=True)
            page.set_viewport_size({"width":390,"height":844})
            expect(page.get_by_role("button", name="Run workflow")).to_be_visible()
            assert page.evaluate("document.documentElement.scrollWidth === innerWidth")
            context.close()

        with launch(binary, database) as base:
            page = browser.new_page(viewport={"width":1024,"height":768})
            page.goto(base)
            expect(page.get_by_role("button", name="Browser acceptance")).to_be_visible()
            page.get_by_role("button", name=re.compile(r"#1 · succeeded")).click()
            expect(page.locator("#result")).to_contain_text('"verified": 314')
            browser.close()
    print("Browser smoke passed: edit, drag, persist, run, events, origin policy, mobile and restart.")


if __name__ == "__main__":
    main()
