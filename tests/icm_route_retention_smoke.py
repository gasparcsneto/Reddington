"""Close the ICM expiry boundary and recover its historical receipt."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from time import sleep
from unittest.mock import patch

from icm_context_routing_smoke import INPUT, route, set_policy, verify_attach
from identity_smoke import call, signin
from local_model_context_guard_smoke import FIXTURE_POLICY, configure
from memory_retention_api_smoke import now_ms, until
from profile_context_attachments_smoke import fixture_peer
from profile_inference_smoke import ROUTE
from server_harness import launch, test_binary

NOTE_KEY = "retention-synthetic"
NOTE_PATH = "/api/memory/alpha/" + NOTE_KEY
NOTE_TEXT = "Synthetic pre-expiry marker."
TASK = "expiry-check"


def main():
    with TemporaryDirectory(prefix="reddington-icm-expiry-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        database = root / "test.sqlite"
        with fixture_peer() as (port, _, trace, seen):
            tokens = configure(root, port, FIXTURE_POLICY, profiles="alpha,beta")
            set_policy(root, [route(TASK, key=NOTE_KEY)])
            with launch(test_binary(), database) as base:
                alpha = signin(base, "alpha", tokens["alpha"])
                deadline = now_ms() + 4000
                memory = call(base, NOTE_PATH, token=alpha, method="PUT",
                              payload={"value": NOTE_TEXT, "retention": until(deadline)})
                receipt = verify_attach(base, alpha, seen, TASK, skill=None, memory=NOTE_TEXT)
                assert receipt["context"]["memory"] == {
                    name: memory[name] for name in ("key", "expires_ms", "updated_ms")
                }
                assert NOTE_TEXT not in json.dumps(receipt)
            sleep(max(0, deadline - now_ms()) / 1000)
            before = len(trace)
            with launch(test_binary(), database) as base:
                alpha = signin(base, "alpha", tokens["alpha"])
                beta = signin(base, "beta", tokens["beta"])
                call(base, NOTE_PATH, token=alpha, status=404)
                assert call(base, ROUTE + "/" + TASK, token=alpha) == receipt
                call(base, ROUTE + "/" + TASK, token=beta, status=403)
                call(base, ROUTE.replace("alpha", "beta") + "/" + TASK, token=beta, status=404)
                request = {"input": INPUT, "context_route": TASK}
                replay = call(base, ROUTE, token=alpha, method="POST", payload=request | {"request_key": TASK})
                assert replay["reused"] and replay["turn"] == receipt
                call(base, ROUTE, token=alpha, method="POST", status=404,
                     payload=request | {"request_key": "after-expiration"})
                call(base, ROUTE + "/after-expiration", token=alpha, status=404)
                assert len(trace) == before
    print(json.dumps({"new_turn_after_expiration": 404, "persisted_receipt_after_restart": True,
                      "cross_profile_history_denied": True, "provider_requests_after_expiration": 0}))


if __name__ == "__main__":
    main()
