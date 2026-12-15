"""Optional interoperability fixture for the official MCP Python SDK 2.3.0."""

import asyncio
from importlib.metadata import version

from mcp import types
from mcp.server import Server
from mcp.server.stdio import stdio_server

from mcp_catalog_peer import DATA


async def catalog(_context, _params):
    return types.ListToolsResult(tools=[
        types.Tool.model_validate({**DATA, "name": name})
        for name in ("text.preview", "text.hidden", "text.unlisted")
    ])


async def main():
    if version("mcp") != "2.3.0":
        raise RuntimeError("the SDK fixture expects mcp 2.3.0")
    server = Server("reddington-sdk-fixture", version="0.1", on_list_tools=catalog)
    async with stdio_server() as (reader, writer):
        await server.run(reader, writer, server.create_initialization_options())


if __name__ == "__main__":
    asyncio.run(main())
