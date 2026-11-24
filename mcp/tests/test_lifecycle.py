"""A lifecycle operation happens behind verified consent, or not at all.

Two gates, guaranteeing different things. The acknowledgment parameter
guarantees deliberateness — the tool cannot be triggered by an agent exploring
the surface — but not consent, since the agent sets it. Confirmation is the
consent the server can verify. A client that cannot carry a confirmation is
refused rather than proceeding on the agent's own say-so, and because this
server's whole mechanism is running the CLI, the refusal always has a real
command to name.
"""

from __future__ import annotations

from pathlib import Path

from c10r_mcp.server import create_server
from conftest import (
    ERAS,
    HOOK_PATH,
    MODERN_ERA,
    STORE_DIR,
    RecordingElicitation,
    accept_elicitation,
    call,
    decline_elicitation,
    init_git_repo,
    untouched,
    write_fixture_crate,
)
import pytest


@pytest.fixture
def fresh_workspace(tmp_path: Path) -> Path:
    """A git worktree with no index and no commit hook."""
    write_fixture_crate(tmp_path)
    init_git_repo(tmp_path)
    return tmp_path


@pytest.fixture
def fresh_server(c10r_binary: str, fresh_workspace: Path):
    """A server whose default root is that untouched worktree."""
    return create_server(c10r_binary, fresh_workspace)


async def test_an_unacknowledged_build_changes_nothing(fresh_server, fresh_workspace: Path) -> None:
    """The refusal states the cost, and no store is created."""
    result = await call(fresh_server, "build", {}, elicitation_handler=accept_elicitation)

    assert result.is_error
    assert untouched(fresh_workspace)
    message = " ".join(block.text for block in result.content)
    assert "acknowledge" in message, message
    assert "minutes" in message, message
    assert "c10r build" in message, message


async def test_an_unacknowledged_hook_installation_writes_nothing(fresh_server, fresh_workspace: Path) -> None:
    """The refusal states what would be written, and nothing is."""
    result = await call(fresh_server, "hooks_install", {}, elicitation_handler=accept_elicitation)

    assert result.is_error
    assert untouched(fresh_workspace)
    message = " ".join(block.text for block in result.content)
    assert "hook files" in message, message
    assert "hook directory" in message, message
    assert "acknowledge" in message, message
    assert "c10r hooks install" in message, message


async def test_an_unacknowledged_invocation_asks_the_client_nothing(fresh_server, fresh_workspace: Path) -> None:
    """The deliberateness gate is checked first, so no prompt reaches the user."""
    handler = RecordingElicitation()

    result = await call(fresh_server, "build", {}, elicitation_handler=handler)

    assert result.is_error
    assert handler.prompts == [], handler.prompts
    assert untouched(fresh_workspace)


@pytest.mark.parametrize("era", ERAS)
async def test_a_confirmed_build_is_performed(fresh_server, fresh_workspace: Path, era: str) -> None:
    """Acknowledged and confirmed, the index is built and the answer comes back within the call itself."""
    result = await call(
        fresh_server,
        "build",
        {"acknowledge": True},
        era=era,
        elicitation_handler=accept_elicitation,
    )

    assert not result.is_error, result.content
    assert (fresh_workspace / STORE_DIR).exists()
    assert "aligned" in result.structured_content, result.structured_content


@pytest.mark.parametrize("era", ERAS)
async def test_a_confirmed_hook_installation_is_performed(fresh_server, fresh_workspace: Path, era: str) -> None:
    """Acknowledged and confirmed, the client is asked about this tool's command and the hook is written."""
    handler = RecordingElicitation()

    result = await call(
        fresh_server,
        "hooks_install",
        {"acknowledge": True},
        era=era,
        elicitation_handler=handler,
    )

    assert len(handler.prompts) == 1, handler.prompts
    assert "c10r hooks install" in handler.prompts[0], handler.prompts
    assert "c10r build" not in handler.prompts[0], handler.prompts
    assert not result.is_error, result.content
    hook = fresh_workspace / HOOK_PATH
    assert hook.is_file()
    assert hook.stat().st_mode & 0o111, oct(hook.stat().st_mode)


@pytest.mark.parametrize("era", ERAS)
async def test_a_declined_confirmation_performs_nothing(fresh_server, fresh_workspace: Path, era: str) -> None:
    """Declining leaves every store, file, and repository as it was."""
    result = await call(
        fresh_server,
        "build",
        {"acknowledge": True},
        era=era,
        elicitation_handler=decline_elicitation,
    )

    assert not result.is_error, result.content
    assert result.structured_content == {"performed": False, "reason": "declined"}
    assert untouched(fresh_workspace)


@pytest.mark.parametrize("era", ERAS)
@pytest.mark.parametrize("tool", ["build", "hooks_install"])
async def test_a_client_that_cannot_be_asked_is_refused_with_its_remedy(
    fresh_server, fresh_workspace: Path, era: str, tool: str
) -> None:
    """No elicitation capability means no operation, and a command to run instead."""
    result = await call(fresh_server, tool, {"acknowledge": True}, era=era)

    assert result.is_error
    assert result.structured_content == {"performed": False, "reason": "cannot_confirm"}
    assert untouched(fresh_workspace)
    message = " ".join(block.text for block in result.content)
    assert "cannot be asked to confirm" in message, message
    assert ("c10r build" if tool == "build" else "c10r hooks install") in message, message


