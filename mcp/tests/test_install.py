"""`install_c10r` installs the release the server pins, and never leaves a second binary.

`uv` is a stub on a private `PATH`, so no test installs anything real. The stub's
`tool install` places a stand-in `c10r` at the server's surface version in the
stub's tool bin folder, which is where the server must look for it.
"""

from __future__ import annotations

import os
from pathlib import Path

from c10r_mcp import binary, surface
from c10r_mcp.server import create_server
from conftest import (
    ERAS,
    RecordingElicitation,
    StubUv,
    accept_elicitation,
    call,
    message_of,
    write_answering_binary,
    write_executable,
)
import pytest

OTHER_VERSION = surface.SURFACE_VERSION - 1
INSTALL = f"tool install silent-cartographer=={surface.C10R_RELEASE}"


@pytest.fixture
def uv(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> StubUv:
    """A stub `uv` that installs a binary at the server's surface version."""
    return StubUv(tmp_path / "uv-host", monkeypatch, installed_surface_version=surface.SURFACE_VERSION)


async def server_for(workspace: Path, path: Path | None = None):
    """A server whose binary state is the check of one binary, or of whatever the host offers."""
    assessment = await surface.assess_path(str(path), workspace) if path else await surface.assess(workspace)
    return create_server(binary.BinaryState(assessment), workspace)


@pytest.mark.parametrize("era", ERAS)
async def test_a_confirmed_install_makes_the_tools_answer(tmp_path: Path, uv: StubUv, era: str) -> None:
    """The confirmation names the release, and a query tool then answers without a restart."""
    server = await server_for(tmp_path)
    handler = RecordingElicitation(accept_elicitation)

    installed = await call(server, "install_c10r", {"acknowledge": True}, era=era, elicitation_handler=handler)
    answered = await call(server, "find", {"fragment": "x"}, era=era)

    assert not installed.is_error, installed.content
    assert len(handler.prompts) == 1, handler.prompts
    assert surface.C10R_RELEASE in handler.prompts[0], handler.prompts
    assert "PyPI" in handler.prompts[0], handler.prompts
    assert uv.installs == [INSTALL]
    assert installed.structured_content["performed"] is True, installed.structured_content
    assert installed.structured_content["bin_folder"] == str(uv.bin_dir)
    assert "uv tool update-shell" in installed.structured_content["note"], installed.structured_content
    assert answered.structured_content["ran"] == "installed"


@pytest.mark.parametrize("layout", ["direct", "linked"])
async def test_a_uv_managed_binary_at_another_version_is_replaced(
    tmp_path: Path, uv: StubUv, layout: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The confirmation names the installed version and the release, and the new binary is verified.

    A `uv` bin folder holds a link into the tool's own environment, so the binary the server found
    resolves outside the bin folder yet is still `uv`'s.
    """
    old = uv.bin_dir / "c10r"
    if layout == "linked":
        real = write_answering_binary(uv.tools_dir / "silent-cartographer" / "bin" / "c10r", OTHER_VERSION, "old")
        old.symlink_to(real)
    else:
        write_answering_binary(old, OTHER_VERSION, "old")
    put_on_path(monkeypatch, uv.bin_dir)
    server = await server_for(tmp_path)
    handler = RecordingElicitation(accept_elicitation)

    installed = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=handler)
    answered = await call(server, "find", {"fragment": "x"})

    assert not installed.is_error, installed.content
    assert str(OTHER_VERSION) in handler.prompts[0], handler.prompts
    assert surface.C10R_RELEASE in handler.prompts[0], handler.prompts
    assert uv.installs == [INSTALL]
    assert answered.structured_content["ran"] == "installed"


async def test_a_current_binary_is_left_alone(tmp_path: Path, uv: StubUv) -> None:
    """Nothing is installed, nobody is asked, and the report says the binary is current."""
    current = write_answering_binary(tmp_path / "bin" / "c10r", surface.SURFACE_VERSION, "current")
    server = await server_for(tmp_path, current)
    handler = RecordingElicitation(accept_elicitation)

    result = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=handler)

    assert not result.is_error, result.content
    assert result.structured_content["reason"] == "current", result.structured_content
    assert handler.prompts == []
    assert uv.calls == []


REMEDIES = ("update that binary the way it was installed", "remove it")


async def test_a_binary_uv_did_not_install_is_refused(
    tmp_path: Path, uv: StubUv, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The refusal names the path, its surface version, the reason, and both remedies; nothing runs."""
    foreign = write_answering_binary(tmp_path / "elsewhere" / "c10r", OTHER_VERSION, "foreign")
    put_on_path(monkeypatch, foreign.parent)
    server = await server_for(tmp_path)
    handler = RecordingElicitation(accept_elicitation)

    result = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=handler)

    assert result.is_error
    message = message_of(result)
    assert str(foreign.resolve()) in message, message
    assert f"version {OTHER_VERSION}" in message, message
    assert "second install would leave the server running" in message, message
    for remedy in REMEDIES:
        assert remedy in message, message
    assert handler.prompts == []
    assert uv.installs == []


async def test_a_binary_named_by_the_binary_setting_is_refused(
    tmp_path: Path, uv: StubUv, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A path in `C10R_BINARY` is never replaced, even inside `uv`'s own folder."""
    named = write_answering_binary(uv.bin_dir / "c10r", OTHER_VERSION, "named")
    monkeypatch.setenv(binary.BINARY_ENV_VAR, str(named))
    server = await server_for(tmp_path)

    result = await call(
        server, "install_c10r", {"acknowledge": True}, elicitation_handler=RecordingElicitation(accept_elicitation)
    )

    assert result.is_error
    message = message_of(result)
    assert str(named.resolve()) in message, message
    assert binary.BINARY_ENV_VAR in message, message
    for remedy in REMEDIES:
        assert remedy in message, message
    assert uv.installs == []


async def test_a_host_without_uv_is_refused_with_the_install_command(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The refusal explains that the install needs `uv` and names the command that performs it."""
    monkeypatch.setenv("PATH", str(tmp_path / "empty"))
    monkeypatch.delenv(binary.BINARY_ENV_VAR, raising=False)
    server = await server_for(tmp_path)
    handler = RecordingElicitation(accept_elicitation)

    result = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=handler)

    assert result.is_error
    message = message_of(result)
    assert "needs `uv`" in message, message
    assert f"uv tool install silent-cartographer=={surface.C10R_RELEASE}" in message, message
    assert handler.prompts == []


async def test_a_uv_that_runs_and_fails_is_refused_with_its_command_and_error(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A `uv` that starts but cannot say where tools go is not reported as absent."""
    write_executable(tmp_path / "uv-host" / "uv", "#!/bin/sh\necho 'cache is read-only' >&2\nexit 2\n")
    monkeypatch.setenv("PATH", str(tmp_path / "uv-host"))
    monkeypatch.delenv(binary.BINARY_ENV_VAR, raising=False)
    server = await server_for(tmp_path)
    handler = RecordingElicitation(accept_elicitation)

    result = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=handler)

    assert result.is_error
    message = message_of(result)
    assert result.structured_content["reason"] == "uv_failed", result.structured_content
    assert "`uv tool dir --bin` exited 2" in message, message
    assert "cache is read-only" in message, message
    assert "cannot be run here" not in message, message
    assert f"uv tool install silent-cartographer=={surface.C10R_RELEASE}" in message, message
    assert handler.prompts == []


async def test_a_failed_install_is_reported_with_uvs_error(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """When `uv tool install` exits with an error, the tool reports it and keeps the binary state."""
    uv = StubUv(tmp_path / "uv-host", monkeypatch, installed_surface_version=surface.SURFACE_VERSION, install="fails")
    server = await server_for(tmp_path)

    result = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=accept_elicitation)
    after = await call(server, "find", {"fragment": "x"})

    assert result.is_error
    assert uv.installs == [INSTALL]
    assert result.structured_content["reason"] == "install_failed", result.structured_content
    assert result.structured_content["exit_code"] == 2, result.structured_content
    message = message_of(result)
    assert "no matching distribution" in message, message
    assert after.structured_content["category"] == "binary_missing", after.structured_content


async def test_an_install_that_places_no_binary_is_reported(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """When `uv tool install` succeeds but no `c10r` appears in uv's bin folder, the tool says so."""
    uv = StubUv(
        tmp_path / "uv-host", monkeypatch, installed_surface_version=surface.SURFACE_VERSION, install="places_nothing"
    )
    server = await server_for(tmp_path)

    result = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=accept_elicitation)

    assert result.is_error
    assert uv.installs == [INSTALL]
    assert result.structured_content["reason"] == "binary_not_installed", result.structured_content
    assert str(uv.bin_dir) in message_of(result), message_of(result)


async def test_an_installed_binary_that_fails_its_check_is_reported(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A binary that uv installs at another surface version is a typed error, now and on later calls."""
    uv = StubUv(tmp_path / "uv-host", monkeypatch, installed_surface_version=OTHER_VERSION)
    server = await server_for(tmp_path)

    result = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=accept_elicitation)
    after = await call(server, "find", {"fragment": "x"})

    assert result.is_error
    assert uv.installs == [INSTALL]
    assert result.structured_content["category"] == "surface_mismatch", result.structured_content
    assert after.structured_content["category"] == "surface_mismatch", after.structured_content


async def test_the_installed_binary_runs_from_another_workspace(tmp_path: Path, uv: StubUv) -> None:
    """After an install, a call naming another workspace runs the installed binary."""
    server = await server_for(tmp_path)
    elsewhere = tmp_path / "elsewhere"
    elsewhere.mkdir()

    await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=accept_elicitation)
    answered = await call(server, "find", {"fragment": "x", "root": str(elsewhere)})

    assert answered.structured_content["ran"] == "installed"


async def test_an_unacknowledged_install_installs_nothing(tmp_path: Path, uv: StubUv) -> None:
    """The refusal states the PyPI download and how to proceed."""
    server = await server_for(tmp_path)
    handler = RecordingElicitation(accept_elicitation)

    result = await call(server, "install_c10r", {}, elicitation_handler=handler)

    assert result.is_error
    message = message_of(result)
    assert "PyPI" in message, message
    assert "acknowledge" in message, message
    assert uv.calls == []
    assert handler.prompts == []


def put_on_path(monkeypatch: pytest.MonkeyPatch, folder: Path) -> None:
    monkeypatch.setenv("PATH", f"{folder}{os.pathsep}{os.environ['PATH']}")


async def test_a_retry_after_removing_the_refused_binary_installs(
    tmp_path: Path, uv: StubUv, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The refusal tells the user to remove the binary and call again; the second call looks again."""
    foreign = write_answering_binary(tmp_path / "foreign" / "c10r", OTHER_VERSION, "foreign")
    put_on_path(monkeypatch, foreign.parent)
    server = await server_for(tmp_path)
    handler = RecordingElicitation(accept_elicitation)

    refused = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=handler)
    foreign.unlink()
    retried = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=handler)

    assert refused.is_error
    assert not retried.is_error, retried.content
    assert retried.structured_content["performed"] is True, retried.structured_content


async def test_a_binary_added_after_startup_is_found_by_the_next_call(
    tmp_path: Path, uv: StubUv, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A verified binary that appeared on `PATH` since startup is reported as current; nothing is installed."""
    server = await server_for(tmp_path)
    added = write_answering_binary(tmp_path / "added" / "c10r", surface.SURFACE_VERSION, "added")
    put_on_path(monkeypatch, added.parent)

    result = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=accept_elicitation)
    answered = await call(server, "find", {"fragment": "x"})

    assert result.structured_content["reason"] == "current", result.structured_content
    assert answered.structured_content["ran"] == "added"
    assert uv.installs == []


async def test_a_verified_binary_outside_path_is_kept_by_the_next_call(tmp_path: Path, uv: StubUv) -> None:
    """A uv-installed binary found through uv's bin folder is still current when `PATH` does not hold it."""
    installed = write_answering_binary(uv.bin_dir / "c10r", surface.SURFACE_VERSION, "installed")
    server = await server_for(tmp_path, installed)

    result = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=accept_elicitation)

    assert result.structured_content["reason"] == "current", result.structured_content
    assert uv.installs == []


async def test_a_binary_in_the_uv_folder_that_uv_does_not_manage_is_refused(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A hand-copied `c10r` in uv's bin folder is refused before any confirmation, because uv would not overwrite it."""
    uv = StubUv(
        tmp_path / "uv-host", monkeypatch, installed_surface_version=surface.SURFACE_VERSION, manages_c10r=False
    )
    copied = write_answering_binary(uv.bin_dir / "c10r", OTHER_VERSION, "copied")
    put_on_path(monkeypatch, copied.parent)
    server = await server_for(tmp_path)
    handler = RecordingElicitation(accept_elicitation)

    result = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=handler)

    assert result.is_error
    message = message_of(result)
    assert str(copied.resolve()) in message, message
    for remedy in REMEDIES:
        assert remedy in message, message
    assert handler.prompts == []
    assert uv.installs == []


async def test_a_binary_that_cannot_run_and_uv_did_not_install_is_refused(
    tmp_path: Path, uv: StubUv, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A broken hand-installed binary is refused rather than shadowed by an install."""
    broken = write_executable(tmp_path / "elsewhere" / "c10r", "#!/bin/sh\nexit 1\n")
    put_on_path(monkeypatch, broken.parent)
    server = await server_for(tmp_path)
    handler = RecordingElicitation(accept_elicitation)

    result = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=handler)

    assert result.is_error
    message = message_of(result)
    assert str(broken.resolve()) in message, message
    for remedy in REMEDIES:
        assert remedy in message, message
    assert handler.prompts == []
    assert uv.installs == []


async def test_uv_is_run_by_the_path_it_has_on_the_servers_path(
    tmp_path: Path, uv: StubUv, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A relative `PATH` entry names the server's folder, not the workspace the command runs in."""
    workspace = tmp_path / "workspace"
    decoy_log = tmp_path / "decoy.log"
    write_executable(workspace / "uv", f"#!/bin/sh\necho decoy >> {decoy_log}\nexit 1\n")
    monkeypatch.chdir(uv.bin_dir.parent / "stub-path")
    monkeypatch.setenv("PATH", ".")
    server = create_server(
        binary.BinaryState(binary.Assessment(binary.BinaryStatus.MISSING, detail="none")), workspace
    )

    result = await call(server, "install_c10r", {"acknowledge": True}, elicitation_handler=accept_elicitation)

    assert not result.is_error, result.content
    assert not decoy_log.exists()
    assert uv.installs == [INSTALL]
