"""Phase 190: commands an agent may not run, whatever its permission mode.

Through the real server, with a scripted model that calls the tools. Every
command here is one that would do no harm if the guard let it through.
"""
import json
import os
import sys
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase38_hermes_agent_smoke import SCRIPTS, SEEN, Handler, call, run_agent, tool

# Refused for how they are written; the paths and programs do not exist.
REFUSED = {
    "touch ran-one; rm -rf --no-preserve-root ./p190-nothing": "delete the whole machine",
    "touch ran-two; bash -c 'mkfs.p190 ./p190-nothing'": "erase a disk",
    "touch ran-three; true > /dev/disk-p190/nothing": "write over a disk",
}


def main():
    SCRIPTS["guard"] = [*(tool("shell_run", command=command) for command in REFUSED),
                        tool("compute_run", host="p190-host", command="mkfs.p190 ./p190-nothing"),
                        tool("compute_run", host="p190-host", command="mkfs.p190 ./p190-nothing", detach=True),
                        tool("compute_run", host="p190-host", command="ls"),
                        tool("shell_run", command="mkdir -p build && touch build/x && rm -rf build && echo 'rm -rf /' > note.txt"),
                        "guard done"]
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as tmp:
            workspace = Path(tmp) / "agent-workspace"
            workspace.mkdir()
            os.environ.update({"REDDINGTON_AGENT_WORKSPACE": str(workspace), "REDDINGTON_AGENT_SHELL": "1"})
            with launch(test_binary(), Path(tmp) / "phase190.sqlite") as base:
                call(base, "/api/model-providers", method="POST", status=201, payload={
                    "id": "phase38-model", "name": "phase190", "kind": "openai_compatible", "classification": "standard",
                    "locality": "local", "model_id": "scripted", "enabled": True,
                    "base_url": f"http://127.0.0.1:{mock.server_address[1]}/v1"})
                output, _, trace = run_agent(base, "p190-guard", "guard", ["shell_run", "compute_run"], max_tool_iterations=12)
                assert output["reply"] == "guard done", output
                calls = [step["output_summary_json"] for step in trace
                         if step["step_type"] == "tool_call" and "ok" in step["output_summary_json"]]
                assert len(calls) == 7, calls
                for (command, what), made in zip(REFUSED.items(), calls):
                    # The trace says that it did not run, and the model is told why.
                    assert made["ok"] is False and made["invoked"] is False, (command, made)
                    error = made["result"]["error"]
                    assert error.startswith(f"command refused: it would {what}") and "a person can run it" in error, error
                assert not list(workspace.glob("ran-*")), "a refused command ran up to its last part"
                assert "command refused: it would erase a disk" in SEEN["prompts"][-1], SEEN["prompts"][-1]
                # The same on a compute host, before its session is looked for.
                for made in calls[3:5]:
                    assert made["invoked"] is False and "it would erase a disk" in made["result"]["error"], made
                assert calls[5]["ok"] is False and "refused" not in calls[5]["result"]["error"], calls[5]
                # Everyday work goes on, and text about such a command is only text.
                assert calls[6]["ok"] is True and calls[6]["result"]["exit_code"] == 0, calls[6]
                assert not (workspace / "build").exists()
                assert (workspace / "note.txt").read_text() == "rm -rf /\n"
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase190_command_guard": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
