"""Installing the `c10r` binary this server was built against, with `uv`.

The server installs one release, `C10R_RELEASE`, with `uv tool install`, and then
finds the binary in uv's tool bin folder rather than on its own `PATH`: a bin
folder that did not exist when the server started is not on that `PATH`.

An install is refused when it would leave a second `c10r` on the host. The server
runs the binary it found, so a second copy would never be the one that answers.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass
import os
from pathlib import Path
import shutil
from typing import Any

from fastmcp.tools.base import ToolResult

from c10r_mcp import binary, errors, surface

UV = "uv"


@dataclass(frozen=True, slots=True)
class UvFolders:
    """The two folders `uv` keeps installed tools in."""

    bin: Path
    """Where `uv` places each tool's executables."""

    tools: Path
    """Where `uv` keeps each tool's environment. An executable in the bin folder links into here."""

    def holds(self, path: Path) -> bool:
        """Whether a resolved path lies in a folder `uv` manages."""
        return any(path.is_relative_to(folder.resolve()) for folder in (self.bin, self.tools))


@dataclass(frozen=True, slots=True)
class UvOutput:
    """One finished `uv` invocation."""

    command: str
    stdout: str
    stderr: str
    exit_code: int


async def run_uv(args: Sequence[str], cwd: Path) -> UvOutput | None:
    """Run `uv`, or return `None` when it cannot be started.

    `uv` is looked up on this process's `PATH` and launched by absolute path: the
    command runs in the workspace, where a relative `PATH` entry would name another folder.
    """
    found = shutil.which(UV)
    if found is None:
        return None
    try:
        stdout, stderr, exit_code = await binary.capture(os.path.abspath(found), args, cwd)  # noqa: ASYNC240 - string normalization against the cwd, no I/O
    except OSError:
        return None
    return UvOutput(
        command=" ".join([UV, *args]),
        stdout=stdout.decode("utf-8", errors="replace"),
        stderr=stderr.decode("utf-8", errors="replace"),
        exit_code=exit_code,
    )


async def uv_folders(cwd: Path) -> UvFolders | UvOutput | None:
    """Ask `uv` where it keeps tools.

    Returns `None` when `uv` cannot be started, and the failed run when `uv` ran
    and exited non-zero.
    """
    answers: list[Path] = []
    for args in (["tool", "dir", "--bin"], ["tool", "dir"]):
        ran = await run_uv(args, cwd)
        if ran is None:
            return None
        if ran.exit_code != 0:
            return ran
        answers.append(Path(ran.stdout.strip()))
    return UvFolders(bin=answers[0], tools=answers[1])


async def uv_manages_c10r(cwd: Path) -> bool:
    """Whether `uv tool list` shows `silent-cartographer` with a `c10r` executable.

    The list is a `<name> v<version>` line per tool, each followed by one `- <executable>` line per executable.
    """
    listed = await run_uv(["tool", "list"], cwd)
    if listed is None or listed.exit_code != 0:
        return False
    owner = None
    for line in listed.stdout.splitlines():
        if line.startswith("- "):
            executable = line[2:].split(maxsplit=1)
            if owner == surface.PACKAGE and executable and executable[0] == binary.BINARY_NAME:
                return True
        elif line.strip():
            owner = line.split(maxsplit=1)[0]
    return False


def _refusal(reason: str, message: str) -> ToolResult:
    """Build a refusal to install, which changed nothing."""
    return ToolResult(
        content=f"Refusing: {message}",
        structured_content={"performed": False, "reason": reason},
        is_error=True,
    )


def _without_uv() -> ToolResult:
    return _refusal(
        "uv_unavailable",
        f"installing `c10r` needs `{UV}`, which cannot be run here. Install uv (https://docs.astral.sh/uv/), "
        f"then call `install_c10r` again, or run `{surface.INSTALL_COMMAND}` in a shell.",
    )


def _uv_failed(ran: UvOutput) -> ToolResult:
    return _refusal(
        "uv_failed",
        f"`{ran.command}` exited {ran.exit_code}, so the folders `uv` installs tools into are unknown. "
        f"Its error output: {ran.stderr.strip()} Fix `{UV}` so that command succeeds, "
        f"then call `install_c10r` again, or run `{surface.INSTALL_COMMAND}` in a shell.",
    )


def _second_binary(assessment: binary.Assessment, named_by_setting: bool) -> ToolResult:
    """Build the refusal for a binary an install would not replace."""
    path = assessment.path or os.environ.get(binary.BINARY_ENV_VAR, "")
    if assessment.status is binary.BinaryStatus.MISMATCH:
        what = f"`{path}` is a `c10r` at command-surface version {assessment.reported_version}"
    else:
        what = f"`{path}` is not a usable `c10r`"
    if named_by_setting:
        what += f", named by {binary.BINARY_ENV_VAR}"
        removal = f"remove it and unset {binary.BINARY_ENV_VAR}"
    else:
        what += ", and `uv tool install` did not install it"
        removal = "remove it"
    return _refusal(
        "second_binary",
        f"{what}, so a second install would leave the server running `{path}`. Either update that binary the way it "
        f"was installed, or {removal} and call `install_c10r` again.",
    )


