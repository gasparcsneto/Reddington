"""The list of runs, narrowed by the database and page by page.

Through the real server. Checked here: a status filter reaches a run that
is not among the newest (the list used to read the newest runs and filter
those); runs are listed by workflow, by source, and by when they started,
with the instant given as milliseconds or as text; pages asked for with
`before` cover every run once, newest first; another workspace lists none
of them; and what cannot be a filter is refused.
"""
import json
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import quote

from server_harness import launch, test_binary
from studio_phase25_api_smoke import call
from studio_phase60_stop_and_respond_smoke import chain, transform, wait_run
from studio_phase154_http_form_body_smoke import save

HISTORY = "/api/runs/history"


def start(base, workflow_id):
    queued = call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": workflow_id, "input": {"n": 1}})
    return wait_run(base, queued["run_id"])["id"]


def listed(base, query="", status=200):
    return call(base, f"{HISTORY}?{query}" if query else HISTORY, status=status)


def ids(base, query=""):
    return [item["run_id"] for item in listed(base, query)]


def main():
    with TemporaryDirectory() as folder:
        with launch(test_binary(), Path(folder) / "p160.db") as base:
            save(base, chain("p160-ok", [transform("say", operation="template", template='{"said":"{{input.n}}"}')]))
            save(base, chain("p160-other", [transform("say", operation="template", template='{"said":"x"}')]))
            save(base, chain("p160-stops", [transform("stop", operation="stop_error", template="stopped")]))
            call(base, "/api/workspaces", method="POST", status=201, payload={"id": "p160-b", "name": "B"})

            failed = start(base, "p160-stops")
            early = [start(base, "p160-ok") for _ in range(3)]
            time.sleep(0.3)
            middle = int(time.time() * 1000)
            time.sleep(0.3)
            late = [start(base, "p160-ok") for _ in range(3)] + [start(base, "p160-other")]
            everything = sorted([failed, *early, *late], reverse=True)

            # The one failed run is the oldest of eight: a page of one still holds it.
            assert ids(base, "status=failed&limit=1") == [failed], ids(base, "status=failed&limit=1")
            [item] = listed(base, "status=failed")
            assert (item["status"], item["state"], item["workflow_id"]) == ("failed", "dead_letter", "p160-stops"), item
            assert ids(base, "status=dead_letter") == [failed] and ids(base, "status=cancelled") == []
            assert ids(base, "status=succeeded") == [run for run in everything if run != failed]
            assert ids(base, "status=all") == everything and ids(base) == everything

            # By workflow, and by source.
            assert ids(base, "workflow_id=p160-other") == [late[-1]], ids(base, "workflow_id=p160-other")
            assert ids(base, "workflow_id=p160-ok&status=failed") == []
            assert ids(base, "trigger_type=manual") == everything and ids(base, "trigger_type=webhook") == []

            # By when they started: the instant between the two batches, as milliseconds and as text.
            after = ids(base, f"started_after={middle}")
            assert after == sorted(late, reverse=True), (after, late)
            assert ids(base, f"started_before={middle}") == sorted([failed, *early], reverse=True)
            text = datetime.fromtimestamp(middle / 1000, timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.") + f"{middle % 1000:03d}Z"
            assert ids(base, "started_after=" + quote(text)) == after, text
            assert ids(base, f"started_after={middle}&workflow_id=p160-ok&limit=2") == sorted(late[:3], reverse=True)[:2]
            assert ids(base, f"started_after={middle + 3_600_000}") == []

            # Page by page, each asked for with the last run of the one before.
            seen, before = [], None
            while True:
                page = ids(base, "limit=3" + (f"&before={before}" if before else ""))
                if not page:
                    break
                assert len(page) <= 3 and len(seen) < len(everything), (page, seen)
                seen += page
                before = page[-1]
            assert seen == everything, (seen, everything)

            # The runs are the default workspace's: another workspace lists none.
            assert ids(base, "workspace_id=p160-b") == [] and ids(base, "workspace_id=default") == everything

            # What cannot be a filter is refused, in words.
            for query, word in (("status=done", "status must be one of"), ("started_after=yesterday", "started_after must be"),
                                ("before=0", "before must be a run id"), ("trigger_type=web%20hook", "invalid trigger_type"),
                                (f"started_after={middle}&started_before={middle}", "earlier than started_before")):
                refused = listed(base, query, status=400)
                assert word in json.dumps(refused), (query, refused)
    print(json.dumps({"studio_phase160_run_history_filters": "passed", "checks": 21}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
