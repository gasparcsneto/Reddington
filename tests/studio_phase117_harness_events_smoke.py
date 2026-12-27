"""Bounded active ACP replay: real HTTP server and stand-in peer."""
import json
import os
import shutil
import sys
from pathlib import Path
from tempfile import mkdtemp
from urllib.parse import urlencode
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase56_harness_chat_smoke import (
    call, environment, provider, restore, thread,
)
from studio_phase116_background_harness_smoke import finished


def detach(base, chat, size):
    request = Request(
        f"{base}/api/chat/sessions/{chat}/messages/stream",
        json.dumps({"content": f"PREVIEW-WINDOW-{size} USE-TOOL", "background": True}).encode(),
        {"Content-Type": "application/json", "Accept": "text/event-stream"},
    )
    name = stream = card = None
    with urlopen(request, timeout=30) as response:
        for raw in response:
            line = raw.decode().strip()
            if line.startswith("event:"):
                name = line[6:].strip()
            elif line.startswith("data:") and name:
                value = json.loads(line[5:].strip())
                if name == "start":
                    stream = value["stream_id"]
                elif name == "permission":
                    card = value["request_id"]
                    break
                elif name == "error":
                    raise AssertionError(value)
                name = None
    assert stream and card
    return stream, card


def page(base, chat, stream, after=0, status=200):
    query = urlencode({"stream_id": stream, "after": after})
    return call(base, f"/api/chat/sessions/{chat}/harness/events?{query}", status=status)


def check_page(page_value, stream, gap):
    assert page_value["stream_id"] == stream and page_value["gap"] is gap, page_value
    events = page_value["events"]
    numbers = [entry["sequence"] for entry in events]
    assert numbers and numbers == list(range(numbers[0], page_value["next"] + 1)), numbers
    assert len(events) <= 128
    assert any(item["name"] == "token" and "preview" in item["data"]["delta"] for item in events), events[-5:]
    assert events[-1]["name"] == "permission", events[-1]


def main():
    tmp = Path(mkdtemp(prefix="reddington-p117-", dir="/var/lib" if os.geteuid() == 0 else None))
    try:
        tmp.chmod(0o755)
        workspace = tmp / "workspace"
        workspace.mkdir()
        fixture = tmp / "fixture.py"
        shutil.copy(Path(__file__).with_name("fake_acp_harness.py"), fixture)
        fixture.chmod(0o755)
        config = tmp / "harnesses.json"
        config.write_text(json.dumps({"harnesses": [
            {"id": "fake", "name": "Fake harness", "command": [sys.executable, str(fixture)]},
        ]}))
        config.chmod(0o600)
        saved = environment(tmp, config, workspace)
        try:
            with launch(test_binary(), tmp / "studio.db") as base:
                provider(base, "phase117-fake", "fake")
                chat = thread(base, "phase117-fake")
                other = thread(base, "phase117-fake")
                permissions = f"/api/chat/sessions/{chat}/harness/permissions"
                stream, card = detach(base, chat, "SMALL")
                state = call(base, f"/api/chat/sessions/{chat}/harness")
                assert state["event_replay"] and state["background_stream"] == stream
                first = page(base, chat, stream)
                check_page(first, stream, False)
                assert page(base, chat, stream, first["next"])["events"] == []
                page(base, chat, stream, first["next"] + 1, status=400)
                page(base, other, stream, status=404)
                call(base, permissions + "/" + card, method="POST", payload={"allow": True})
                completed = finished(base, None, chat, "completed")
                assert completed["assistant_message_id"]
                page(base, chat, stream, status=404)

                old_stream = stream
                stream, card = detach(base, chat, "LARGE")
                page(base, chat, old_stream, status=404)
                large = page(base, chat, stream)
                check_page(large, stream, True)
                assert large["events"][0]["sequence"] > 1
                assert page(base, chat, stream, large["next"])["events"] == []
                call(base, f"/api/streams/{stream}/cancel", method="POST")
                finished(base, None, chat, "cancelled")
                page(base, chat, stream, status=404)
        finally:
            restore(saved)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print(json.dumps({"studio_phase117_harness_events": "passed"}))


if __name__ == "__main__":
    main()