def already_current_report(assessment: binary.Assessment) -> dict[str, Any]:
    """Report a binary that already matches the server: nothing is installed."""
    return {
        "performed": False,
        "reason": "current",
        "binary": assessment.path,
        "surface_version": surface.SURFACE_VERSION,
        "message": f"`{assessment.path}` already reports command-surface version {surface.SURFACE_VERSION}, "
        "which this server was built against. Nothing was installed.",
    }


async def preflight(assessment: binary.Assessment, cwd: Path) -> ToolResult | UvFolders:
    """Decide whether an install may be offered for a binary that is not verified.

    Returns the folders `uv` uses when it may, and otherwise the refusal to hand
    back. Nothing is installed and nobody is asked here.
    """
    named_by_setting = bool(os.environ.get(binary.BINARY_ENV_VAR))
    if named_by_setting:
        return _second_binary(assessment, named_by_setting=True)

    folders = await uv_folders(cwd)
    if folders is None:
        return _without_uv()
    if isinstance(folders, UvOutput):
        return _uv_failed(folders)

    if assessment.path is not None:
        managed = folders.holds(Path(assessment.path)) and await uv_manages_c10r(cwd)
        if not managed:
            return _second_binary(assessment, named_by_setting=False)
    return folders


async def reassess(state: binary.BinaryState, cwd: Path) -> binary.Assessment:
    """Check the binary again, so a refusal's remedy or a later install is seen without a restart.

    A binary the state already holds and that still verifies is kept, because one
    installed by `uv` may be outside `PATH`, where a fresh lookup cannot find it.
    Otherwise the lookup startup uses is repeated, and a verified result replaces the state.
    """
    held = state.current
    if held.status is binary.BinaryStatus.VERIFIED and held.path is not None:
        rechecked = await surface.assess_path(held.path, cwd)
        if rechecked.status is binary.BinaryStatus.VERIFIED:
            return rechecked
    fresh = await surface.assess(cwd)
    if fresh.status is binary.BinaryStatus.VERIFIED:
        state.current = fresh
    return fresh


def cost_text(assessment: binary.Assessment) -> str:
    """Describe what an install does, for the acknowledgment refusal and the confirmation."""
    replaced = (
        f" It replaces the installed `c10r` at command-surface version {assessment.reported_version}."
        if assessment.status is binary.BinaryStatus.MISMATCH
        else ""
    )
    return (
        f"downloads the `{surface.PACKAGE}` {surface.C10R_RELEASE} release from PyPI and installs `c10r` from it "
        f"with `uv tool install`.{replaced}"
    )


def _on_path(folder: Path) -> bool:
    """Whether the server's own `PATH` includes a folder."""
    wanted = folder.resolve()
    return any(entry and Path(entry).resolve() == wanted for entry in os.environ.get("PATH", "").split(os.pathsep))


async def perform(state: binary.BinaryState, folders: UvFolders, cwd: Path) -> ToolResult | dict[str, Any]:
    """Run the install, check what it produced, and make that binary the server's.

    The state is replaced by whatever the check of the installed binary found, so
    later calls run the installed binary without a restart.
    """
    installed = await run_uv(["tool", "install", surface.REQUIREMENT], cwd)
    if installed is None:
        return _without_uv()
    if installed.exit_code != 0:
        diagnostic = installed.stderr.strip()
        return ToolResult(
            content=f"`{surface.INSTALL_COMMAND}` exited {installed.exit_code}. {diagnostic}",
            structured_content={
                "performed": False,
                "reason": "install_failed",
                "exit_code": installed.exit_code,
                "diagnostic": diagnostic,
            },
            is_error=True,
        )

    located = (folders.bin / binary.BINARY_NAME).resolve()
    if not located.is_file():
        return ToolResult(
            content=f"`{surface.INSTALL_COMMAND}` succeeded, but there is no `{binary.BINARY_NAME}` in {folders.bin}.",
            structured_content={"performed": False, "reason": "binary_not_installed"},
            is_error=True,
        )
    checked = await surface.assess_path(str(located), cwd)
    state.current = checked
    if checked.status is not binary.BinaryStatus.VERIFIED:
        return errors.binary_unavailable(checked, surface.SURFACE_VERSION)

    report: dict[str, Any] = {
        "performed": True,
        "release": surface.C10R_RELEASE,
        "binary": checked.path,
        "surface_version": surface.SURFACE_VERSION,
        "bin_folder": str(folders.bin),
    }
    if not _on_path(folders.bin):
        report["note"] = (
            f"{folders.bin} is not on PATH, so a shell will not find `c10r`; the server does. "
            f"Run `{UV} tool update-shell` to add it."
        )
    return report
