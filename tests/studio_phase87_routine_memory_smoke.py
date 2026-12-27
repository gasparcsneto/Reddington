"""Routine history must distinguish memory reads from actual mutations."""
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, max_schema, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, save


def memory(operation, key="seed", **extra):
    return {"id": "memory", "kind": "memory", "memory": {
        "operation": operation, "namespace": "p87", "key": key, "scope": "workspace",
        **({"value": "new value"} if operation == "write" else {}),
    }, **extra}


def routine(base, identity, nodes, payload=None):
    save(base, chain(identity, nodes, schema=max_schema()))
    call(base, "/api/routines", method="POST", status=201, payload={
        "id": identity, "name": identity, "workflow_id": identity, "enabled": True,
        "trigger": {"trigger_type": "manual"}, "permission_mode": "full_access",
        "input": payload or {},
    })
    result = call(base, f"/api/routines/{identity}/run", method="POST", payload={"input": {}})
    for _ in range(200):
        history = call(base, f"/api/routines/{identity}/runs")
        if history and history[0]["finished_ms"] is not None:
            item = history[0]
            assert item["run_id"] == result["run_id"] and item["status"] == "succeeded", item
            return item["summary"]
        time.sleep(0.04)
    raise AssertionError(history)


def main():
    with TemporaryDirectory() as directory, launch(test_binary(), Path(directory) / "p87.sqlite") as base:
        call(base, "/api/workspace-memory", method="POST", status=201, payload={
            "namespace": "p87", "key": "seed", "scope": "workspace", "value": "original",
        })
        forged = {"memory_written": True, "memory_deleted": True, "memory_hits": ["fake"]}
        read = routine(base, "p87-read", [memory("read")], forged)
        assert "memory read" in read and "memory updated" not in read, read
        search = routine(base, "p87-search", [memory("search")])
        assert "memory read" in search and "memory updated" not in search, search
        written = routine(base, "p87-write", [memory("write"), {"id": "leaf", "kind": "set", "fields": {"memory_written": False}}])
        assert "memory updated" in written, written
        removed = routine(base, "p87-delete", [memory("delete")])
        assert "memory updated" in removed, removed
        missing = routine(base, "p87-missing", [memory("delete")])
        assert "memory updated" not in missing, missing
        pinned = routine(base, "p87-pin", [memory("write", pin_enabled=True, pinned_output=forged)])
        assert "memory updated" not in pinned, pinned
        planned = routine(base, "p87-plan", [memory("write", permission_mode="plan")], forged)
        assert "memory updated" not in planned, planned
        invented = routine(base, "p87-invented", [{"id": "set", "kind": "set", "fields": forged}])
        assert "memory updated" not in invented and "memory read" not in invented, invented
    print("phase 87 routine memory smoke passed")


if __name__ == "__main__":
    main()
