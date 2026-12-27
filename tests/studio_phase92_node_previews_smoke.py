"""Cache and table inspector previews execute real SQL and roll it back."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase29_api_smoke import call


def cache(base, mode, **options):
    return call(base, "/api/nodes/cache/test", method="POST", payload={
        "namespace": "preview-lab", "mode": mode, "key_template": "entry",
        "value_template": "{{input.reply}}", "input": {"reply": "original"},
        **options,
    })


def table(base, operation, **options):
    return call(base, "/api/nodes/data_table/test", method="POST", payload={
        "table_name": "preview_rows", "operation": operation, "auto_create": True,
        "key_field": "key", "record_template": {"key": "key1", "title": "original"},
        **options,
    })


def main():
    with TemporaryDirectory() as tmp, launch(test_binary(), Path(tmp) / "p92.sqlite") as base:
        initial = cache(base, "set")
        assert initial["status"] == "stored" and initial["test_mode"] == "preview", initial
        assert call(base, "/api/cache?namespace=preview-lab")["total_entries"] == 0
        assert cache(base, "get")["hit"] is False
        seeded = cache(base, "set", apply=True)
        assert seeded["test_mode"] == "apply", seeded
        for _ in range(2):
            peek = cache(base, "get")
            assert peek["hit"] is True and peek["hit_count"] == 1, peek
        listed = call(base, "/api/cache?namespace=preview-lab")
        assert listed["total_entries"] == 1 and listed["total_hits"] == 0, listed
        deleting = cache(base, "invalidate", key_template="*")
        assert deleting["invalidated"] == 1 and deleting["test_mode"] == "preview", deleting
        assert cache(base, "get")["hit"] is True
        assert cache(base, "invalidate", key_template="*", apply=True)["invalidated"] == 1
        assert call(base, "/api/cache?namespace=preview-lab")["total_entries"] == 0

        imagined = table(base, "upsert")
        assert imagined["ok"] and imagined["test_mode"] == "preview", imagined
        assert imagined["row"]["title"] == "original", imagined
        assert not call(base, "/api/tables")["tables"]
        saved = table(base, "upsert", apply=True)
        assert saved["ok"] and saved["test_mode"] == "apply", saved
        identity = saved["table_id"]
        changed = table(base, "upsert", record_template={"key": "key1", "title": "changed"})
        assert changed["row"]["title"] == "changed" and changed["test_mode"] == "preview", changed
        rows = call(base, f"/api/tables/{identity}/rows")["rows"]
        assert len(rows) == 1 and rows[0]["row"]["title"] == "original", rows
        deleted = table(base, "delete", filter_field="key", filter_value="key1")
        assert deleted["ok"] and deleted["count"] == 1 and deleted["test_mode"] == "preview", deleted
        assert call(base, f"/api/tables/{identity}/rows")["count"] == 1
        assert table(base, "delete", filter_field="key", filter_value="key1", apply=True)["count"] == 1
        assert call(base, f"/api/tables/{identity}/rows")["count"] == 0
    print("phase 92 nonmutating inspector previews smoke passed")


if __name__ == "__main__":
    main()
