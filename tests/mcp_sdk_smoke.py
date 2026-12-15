"""Run the controlled catalog against an installed official SDK 2.3.0."""

import argparse
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from integrations.mcp import CatalogClient, PROTOCOL, load_manifest
from integrations.stdio import sandbox_command


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--python", required=True, type=Path)
    parser.add_argument("--runtime", required=True, action="append", type=Path)
    args = parser.parse_args()
    tests = Path(__file__).resolve().parent
    peer = tests / "mcp_sdk_peer.py"
    fixture = tests / "mcp_catalog_peer.py"
    name, allowed = load_manifest(tests / "fixtures/mcp-catalog.json", ["text.preview"])
    with TemporaryDirectory(prefix="reddington-sdk-mcp-") as tmp:
        command = sandbox_command(
            [str(args.python), str(peer)], Path(tmp), [*args.runtime, peer, fixture],
        )
        client = CatalogClient(command, tmp, tmp, 8)
        try:
            tools, denied = client.discover(allowed)
        finally:
            client.close()
    assert len(tools) == 1 and denied == 2
    print(json.dumps({"protocol": PROTOCOL, "peer": name, "tools": tools, "denied": denied}))


if __name__ == "__main__":
    main()
