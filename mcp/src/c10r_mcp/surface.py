"""The surface check holding this server to the command surface it was written against.

`c10r manifest` emits a versioned structural index of the command surface, and
its surface version changes whenever a command's structure changes. The server
compares that version against the one recorded here and answers through the
binary only when they match.

A difference does not prove a covered tool is affected, so declining to answer is
stricter than strictly necessary. It is chosen anyway: the alternative requires
deciding per tool whether a structural change touched it, and being wrong there
produces exactly the failure this gate exists to prevent — a tool offering an
option the binary no longer has.

A failed check does not stop the server. It records what was found as a binary
state, and every tool other than `install_c10r` reports that state as a typed
error. A version difference is fixed by aligning versions; an absent or
incompatible index is fixed by rebuilding, arrives per call, and carries `c10r`'s
own diagnostic.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

from c10r_mcp import binary

SURFACE_VERSION = 17
"""The command-surface version these tools were written against.

Raise this together with the tool definitions whenever `c10r`'s surface version
moves, having re-checked the affected tools against the new surface.
"""

C10R_RELEASE = "0.2.0rc1"
"""The `silent-cartographer` release whose surface this server pins.

`install_c10r` installs exactly this release. It is the `c10r` crate version
of the commit the server was built from, spelled as PyPI spells it (`1.2.0rc1` for `1.2.0-rc.1`).
"""

PACKAGE = "silent-cartographer"
"""The PyPI package that provides the `c10r` binary."""

REQUIREMENT = f"{PACKAGE}=={C10R_RELEASE}"
"""The pinned requirement `uv tool install` is given."""

INSTALL_COMMAND = f"uv tool install {REQUIREMENT}"
"""The command that installs the release this server pins.

Re-running `uv tool install` with a different pinned version replaces the
installed tool's version, so the same command covers a first install and a
replacement.
"""


_MANIFEST_REMEDY = "Run `{binary_path} manifest` yourself, or check that the binary is a current c10r."


class SurfaceMismatchError(RuntimeError):
    """The installed binary's command surface is not the one this server knows."""

    def __init__(self, message: str, reported: int) -> None:
        super().__init__(message)
        self.reported = reported
        """The surface version the binary reported."""


async def read_manifest(binary_path: str, cwd: Path) -> dict[str, Any]:
    """Read the installed binary's structural surface index.

    `manifest` answers whether or not an index has been built, so this reports
    nothing about the workspace's index state.
    """
    completed = await binary.run(binary_path, ["manifest"], cwd)
    if completed.exit_code != 0:
        raise binary.BinaryUnavailableError(
            f"`{binary_path} manifest` exited {completed.exit_code}. {_MANIFEST_REMEDY.format(binary_path=binary_path)} "
            f"Its error output: {completed.stderr.strip()}"
        )
    try:
        manifest = json.loads(completed.stdout)
    except (json.JSONDecodeError, UnicodeDecodeError) as exc:
        raise binary.BinaryUnavailableError(
            f"`{binary_path} manifest` did not emit JSON. {_MANIFEST_REMEDY.format(binary_path=binary_path)} "
            f"The parser reported: {exc}"
        ) from exc
    if not isinstance(manifest, dict):
        raise binary.BinaryUnavailableError(
            f"`{binary_path} manifest` emitted {type(manifest).__name__} rather than a "
            f"JSON object; this does not look like a `c10r` binary."
        )
    return manifest


async def check(binary_path: str, cwd: Path) -> int:
    """Confirm the installed surface is the recorded one; return its version.

    Raises `SurfaceMismatchError` on any difference, naming both versions and the
    remediation.
    """
    manifest = await read_manifest(binary_path, cwd)
    reported = manifest.get("surface_version")
    if not isinstance(reported, int) or isinstance(reported, bool):
        raise binary.BinaryUnavailableError(
            f"`{binary_path} manifest` reported a surface version of {reported!r}, "
            f"which is not a version number; this does not look like a `c10r` binary."
        )
    if reported != SURFACE_VERSION:
        raise SurfaceMismatchError(
            f"`{binary_path}` reports command-surface version {reported}; this server "
            f"was written against version {SURFACE_VERSION}. The two must match. "
            f"Upgrade the server package to one built against version {reported}, or "
            f"install a `c10r` whose surface version is {SURFACE_VERSION}. "
            f"This is a version-alignment failure, not an index-state failure: "
            f"rebuilding the index will not resolve it.",
            reported,
        )
    return reported


async def assess_path(binary_path: str, cwd: Path) -> binary.Assessment:
    """Check one binary and report the outcome as a binary state, never by raising."""
    try:
        await check(binary_path, cwd)
    except SurfaceMismatchError as mismatch:
        return binary.Assessment(binary.BinaryStatus.MISMATCH, path=binary_path, reported_version=mismatch.reported)
    except binary.BinaryUnavailableError as unusable:
        return binary.Assessment(binary.BinaryStatus.MISSING, path=binary_path, detail=str(unusable))
    return binary.Assessment(binary.BinaryStatus.VERIFIED, path=binary_path)


async def assess(cwd: Path) -> binary.Assessment:
    """Locate the binary the server would run and check it."""
    try:
        located = binary.locate_binary()
    except binary.BinaryUnavailableError as absent:
        return binary.Assessment(binary.BinaryStatus.MISSING, detail=str(absent))
    return await assess_path(located, cwd)
