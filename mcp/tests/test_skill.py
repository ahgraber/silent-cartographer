"""The agent skill is served from the package, and `install_skill` runs the command that writes it.

The skill folder lives at the repository root; the package carries a committed copy
because a wheel holds only files under the package. The copy must not drift, and the
server must serve it with no binary installed.
"""

from __future__ import annotations

import json
import os
from pathlib import Path

from c10r_mcp import binary, surface
from c10r_mcp.server import create_server
from conftest import (
    ERAS,
    REPO_ROOT,
    RecordingElicitation,
    accept_elicitation,
    call,
    client,
    init_git_repo,
    message_of,
    run_c10r,
    serve,
    write_answering_binary,
    write_fixture_crate,
)
import pytest

REPOSITORY_SKILL = REPO_ROOT / "skills" / "c10r"
PACKAGED_SKILL = Path(__file__).resolve().parents[1] / "src" / "c10r_mcp" / "skill"


def files_under(folder: Path) -> dict[str, bytes]:
    return {path.relative_to(folder).as_posix(): path.read_bytes() for path in folder.rglob("*") if path.is_file()}


def test_the_packaged_skill_matches_the_repository_skill() -> None:
    """Each file under the package's copy equals the repository's, byte for byte, and no file is extra."""
    repository = files_under(REPOSITORY_SKILL)

    assert repository, f"no skill files under {REPOSITORY_SKILL}"
    assert files_under(PACKAGED_SKILL) == repository, "run `just sync-skill` to refresh the package's copy"


