"""Phase 187: a prompt of the library put into a chat message where it is written.

Through the real server, in a browser: the list is the whole of this phase.
What was sent is then looked at in what the model was given.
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


def prompt(base, prompt_id, name, text, scope=""):
    call(base, "/api/prompts" + scope, method="POST", status=201, payload={
        "id": prompt_id, "name": name, "system_prompt": "Persona p187.", "user_template": text})


def main():
    with TemporaryDirectory() as folder, model() as (scripted, url):
        with launch(test_binary(), Path(folder) / "phase187.sqlite") as base:
            provider(base, "p183", url)
            call(base, "/api/workspaces", method="POST", status=201, payload={"id": "ops", "name": "Ops"})
            prompt(base, "p187-review", "Zebra review", "Review this:\n- {{subject}}\nin {{tone}} tone.")
            prompt(base, "p187-sign", "Zebra signature", "Kind regards from the zebra.")
            prompt(base, "p187-inner", "Mild zebra", "Not first.")
            prompt(base, "p187-persona", "Zebra persona", "{{message}}")
            prompt(base, "p187-long", "Zebra long", "z" * 8_000)
            prompt(base, "p187-elsewhere", "Zebra elsewhere", "Of another workspace.", "?workspace_id=ops")
            one = thread(base, title="Snippets p187")
            scripted.reply = "Answer p187."
            subprocess.run(["node", str(Path(__file__).parent / "e2e" / "phase187_chat_snippets.cjs")], check=True, timeout=120,
                           env={**os.environ, "REDDINGTON_SNIPPETS": json.dumps(
                               {"base": base, "thread": one, "shot": os.environ.get("REDDINGTON_SHOT")})})
            sent = [item["content"] for item in call(base, f"/api/chat/sessions/{one}")["messages"] if item["role"] == "user"]
            assert sent == ["Hello and/or Review this:\n- the fence\nin {{tone}} tone.\nKind regards from the zebra."], sent
            # The text only: the prompt's persona is not the thread's.
            asked, = scripted.asked
            assert [(item["role"], item["content"]) for item in asked["messages"]] == [("user", "user: " + sent[0])], asked
    print(json.dumps({"studio_phase187_chat_snippets": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