async def test_a_build_names_the_language_backend_it_is_told_to_use(c10r_binary: str, tmp_path: Path) -> None:
    """A workspace holding both project manifests builds only once `language` selects a backend."""
    write_fixture_crate(tmp_path)
    (tmp_path / "pyproject.toml").write_text('[project]\nname = "both"\nversion = "0"\n')
    init_git_repo(tmp_path)
    server = create_server(c10r_binary, tmp_path)

    unselected = await call(server, "build", {"acknowledge": True}, elicitation_handler=accept_elicitation)
    selected = await call(
        server, "build", {"acknowledge": True, "language": "rust"}, elicitation_handler=accept_elicitation
    )

    assert unselected.is_error
    assert "--language" in unselected.structured_content["diagnostic"], unselected.structured_content
    assert not selected.is_error, selected.content
    assert selected.structured_content["rebuilt"] is True, selected.structured_content
    assert (tmp_path / STORE_DIR).exists()


async def test_a_forced_build_is_displayed_as_the_forced_command(fresh_server, fresh_workspace: Path) -> None:
    """What the user is shown — and told to run in a shell — is the command that would run."""
    result = await call(fresh_server, "build", {"force": True}, elicitation_handler=accept_elicitation)

    assert result.is_error
    assert untouched(fresh_workspace)
    message = " ".join(block.text for block in result.content)
    assert "c10r build --force" in message, message


async def test_a_current_index_skips_and_force_rebuilds(fresh_server, fresh_workspace: Path) -> None:
    """A repeat build passes the skip through, and `force` reaches the binary."""
    first = await call(
        fresh_server,
        "build",
        {"acknowledge": True},
        era=MODERN_ERA,
        elicitation_handler=accept_elicitation,
    )
    assert not first.is_error, first.content
    assert first.structured_content["rebuilt"] is True, first.structured_content

    # Nothing changed, so the second build reports the index already current.
    second = await call(
        fresh_server,
        "build",
        {"acknowledge": True},
        era=MODERN_ERA,
        elicitation_handler=accept_elicitation,
    )
    assert not second.is_error, second.content
    assert second.structured_content["rebuilt"] is False, second.structured_content

    # The forced build analyzes the same unchanged workspace: evidence `--force` was forwarded.
    forced = await call(
        fresh_server,
        "build",
        {"acknowledge": True, "force": True},
        era=MODERN_ERA,
        elicitation_handler=accept_elicitation,
    )
    assert not forced.is_error, forced.content
    assert forced.structured_content["rebuilt"] is True, forced.structured_content


async def test_a_confirmed_forced_build_states_the_replacement_and_replaces_the_store(
    fresh_server, fresh_workspace: Path
) -> None:
    """The user is told the index is replaced; the confirmed command carries `--yes` and replaces it."""
    built = await call(fresh_server, "build", {"acknowledge": True}, elicitation_handler=accept_elicitation)
    assert not built.is_error, built.content
    assert "replaced_store" not in built.structured_content, built.structured_content

    handler = RecordingElicitation()
    forced = await call(
        fresh_server,
        "build",
        {"acknowledge": True, "force": True},
        elicitation_handler=handler,
    )

    assert len(handler.prompts) == 1, handler.prompts
    assert "c10r build --force" in handler.prompts[0], handler.prompts
    assert "--yes" not in handler.prompts[0], handler.prompts
    assert "replaces the stored index with a new one" in handler.prompts[0], handler.prompts
    # With no terminal behind the server, the binary accepts the forced build only because `--yes` was passed.
    assert not forced.is_error, forced.content
    assert forced.structured_content["rebuilt"] is True, forced.structured_content
    assert "replaced_store" in forced.structured_content, forced.structured_content


async def test_a_client_that_cannot_confirm_a_forced_build_is_told_to_run_it_without_yes(
    fresh_server, fresh_workspace: Path
) -> None:
    """The shell remedy is the forced command, which asks at a terminal, not one that skips the question."""
    result = await call(fresh_server, "build", {"acknowledge": True, "force": True})

    assert result.is_error
    assert untouched(fresh_workspace)
    message = " ".join(block.text for block in result.content)
    assert "c10r build --force" in message, message
    assert "--yes" not in message, message


async def test_an_unforced_build_confirmation_names_the_plain_command(fresh_server, fresh_workspace: Path) -> None:
    """The unforced confirmation is not a replacement prompt and the command run has no `--force`."""
    handler = RecordingElicitation()

    result = await call(fresh_server, "build", {"acknowledge": True}, elicitation_handler=handler)

    assert not result.is_error, result.content
    assert len(handler.prompts) == 1, handler.prompts
    assert "Run `c10r build`?" in handler.prompts[0], handler.prompts
    assert "does nothing when the stored index already matches" in handler.prompts[0], handler.prompts
    assert "--force" not in handler.prompts[0], handler.prompts
    assert "replaced_store" not in result.structured_content, result.structured_content
