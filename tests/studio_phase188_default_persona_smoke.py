"""Phase 188: the persona a workspace's new chat threads begin with.

Through the real server, with a scripted model that says what it was sent.
With --browser, the button in the persona dialog.
"""
import json
import os
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call
from studio_phase183_thread_title_smoke import model, provider, thread

CHECKS = 0
LINES = "You are a careful gardener p188.\n\n- Name the season."


def check(condition, detail=""):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def default(base, text=None, scope="", status=200):
    if text is None:
        return call(base, "/api/chat/default-persona" + scope)
    return call(base, "/api/chat/default-persona" + scope, method="PUT", payload={"system_prompt": text}, status=status)


def persona(base, one):
    return call(base, f"/api/chat/sessions/{one}").get("system_prompt")


def told(base, scripted, one):
    scripted.asked.clear()
    scripted.reply = "Answer p188."
    call(base, f"/api/chat/sessions/{one}/messages", method="POST", payload={"content": "Hello p188"})
    asked, = scripted.asked
    return [item["content"] for item in asked["messages"] if item["role"] == "system"]


def new_threads_begin_with_it(base, scripted):
    check(default(base) == {"workspace_id": "default", "system_prompt": None}, default(base))
    before = thread(base)
    check(not persona(base, before))
    check(default(base, f"  {LINES}\n") == {"workspace_id": "default", "system_prompt": LINES})
    check(default(base)["system_prompt"] == LINES)
    one = thread(base)
    check(persona(base, one) == LINES and told(base, scripted, one) == [LINES])
    # The threads that were there keep what they had, and one that says what it wants gets that.
    check(not persona(base, before) and not told(base, scripted, before))
    check(persona(base, thread(base, system_prompt="Another p188.")) == "Another p188.")
    none = thread(base, system_prompt="")
    check(not persona(base, none) and not told(base, scripted, none))
    # A fork is given its source's, not the workspace's.
    message = call(base, f"/api/chat/sessions/{none}")["messages"][0]["id"]
    fork = call(base, f"/api/chat/sessions/{none}/fork", method="POST", status=201, payload={"from_message_id": message})
    check(not persona(base, fork["id"]))
    # A thread holds a copy: changed or taken away, it goes on with its own.
    default(base, "Changed p188.")
    check(persona(base, one) == LINES and persona(base, thread(base)) == "Changed p188.")
    call(base, f"/api/chat/sessions/{one}", method="PATCH", payload={"system_prompt": ""})
    check(not persona(base, one) and default(base)["system_prompt"] == "Changed p188.")


def each_workspace_has_its_own(base):
    call(base, "/api/workspaces", method="POST", status=201, payload={"id": "ops", "name": "Ops"})
    scope = "?workspace_id=ops"
    check(default(base, scope=scope) == {"workspace_id": "ops", "system_prompt": None})
    default(base, "Ops p188.", scope)
    check(default(base)["system_prompt"] == "Changed p188.")
    there = call(base, "/api/chat/sessions" + scope, method="POST", status=201, payload={"title": "There"})
    check(there["system_prompt"] == "Ops p188.", there)
    named = call(base, "/api/chat/sessions", method="POST", status=201, payload={"title": "There", "workspace_id": "ops"})
    check(named["system_prompt"] == "Ops p188.", named)
    call(base, "/api/chat/default-persona?workspace_id=nowhere", status=404)
    default(base, "x", "?workspace_id=nowhere", 404)
    default(base, "", scope)
    check(default(base, scope=scope)["system_prompt"] is None)
    summaries = [item["summary"] for item in call(base, "/api/audit" + scope)["events"]]
    check(summaries[:2] == ["Took away the persona of new chat threads", "Set the persona of new chat threads"], summaries)
    check("Ops p188." not in json.dumps(call(base, "/api/audit" + scope)))


def what_a_thread_would_refuse_is_refused(base):
    for text in ("x" * 4_001, "The key is sk-" + "a" * 40):
        check("invalid chat system_prompt" in default(base, text, status=400)["message"])
    check(default(base)["system_prompt"] == "Changed p188.")
    default(base, "x" * 4_000)
    check(len(persona(base, thread(base))) == 4_000)
    default(base, "Changed p188.")


def in_the_browser(base):
    one = thread(base, title="First p188", system_prompt=LINES)
    subprocess.run(["node", str(Path(__file__).resolve().parent / "e2e" / "phase188_default_persona.cjs")], check=True, timeout=90,
                   env={**os.environ, "REDDINGTON_DEFAULT_PERSONA": json.dumps(
                       {"base": base, "thread": one, "lines": LINES, "shot": os.environ.get("REDDINGTON_SHOT")})})
    check(persona(base, one) == LINES and default(base)["system_prompt"] is None)
    made = [item for item in call(base, "/api/chat/sessions")["sessions"] if item["id"] != one]
    check(len(made) == 1 and made[0]["system_prompt"] == LINES + "\n- Name the tool.", made)


def main():
    with TemporaryDirectory() as folder, model() as (scripted, url):
        path = Path(folder) / "phase188.sqlite"
        with launch(test_binary(), path) as base:
            provider(base, "p183", url)
            if "--browser" in sys.argv:
                in_the_browser(base)
                print(json.dumps({"studio_phase188_default_persona_browser": "passed"}))
                return
            new_threads_begin_with_it(base, scripted)
            each_workspace_has_its_own(base)
            what_a_thread_would_refuse_is_refused(base)
        # Kept over a restart.
        with launch(test_binary(), path) as base:
            check(default(base)["system_prompt"] == "Changed p188.")
    print(json.dumps({"studio_phase188_default_persona": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
