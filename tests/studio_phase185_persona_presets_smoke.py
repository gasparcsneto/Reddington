"""Phase 185: a thread's persona begun from the prompt library, and kept there.

Through the real server, in a browser: the dialog is the whole of this phase.
What it saves is then looked at where it matters, in what the model is sent.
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

LINES = "You are a careful gardener p185.\nAnswer in short sentences.\n\n- Name the season."


def preset(base, prompt_id, name, system_prompt, scope=""):
    call(base, "/api/prompts" + scope, method="POST", status=201, payload={
        "id": prompt_id, "name": name, "system_prompt": system_prompt, "user_template": "{{message}}"})


def sent_with(base, scripted, thread_id):
    """The system messages the thread's model is given."""
    scripted.asked.clear()
    scripted.reply = "Answer p185."
    call(base, f"/api/chat/sessions/{thread_id}/messages", method="POST", payload={"content": "Hello p185"})
    asked, = scripted.asked
    return [item["content"] for item in asked["messages"] if item["role"] == "system"]


def main():
    with TemporaryDirectory() as folder, model() as (scripted, url):
        with launch(test_binary(), Path(folder) / "phase185.sqlite") as base:
            provider(base, "p183", url)
            call(base, "/api/workspaces", method="POST", status=201, payload={"id": "ops", "name": "Ops"})
            preset(base, "p185-gardener", "Careful gardener", LINES)
            preset(base, "p185-tone", "Any tone", "Answer in a {{tone}} tone.")
            preset(base, "p185-user-only", "Only a user template", "")
            preset(base, "p185-elsewhere", "Of another workspace", "Elsewhere.", "?workspace_id=ops")
            one = thread(base, title="First p185")
            two = thread(base, title="Second p185", system_prompt=LINES)
            assert not sent_with(base, scripted, one)
            environment = {**os.environ, "REDDINGTON_PERSONA": json.dumps({
                "base": base, "one": one, "two": two, "lines": LINES, "shot": os.environ.get("REDDINGTON_SHOT")})}
            subprocess.run(["node", str(Path(__file__).parent / "e2e" / "phase185_persona_presets.cjs")],
                           check=True, env=environment, timeout=120)
            # Chosen, changed and saved: the lines of the text are those of the prompt.
            persona = call(base, f"/api/chat/sessions/{one}")["system_prompt"]
            assert persona == LINES + "\n- Name the tool.", persona
            assert sent_with(base, scripted, one) == [persona]
            # The library's prompt is what it was; the text kept from the thread is another.
            kept = {item["name"]: item for item in call(base, "/api/prompts")}
            assert kept["Careful gardener"]["system_prompt"] == LINES and kept["Careful gardener"]["version"] == 1, kept
            mine = kept["Gardener with tools"]
            assert mine["system_prompt"] == persona and mine["tags"] == ["persona"] and mine["user_template"] == "{{message}}", mine
            # Cleared.
            assert not call(base, f"/api/chat/sessions/{two}").get("system_prompt")
            assert not sent_with(base, scripted, two)
    print(json.dumps({"studio_phase185_persona_presets": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
