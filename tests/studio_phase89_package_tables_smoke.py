"""Package previews reject table errors before installing any workflow or table."""
import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, max_schema, test_binary
from studio_phase42_packages_smoke import call
from studio_phase60_stop_and_respond_smoke import chain


def package(identity, tables):
    value = {
        "format": "reddington.package", "package_version": 1,
        "id": identity, "name": identity, "version": "1.0.0",
        "contents": {"workflows": [chain(identity, [{"id": "finish", "kind": "set",
                                                   "fields": {"done": True}}], schema=max_schema())],
                     "data_tables": tables},
        "requirements": {},
    }
    canonical = json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":"))
    value["integrity"] = {"sha256": hashlib.sha256(canonical.encode()).hexdigest()}
    return value


def table(name, columns=None):
    return {"name": name, "columns": [{"name": "amount", "type": "number"}] if columns is None else columns}


def reject(base, identity, tables):
    document = package(identity, tables)
    before = call(base, "/api/tables")["tables"]
    for dry in (True, False):
        result = call(base, "/api/packages/import", method="POST", status=400,
                      payload={"package": document, "dry_run": dry})
        assert "integrity" not in result["message"], result
        call(base, "/api/workflows/" + identity, status=404)
        assert call(base, "/api/tables")["tables"] == before
        assert not any(x["id"] == identity for x in call(base, "/api/packages")["packages"])


def main():
    with TemporaryDirectory() as tmp, launch(test_binary(), Path(tmp) / "p89.sqlite") as base:
        reject(base, "p89-name", [table("valid-first"), table("bad name")])
        reject(base, "p89-column", [table("valid-first"), table("bad", [{"name": "bad-column", "type": "number"}])])
        reject(base, "p89-type", [table("bad", [{"name": "amount", "type": "not-a-type"}])])
        reject(base, "p89-duplicate", [table("same"), table("same")])
        reject(base, "p89-capacity", [table("table-" + str(i)) for i in range(65)])
        reject(base, "p89-shape", {"not": "an array"})
        document = package("p89-valid", [table("valid-first"), table("valid-second")])
        preview = call(base, "/api/packages/import", method="POST",
                       payload={"package": document, "dry_run": True})
        assert preview["created"]["data_tables"] == 2, preview
        call(base, "/api/workflows/p89-valid", status=404)
        assert not any(t["name"] in ("valid-first", "valid-second") for t in call(base, "/api/tables")["tables"])
        made = call(base, "/api/packages/import", method="POST", payload={"package": document})
        assert made["created"]["data_tables"] == 2, made
        call(base, "/api/workflows/p89-valid")
        repeat = call(base, "/api/packages/import", method="POST",
                      payload={"package": document, "dry_run": True})
        assert repeat["skipped"]["data_tables"] == 2, repeat
    print("phase 89 package table preflight smoke passed")


if __name__ == "__main__":
    main()