@pytest.fixture
def no_binary_server(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    """A server started on a host where `c10r` cannot be found."""
    monkeypatch.setenv("PATH", str(tmp_path / "empty"))
    monkeypatch.delenv(binary.BINARY_ENV_VAR, raising=False)
    missing = binary.BinaryState(binary.Assessment(binary.BinaryStatus.MISSING, detail="no c10r"))
    return create_server(missing, tmp_path)


@pytest.mark.parametrize("era", ERAS)
async def test_the_skill_is_served_without_a_binary(no_binary_server, era: str) -> None:
    """Every skill file is listed and returns the packaged content."""
    expected = files_under(PACKAGED_SKILL)

    async with client(no_binary_server, era) as connected:
        listed = {str(resource.uri): resource for resource in await connected.list_resources()}
        served: dict[str, bytes] = {}
        for path in expected:
            uri = f"skill://c10r/{path}"
            assert uri in listed, f"{uri} is not listed; listed: {sorted(listed)}"
            contents = await connected.read_resource(uri)
            text = contents[0].text
            served[path] = text.encode()

    assert served == expected


@pytest.fixture
def repository(tmp_path: Path) -> Path:
    """A git worktree with no installed skill."""
    root = tmp_path / "repository"
    root.mkdir()
    write_fixture_crate(root)
    init_git_repo(root)
    return root


@pytest.fixture
def echoing_server(tmp_path: Path, repository: Path):
    """A server whose binary echoes the arguments it was run with."""
    stub = write_answering_binary(tmp_path / "bin" / "c10r", surface.SURFACE_VERSION, "echo")
    return serve(str(stub), repository)


async def test_an_unacknowledged_skill_install_writes_nothing(echoing_server, repository: Path) -> None:
    """The refusal states what would be written and how to proceed."""
    handler = RecordingElicitation(accept_elicitation)

    result = await call(echoing_server, "install_skill", {}, elicitation_handler=handler)

    assert result.is_error
    message = message_of(result)
    assert ".agents/skills/c10r" in message, message
    assert "acknowledge" in message, message
    assert "c10r skill install" in message, message
    assert handler.prompts == []
    assert not (repository / ".agents").exists()


@pytest.mark.parametrize(
    ("arguments", "command"),
    [
        ({}, "skill install"),
        ({"claude": True}, "skill install --claude"),
        ({"claude": False, "global": True}, "skill install --global --no-claude"),
    ],
)
async def test_install_skill_maps_its_parameters_to_the_command(echoing_server, arguments: dict, command: str) -> None:
    """`claude` selects `--claude` or `--no-claude`, `global` selects `--global`, and the user is asked about that command."""
    handler = RecordingElicitation(accept_elicitation)

    result = await call(
        echoing_server, "install_skill", {"acknowledge": True, **arguments}, elicitation_handler=handler
    )

    assert not result.is_error, result.content
    assert result.structured_content["args"] == command, result.structured_content
    assert f"Run `c10r {command}`?" in handler.prompts[0], handler.prompts


def install_with_command(binary: str, root: Path, *flags: str) -> dict:
    """Run `c10r skill install` in `root` and return its machine answer."""
    completed = run_c10r(binary, ["skill", "install", *flags], root)
    assert completed.returncode == 0, completed.stderr.decode(errors="replace")
    return json.loads(completed.stdout)


def snapshot(root: Path) -> dict[str, tuple[str, bytes | str]]:
    """Every file, link, and folder under `root` outside `.git`, keyed by relative path.

    A file maps to its bytes; a link to its target.
    """
    entries: dict[str, tuple[str, bytes | str]] = {}
    for current, folders, names in os.walk(root):
        folders[:] = [name for name in folders if name != ".git"]
        for name in [*folders, *names]:
            path = Path(current) / name
            key = path.relative_to(root).as_posix()
            if path.is_symlink():
                entries[key] = ("link", os.readlink(path))
            elif path.is_dir():
                entries[key] = ("folder", "")
            else:
                entries[key] = ("file", path.read_bytes())
    return entries


def relative_outcomes(answer: dict, root: Path) -> list[dict]:
    """The reported paths rewritten relative to the repository root they were reported for."""
    return [
        {**entry, "path": Path(entry["path"]).resolve().relative_to(root.resolve()).as_posix()}
        for entry in answer["paths"]
    ]


@pytest.mark.parametrize("era", ERAS)
async def test_the_served_skill_matches_the_binary(c10r_binary: str, repository: Path, era: str) -> None:
    """Each served skill file equals the file `c10r skill install` writes, byte for byte."""
    install_with_command(c10r_binary, repository, "--no-claude")
    installed = files_under(repository / ".agents" / "skills" / "c10r")
    assert installed, "the command wrote no skill files"

    async with client(serve(c10r_binary, repository), era) as connected:
        listed = {str(resource.uri) for resource in await connected.list_resources()}
        served: dict[str, bytes] = {}
        for path in installed:
            uri = f"skill://c10r/{path}"
            assert uri in listed, f"{uri} is not listed; listed: {sorted(listed)}"
            served[path] = (await connected.read_resource(uri))[0].text.encode()

    assert served == installed


@pytest.mark.parametrize("claude", [True, False])
async def test_install_skill_matches_the_command(c10r_binary: str, tmp_path: Path, claude: bool) -> None:
    """A confirmed `install_skill` leaves the same files, links, and reported outcomes as the command."""
    roots = {}
    for name in ("tool", "command"):
        roots[name] = tmp_path / name
        roots[name].mkdir()
        write_fixture_crate(roots[name])
        init_git_repo(roots[name])
    before = snapshot(roots["tool"])
    assert before == snapshot(roots["command"])

    result = await call(
        serve(c10r_binary, roots["tool"]),
        "install_skill",
        {"acknowledge": True, "claude": claude},
        elicitation_handler=accept_elicitation,
    )
    assert not result.is_error, result.content
    answer = install_with_command(c10r_binary, roots["command"], "--claude" if claude else "--no-claude")

    after = snapshot(roots["tool"])
    assert after != before
    assert after == snapshot(roots["command"])
    assert (".claude/skills/c10r" in after) is claude
    assert relative_outcomes(result.structured_content, roots["tool"]) == relative_outcomes(answer, roots["command"])
