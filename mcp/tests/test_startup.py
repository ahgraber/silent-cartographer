"""The server answers only through a binary at the command surface it was built against.

A missing binary or a different surface version does not stop the server; each
tool call fails with a typed error that names both versions where there are two,
and that is unlike an index-state failure, whose remedy is a rebuild.
"""

from __future__ import annotations

import json
from pathlib import Path
import stat
import tomllib

from c10r_mcp import surface
from c10r_mcp.binary import BINARY_ENV_VAR, BinaryUnavailableError, Completed, locate_binary
from c10r_mcp.errors import answer, binary_unavailable
from conftest import REPO_ROOT, client, serve, write_executable
from fastmcp.exceptions import ToolError
import pytest

STUB_TEMPLATE = """\
#!/bin/sh
if [ "$1" = "--json" ]; then shift; fi
if [ "$1" = "manifest" ]; then
  cat <<'JSON'
{json_payload}
JSON
  exit 0
fi
exit 1
"""


def write_stub_binary(path: Path, surface_version: int) -> Path:
    """A stand-in `c10r` reporting one chosen surface version and nothing else."""
    payload = json.dumps({"surface_version": surface_version, "help": "stub", "commands": [], "index": {}})
    path.write_text(STUB_TEMPLATE.format(json_payload=payload))
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return path


async def test_a_matching_surface_version_serves_its_tools(c10r_binary: str, indexed_workspace: Path) -> None:
    """The installed binary agrees with the recorded version, and the tools appear."""
    reported = await surface.check(c10r_binary, indexed_workspace)

    assert reported == surface.SURFACE_VERSION
    server = serve(c10r_binary, indexed_workspace)
    async with client(server) as connected:
        assert {tool.name for tool in await connected.list_tools()}


async def test_a_differing_surface_version_refuses_and_names_both(tmp_path: Path, indexed_workspace: Path) -> None:
    """A different reported version stops the server, with both numbers and the remedy."""
    stub = write_stub_binary(tmp_path / "c10r", surface.SURFACE_VERSION + 1)

    with pytest.raises(surface.SurfaceMismatchError) as refusal:
        await surface.check(str(stub), indexed_workspace)

    message = str(refusal.value)
    assert str(surface.SURFACE_VERSION) in message, message
    assert str(surface.SURFACE_VERSION + 1) in message, message
    assert "version-alignment" in message, message
    assert "rebuilding the index will not resolve it" in message, message


@pytest.mark.parametrize(
    ("emitted", "described"),
    [
        ("[]", "list"),
        ("null", "NoneType"),
        ('"seven"', "str"),
    ],
)
async def test_a_manifest_that_is_not_an_object_is_refused(
    tmp_path: Path, indexed_workspace: Path, emitted: str, described: str
) -> None:
    """Valid JSON that is not a surface index refuses rather than crashing."""
    stub = tmp_path / "c10r"
    stub.write_text(f"#!/bin/sh\nprintf '%s' '{emitted}'\n")
    stub.chmod(0o755)

    with pytest.raises(BinaryUnavailableError, match=described):
        await surface.check(str(stub), indexed_workspace)


async def test_a_manifest_without_a_version_number_is_refused(tmp_path: Path, indexed_workspace: Path) -> None:
    """A surface version that is not a number is refused, not compared."""
    stub = write_stub_binary(tmp_path / "c10r", surface.SURFACE_VERSION)
    stub.write_text(
        stub.read_text().replace(f'"surface_version": {surface.SURFACE_VERSION}', '"surface_version": "7"')
    )

    with pytest.raises(BinaryUnavailableError, match="not a version number"):
        await surface.check(str(stub), indexed_workspace)


def test_an_unrunnable_binary_is_a_distinct_startup_failure(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """A named path that cannot be executed reports against that path."""
    not_executable = tmp_path / "c10r"
    not_executable.write_text("not a program")
    monkeypatch.setenv(BINARY_ENV_VAR, str(not_executable))

    with pytest.raises(BinaryUnavailableError, match=str(not_executable)):
        locate_binary()


async def test_a_binary_that_cannot_be_run_names_how_to_install_one(tmp_path: Path) -> None:
    """The refusal says no tool can answer and names the pinned install command and the override."""
    missing = tmp_path / "absent" / "c10r"

    assessment = await surface.assess_path(str(missing), tmp_path)
    message = binary_unavailable(assessment, surface.SURFACE_VERSION).structured_content["diagnostic"]

    assert str(missing) in message, message
    assert "No tool can answer" in message, message
    assert f"uv tool install silent-cartographer=={surface.C10R_RELEASE}" in message, message
    assert BINARY_ENV_VAR in message, message


@pytest.mark.parametrize(
    ("body", "cause"),
    [
        ("echo 'broken.' >&2; exit 3", "exited 3"),
        ("printf 'not json'", "did not emit JSON"),
    ],
)
async def test_a_manifest_failure_names_the_command_to_run_by_hand(
    tmp_path: Path, indexed_workspace: Path, body: str, cause: str
) -> None:
    """A manifest the server cannot read names the cause and the command to run by hand."""
    stub = tmp_path / "c10r"
    stub.write_text(f"#!/bin/sh\n{body}\n")
    stub.chmod(0o755)

    with pytest.raises(BinaryUnavailableError) as failure:
        await surface.check(str(stub), indexed_workspace)

    message = str(failure.value)
    assert cause in message, message
    assert f"{stub} manifest" in message, message


@pytest.mark.parametrize("stdout", [b"not json", b"[]"])
def test_an_unparseable_answer_says_no_answer_was_returned(stdout: bytes) -> None:
    """The cause is stated as unknown and the binary override is named."""
    with pytest.raises(ToolError) as failure:
        answer(Completed(stdout=stdout, stderr="", exit_code=0))

    message = str(failure.value)
    assert "no answer" in message, message
    assert BINARY_ENV_VAR in message, message


def test_the_release_pin_matches_the_crate() -> None:
    """The release `install_c10r` installs is the crate version of the commit the server was built from."""
    crate = tomllib.loads((REPO_ROOT / "Cargo.toml").read_text())

    # Cargo spells a candidate `1.2.0-rc.1`; PyPI and `uv tool install` spell it `1.2.0rc1`.
    assert crate["package"]["version"].replace("-rc.", "rc") == surface.C10R_RELEASE


async def test_an_undecodable_manifest_is_a_binary_failure_not_a_crash(tmp_path: Path) -> None:
    """Bytes that are not UTF-8 are reported like any other unparseable manifest, so startup goes on."""
    stub = write_executable(tmp_path / "c10r", "#!/bin/sh\nprintf '\\200\\200'\n")

    assessment = await surface.assess_path(str(stub), tmp_path)

    assert assessment.status.value == "missing", assessment
    assert "did not emit JSON" in assessment.detail, assessment.detail


def test_an_undecodable_answer_says_no_answer_was_returned() -> None:
    """The same unparseable-answer error is raised for bytes that are not UTF-8."""
    with pytest.raises(ToolError, match="no answer"):
        answer(Completed(stdout=b"\x80\x80", stderr="", exit_code=0))
