"""Execute one operator-selected preview against Reddington's local MCP fixture."""

import argparse
import json
from pathlib import Path
import sys
import tempfile
import time

from integrations.mcp import CatalogClient, PROTOCOL, TIMEOUT, runtime_files, schema_sha256
from integrations.mcp_pure_contract import DESCRIPTOR, TOOL, validate_arguments, validate_result
from integrations.stdio import ProtocolError, parse_json, sandbox_command

MAX_ARGUMENT_BYTES = 16_384


def read_arguments(path):
    if path == Path("-"):
        data = sys.stdin.buffer.read(MAX_ARGUMENT_BYTES + 1)
    else:
        if not path.is_file():
            raise ValueError("preview arguments must be a local regular file")
        with path.open("rb") as source:
            data = source.read(MAX_ARGUMENT_BYTES + 1)
    if len(data) > MAX_ARGUMENT_BYTES:
        raise ValueError("preview arguments exceed the file limit")
    return parse_json(data)


def call_preview(client, tool, arguments):
    if tool != TOOL:
        raise ValueError("select the bundled preview tool explicitly")
    validate_arguments(arguments)
    schema = schema_sha256(DESCRIPTOR)
    deadline = time.monotonic() + client.timeout
    client.discover({TOOL: schema}, deadline=deadline)
    response = client.call(
        "tools/call", {"name": TOOL, "arguments": arguments}, deadline=deadline,
    )
    if response.get("isError", False) is not False:
        raise ProtocolError("the MCP fixture rejected the call")
    result = response.get("structuredContent")
    validate_result(result, arguments["limit"])
    return {"protocol": PROTOCOL, "tool": TOOL, "schema_sha256": schema, "result": result}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tool", required=True, choices=[TOOL])
    parser.add_argument("--arguments", required=True, type=Path, help="Local JSON file or - for stdin")
    args = parser.parse_args()

    try:
        arguments = read_arguments(args.arguments)
        directory = Path(__file__).resolve().parent
        peer = directory / "mcp_pure_peer.py"
        contract = directory / "mcp_pure_contract.py"
        with tempfile.TemporaryDirectory(prefix="reddington-mcp-preview-") as home:
            command = sandbox_command(
                ["/usr/bin/python3", "-B", str(peer)], Path(home), runtime_files([peer, contract]),
            )
            client = CatalogClient(command, home, home, TIMEOUT)
            try:
                result = call_preview(client, args.tool, arguments)
            finally:
                client.close()
        print(json.dumps(result))
    except TimeoutError:
        parser.exit(1, "MCP preview failed: deadline exceeded\n")
    except OSError:
        parser.exit(1, "MCP preview failed: local fixture or arguments file unavailable\n")
    except (ProtocolError, ValueError) as error:
        parser.exit(1, f"MCP preview failed: {error}\n")


if __name__ == "__main__":
    main()
