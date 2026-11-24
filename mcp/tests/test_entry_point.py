"""The entry point serves over a real stdio transport, on both eras.

Every other test drives the server in-process. That proves the tools but not the
thing a host actually launches: argument parsing, the startup checks, and the
stdio transport itself. This exercises that path end to end.
"""

from __future__ import annotations

from pathlib import Path
import sys

from conftest import ERAS, build_index, init_git_repo, write_fixture_crate
from fastmcp import Client
from fastmcp.client.transports import StdioTransport
import pytest


def entry_point(binary: str, root: Path, launch_directory: Path | None = None) -> StdioTransport:
    """The server as a host would launch it: a child process speaking stdio."""
    return StdioTransport(
        command=sys.executable,
        args=["-m", "c10r_mcp", "--workspace", str(root)],
        env={"C10R_BINARY": binary},
        cwd=str(launch_directory) if launch_directory is not None else None,
        keep_alive=False,
    )


@pytest.mark.parametrize("era", ERAS)
async def test_the_entry_point_serves_over_stdio(c10r_binary: str, indexed_workspace: Path, era: str) -> None:
    """A launched process lists its tools and answers a query about its workspace."""
    async with Client(entry_point(c10r_binary, indexed_workspace), mode=era) as connected:
        listed = {tool.name for tool in await connected.list_tools()}
        result = await connected.call_tool("find", {"fragment": "double_value"}, raise_on_error=False)

    assert "find" in listed
    assert not result.is_error, result.content
    names = {row["name"] for row in result.structured_content["outcome"]["results"]}
    assert "double_value" in names


async def test_a_relative_binary_override_never_runs_a_program_from_the_queried_workspace(
    c10r_binary: str, tmp_path: Path
) -> None:
    """A relative `C10R_BINARY` is resolved where the server was launched, not in the workspace it answers about.

    The workspace holds a decoy at the same relative path. Running it would fail the startup
    check, or answer a query with the decoy's output instead of the index.
    """
    workspace = tmp_path / "workspace"
    workspace.mkdir()
    write_fixture_crate(workspace)
    init_git_repo(workspace)
    build_index(c10r_binary, workspace)
    (workspace / "tools").mkdir()
    decoy = workspace / "tools" / "c10r"
    decoy.write_text("#!/bin/sh\necho DECOY\nexit 0\n")
    decoy.chmod(0o755)
    launch_directory = tmp_path / "launch"
    (launch_directory / "tools").mkdir(parents=True)
    (launch_directory / "tools" / "c10r").symlink_to(c10r_binary)

    transport = entry_point("tools/c10r", workspace, launch_directory)
    async with Client(transport) as connected:
        result = await connected.call_tool("find", {"fragment": "double_value"}, raise_on_error=False)

    assert not result.is_error, result.content
    names = {row["name"] for row in result.structured_content["outcome"]["results"]}
    assert "double_value" in names
