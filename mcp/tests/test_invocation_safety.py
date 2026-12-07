"""The child process is located and stopped safely.

Both properties here follow from the same decision: every invocation runs with
its working directory set to the caller's workspace. That makes the binary path
and the process lifetime the server's problem rather than the shell's.
"""

from __future__ import annotations

import asyncio
from collections.abc import Callable
import os
from pathlib import Path
import signal
import sys

from c10r_mcp import binary
from c10r_mcp.server import create_server
from conftest import accept_elicitation, call
import pytest


def test_a_binary_from_the_environment_resolves_absolute(
    tmp_path: Path, c10r_binary: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A relative override is made absolute before it is ever run.

    An invocation runs with its working directory set to the workspace, so a
    relative path would be checked here and resolved there — running whichever
    program sat at that path inside the repository being indexed.
    """
    (tmp_path / "tools").mkdir()
    (tmp_path / "tools" / "c10r").symlink_to(c10r_binary)
    monkeypatch.chdir(tmp_path)
    monkeypatch.setenv(binary.BINARY_ENV_VAR, "tools/c10r")

    located = binary.locate_binary()

    assert Path(located).is_absolute(), located


def test_a_binary_from_path_resolves_absolute(
    tmp_path: Path, c10r_binary: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The same holds for a binary discovered through a relative PATH entry."""
    (tmp_path / "bin").mkdir()
    (tmp_path / "bin" / "c10r").symlink_to(c10r_binary)
    monkeypatch.chdir(tmp_path)
    monkeypatch.delenv(binary.BINARY_ENV_VAR, raising=False)
    monkeypatch.setenv("PATH", "bin")

    located = binary.locate_binary()

    assert Path(located).is_absolute(), located


def is_running(pid: int) -> bool:
    """Whether a process with this identifier still exists."""
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


async def eventually(condition: Callable[[], bool], seconds: float = 10.0) -> bool:
    """Poll `condition` until it holds or the deadline passes, and report whether it held."""
    deadline = asyncio.get_running_loop().time() + seconds
    while not condition():
        if asyncio.get_running_loop().time() > deadline:
            return False
        await asyncio.sleep(0.05)
    return True


async def test_a_cancelled_build_stops_its_command(tmp_path: Path) -> None:
    """Cancelling a build call through a client ends the command it started.

    Without cleanup the child outlives the cancelled call, so a build would go on rewriting
    the store after the caller believes it stopped. The stand-in command records its own
    process identifier and then waits, so the test can tell when the child exists and when
    it is gone.
    """
    pid_file = tmp_path / "pid"
    command = tmp_path / "c10r"
    command.write_text(f"#!/bin/sh\necho $$ > '{pid_file}'\nexec sleep 60\n")
    command.chmod(0o755)
    server = create_server(str(command), tmp_path)

    build = asyncio.create_task(call(server, "build", {"acknowledge": True}, elicitation_handler=accept_elicitation))
    assert await eventually(lambda: pid_file.exists() and pid_file.read_text().strip().isdigit()), (
        "the build never started its command"
    )
    pid = int(pid_file.read_text())
    try:
        build.cancel()
        with pytest.raises(asyncio.CancelledError):
            await build

        assert await eventually(lambda: not is_running(pid)), f"command {pid} outlived the cancelled call"
    finally:
        if is_running(pid):
            os.kill(pid, signal.SIGKILL)


async def test_a_call_without_input_gives_the_command_no_standard_input(tmp_path: Path) -> None:
    """The command never reads the server's own standard input.

    Under the stdio transport that stream carries the protocol, so a child that
    inherited it could consume the host's messages. The server's standard input
    is pointed at a pipe here, so an inherited stream is observable.
    """
    probe = tmp_path / "probe"
    probe.write_text(
        f"#!{sys.executable}\n"
        "import os\n"
        "seen, null = os.fstat(0), os.stat(os.devnull)\n"
        "print('null' if (seen.st_dev, seen.st_ino) == (null.st_dev, null.st_ino) else 'inherited')\n"
    )
    probe.chmod(0o755)
    saved = os.dup(0)
    read_end, write_end = os.pipe()
    try:
        os.dup2(read_end, 0)
        completed = await binary.run(str(probe), [], tmp_path)
    finally:
        os.dup2(saved, 0)
        for fd in (saved, read_end, write_end):
            os.close(fd)

    assert completed.stdout.decode().strip() == "null"


@pytest.mark.parametrize("activated", ["server", "client"])
async def test_a_call_runs_the_command_without_an_activated_environment(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, activated: str
) -> None:
    """The command never sees the server's activated environment."""
    value = sys.prefix if activated == "server" else str(tmp_path / "client-env")
    monkeypatch.setenv("VIRTUAL_ENV", value)
    probe = tmp_path / "probe"
    probe.write_text(f"#!{sys.executable}\nimport os\nprint(os.environ.get('VIRTUAL_ENV', 'unset'))\n")
    probe.chmod(0o755)

    completed = await binary.run(str(probe), [], tmp_path)

    assert completed.stdout.decode().strip() == "unset"
