"""Phase 191: an agent that goes round in circles is told, and then stopped.

Through the real server, with a scripted model that says what it was sent.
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

TOLD = "calls repeated earlier ones and brought back nothing new."
LIST, READ = tool("fs_list", path="."), tool("fs_read", path="a.txt")
SCRIPTS.update({
    "circles": [LIST] * 40,
    "turns": [LIST, READ] * 20,
    "heeds": [LIST] * 3 + ["listed enough"],
    # The file is another at each reading: nothing here is a repeat.
    "works": [part for index in range(4) for part in (tool("fs_write", path="b.txt", content=f"v{index}"), tool("fs_read", path="b.txt"))]
             + ["worked"],
    "refused": [tool("shell_run", command="id")] * 40,
})


def prompts(base, *arguments, **more):
    """The outcome of a run, and what its model was sent at each turn."""
    before = len(SEEN["prompts"])
    made = run_agent(base, *arguments, **more)
    return made, SEEN["prompts"][before:]


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as tmp:
            workspace = Path(tmp) / "agent-workspace"
            workspace.mkdir()
            (workspace / "a.txt").write_text("the same")
            os.environ.update({"REDDINGTON_AGENT_WORKSPACE": str(workspace), "REDDINGTON_AGENT_SHELL": "0"})
            with launch(test_binary(), Path(tmp) / "phase191.sqlite") as base:
                call(base, "/api/model-providers", method="POST", status=201, payload={
                    "id": "phase38-model", "name": "phase191", "kind": "openai_compatible", "classification": "standard",
                    "locality": "local", "model_id": "scripted", "enabled": True,
                    "base_url": f"http://127.0.0.1:{mock.server_address[1]}/v1"})

                # Sixteen are allowed. The fifth call is the fourth in a row that brings nothing new.
                (output, invoked, trace), sent = prompts(base, "p191-circles", "circles", ["fs_list"],
                                                         expected_state="dead_letter", max_tool_iterations=16)
                assert output is None and len(invoked) == 5 and len(sent) == 5, (output, len(invoked), len(sent))
                assert [TOLD in prompt for prompt in sent] == [False, False, False, True, True], sent
                assert "The last 2 " + TOLD in sent[3] and "The last 3 " + TOLD in sent[4], sent[3:]
                assert trace[-1]["step_type"] == "error" and "repeated the same tool calls" in json.dumps(trace[-1]), trace[-1]

                # Two calls in turn are a circle too.
                (_, invoked, _), _ = prompts(base, "p191-turns", "turns", ["fs_list", "fs_read"],
                                             expected_state="dead_letter", max_tool_iterations=16)
                assert len(invoked) == 6, invoked

                # A model that heeds what it is told ends as any other.
                (output, invoked, _), sent = prompts(base, "p191-heeds", "heeds", ["fs_list"], max_tool_iterations=16)
                assert output["reply"] == "listed enough" and len(invoked) == 3 and TOLD in sent[-1], output

                # Eight calls that each bring something new: nothing is said.
                (output, invoked, _), sent = prompts(base, "p191-works", "works", ["fs_write", "fs_read"], max_tool_iterations=16)
                assert output["reply"] == "worked" and len(invoked) == 8, (output, invoked)
                assert not any(TOLD in prompt for prompt in sent), sent[-1]

                # Asking again and again for what is refused is one as well.
                (_, invoked, _), sent = prompts(base, "p191-refused", "refused", ["shell_run"], mode="auto",
                                                expected_state="dead_letter", max_tool_iterations=16)
                assert invoked == [] and len(sent) == 5, (invoked, len(sent))
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase191_tool_loop_guard": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
