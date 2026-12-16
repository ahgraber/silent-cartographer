"""The server starts whatever the binary's state, and answers only through a verified one.

A failed check records what was found rather than stopping the server, so a user
who installed only `c10r-mcp` can still reach `install_c10r`. Every other tool
reports the state as a typed error that names the recovery.
"""

from __future__ import annotations

from pathlib import Path

from c10r_mcp import binary, surface
from c10r_mcp.__main__ import _prepare
from c10r_mcp.errors import Category
from c10r_mcp.server import create_server
from conftest import (
    HANDSHAKE_ERA,
    RecordingElicitation,
    accept_elicitation,
    call,
    client,
    init_git_repo,
    untouched,
    write_answering_binary,
    write_fixture_crate,
)
import pytest

ALL_TOOLS = {
    "get",
    "trace",
    "find",
    "search",
    "similar",
    "clones",
    "impact",
    "build",
    "install_hooks",
    "install_skill",
    "install_c10r",
}


async def test_a_matching_surface_serves(tmp_path: Path) -> None:
    """A query tool returns the command's answer when the binary reports the built surface version."""
    stub = write_answering_binary(tmp_path / "bin" / "c10r", surface.SURFACE_VERSION, "matching")
    state = binary.BinaryState(await surface.assess_path(str(stub), tmp_path))
    server = create_server(state, tmp_path)

    result = await call(server, "find", {"fragment": "x"})

    assert not result.is_error, result.content
    assert result.structured_content["ran"] == "matching"


async def test_a_differing_surface_is_a_typed_error(tmp_path: Path) -> None:
    """The error names both versions and `install_c10r`, in a category no `c10r` exit code maps to."""
    stub = write_answering_binary(tmp_path / "bin" / "c10r", surface.SURFACE_VERSION + 1, "other")
    state = binary.BinaryState(await surface.assess_path(str(stub), tmp_path))
    server = create_server(state, tmp_path)

    result = await call(server, "find", {"fragment": "x"})

    assert result.is_error
    assert result.structured_content["category"] == Category.SURFACE_MISMATCH
    assert result.structured_content["exit_code"] is None
    diagnostic = result.structured_content["diagnostic"]
    assert str(surface.SURFACE_VERSION) in diagnostic, diagnostic
    assert str(surface.SURFACE_VERSION + 1) in diagnostic, diagnostic
    assert "install_c10r" in diagnostic, diagnostic


async def test_a_missing_binary_is_a_typed_error(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """The error names the binary and `install_c10r`, in a category distinct from a version difference."""
    monkeypatch.setenv("PATH", str(tmp_path))
    monkeypatch.delenv(binary.BINARY_ENV_VAR, raising=False)
    state, _ = await _prepare(str(tmp_path))
    server = create_server(state, tmp_path)

    result = await call(server, "find", {"fragment": "x"})

    assert result.is_error
    assert result.structured_content["category"] == Category.BINARY_MISSING
    diagnostic = result.structured_content["diagnostic"]
    assert "c10r" in diagnostic, diagnostic
    assert "install_c10r" in diagnostic, diagnostic
    assert "command-surface version" not in diagnostic, diagnostic


@pytest.mark.parametrize("era", [HANDSHAKE_ERA, "auto"])
async def test_a_failed_check_leaves_the_server_reachable(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, era: str
) -> None:
    """A client still connects, lists every tool, receives the instructions, and reads the skill."""
    monkeypatch.setenv("PATH", str(tmp_path))
    monkeypatch.delenv(binary.BINARY_ENV_VAR, raising=False)
    state, _ = await _prepare(str(tmp_path))
    server = create_server(state, tmp_path)

    async with client(server, era) as connected:
        listed = {tool.name for tool in await connected.list_tools()}
        instructions = connected.instructions
        skill = await connected.read_resource("skill://c10r/SKILL.md")

    assert listed == ALL_TOOLS
    assert instructions
    assert skill[0].text.startswith("---")


@pytest.mark.parametrize("tool", ["build", "install_hooks", "install_skill"])
async def test_lifecycle_tools_wait_for_a_binary(tmp_path: Path, monkeypatch: pytest.MonkeyPatch, tool: str) -> None:
    """With no binary, an acknowledged lifecycle tool fails typed and nothing is asked or written."""
    workspace = tmp_path / "workspace"
    workspace.mkdir()
    write_fixture_crate(workspace)
    init_git_repo(workspace)
    monkeypatch.setenv("PATH", str(tmp_path / "empty"))
    monkeypatch.delenv(binary.BINARY_ENV_VAR, raising=False)
    state, _ = await _prepare(str(workspace))
    server = create_server(state, workspace)
    handler = RecordingElicitation(accept_elicitation)

    result = await call(server, tool, {"acknowledge": True}, elicitation_handler=handler)

    assert result.is_error
    assert result.structured_content["category"] == Category.BINARY_MISSING
    assert handler.prompts == [], handler.prompts
    assert untouched(workspace)
    assert not (workspace / ".agents").exists()
