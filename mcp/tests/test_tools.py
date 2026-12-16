"""The advertised surface, and where an invalid invocation is caught.

A closed value set is typed as an enumeration so the schema rejects an out-of-set
value before any command runs, which prevents the error rather than reporting it.
A constraint spanning more than one parameter cannot be expressed in a schema, so
`c10r` owns it — which means a usage error has two producing paths, and each needs
its own evidence.
"""

from __future__ import annotations

from pathlib import Path
import re
from typing import TYPE_CHECKING

from c10r_mcp.errors import Category
from conftest import HANDSHAKE_ERA, MODERN_ERA, call, client, serve
import pytest

if TYPE_CHECKING:
    from fastmcp import FastMCP

QUERY_TOOLS = {"get", "trace", "find", "search", "similar", "clones", "impact"}
LIFECYCLE_TOOLS = {"build", "install_hooks", "install_skill", "install_c10r"}

INDEX_STATE_CATEGORIES = (
    Category.ABSENT_INDEX,
    Category.INCOMPATIBLE_STORE,
    Category.UNRECOGNIZED_STORE,
)
"""The categories describing the state of the store, each with its own recovery.

`unrecognized_store` is the one that must not be omitted: its recovery is the
opposite of the other two — report the file rather than build over it — so
instructions naming only the first two would point a caller at the single remedy
the ownership guard exists to withhold.
"""

COVERED_LANGUAGES = ("Rust", "Python")
"""The languages the graph indexes, which bound what these tools can answer."""


async def advertised(server: FastMCP) -> set[str]:
    """The tool names a client sees."""
    async with client(server) as connected:
        return {tool.name for tool in await connected.list_tools()}


async def test_the_tool_list_names_the_mirrored_commands(server: FastMCP) -> None:
    """One tool per covered query command, plus the two lifecycle tools, and nothing else."""
    assert await advertised(server) == QUERY_TOOLS | LIFECYCLE_TOOLS


async def test_a_bounded_invocation_discloses_its_truncation(server: FastMCP) -> None:
    """A cap returns no more than the cap, and says the result set was cut short."""
    result = await call(server, "find", {"fragment": "e", "limit": 2})

    assert not result.is_error, result.content
    answer = result.structured_content
    assert len(answer["outcome"]["results"]) <= 2, answer
    assert answer["page"]["truncated"] is True, answer


async def test_an_out_of_set_enum_value_is_rejected_before_any_command_runs(
    indexed_workspace: Path,
) -> None:
    """The schema catches an invalid enumerated value and names the accepted set.

    The server is pointed at a binary that does not exist, so reaching the command
    at all would fail differently — the rejection proves nothing ran.
    """
    server = serve("/nonexistent/c10r", indexed_workspace)

    result = await call(server, "trace", {"reference": "double_value", "relation": "callers"})

    assert result.is_error
    assert result.structured_content["category"] == Category.USAGE, result.structured_content
    assert result.structured_content["exit_code"] is None, "no command ran, so there is no exit code"
    diagnostic = result.structured_content["diagnostic"]
    assert "callers" in diagnostic, diagnostic
    for accepted in ("containers", "contains", "references", "dependents"):
        assert accepted in diagnostic, diagnostic


async def test_an_option_that_does_not_apply_is_a_usage_error_from_the_command(
    server: FastMCP,
) -> None:
    """A cross-parameter constraint is caught by `c10r`, which names the valid form."""
    result = await call(
        server,
        "trace",
        {"reference": "double_value", "relation": "containers", "depth": 1},
    )

    assert result.is_error
    assert result.structured_content["category"] == Category.USAGE
    assert result.structured_content["exit_code"] == 2
    diagnostic = result.structured_content["diagnostic"]
    assert "--depth" in diagnostic, diagnostic
    assert "dependents" in diagnostic, diagnostic


@pytest.mark.parametrize("era", [HANDSHAKE_ERA, "auto"])
async def test_the_server_instructions_reach_a_client_on_either_era(server: FastMCP, era: str) -> None:
    """Instructions are served on the handshake era and through modern discovery.

    `auto` is how a modern client really connects: it probes `server/discover`,
    which is where the `2026-07-28` era carries instructions now that there is no
    handshake to carry them.
    """
    async with client(server, era) as connected:
        if era == "auto":
            assert connected.protocol_version == MODERN_ERA, "`auto` did not negotiate the modern era"
        instructions = connected.instructions

    assert instructions, f"no instructions reached a {era} client"
    assert "grep" in instructions or "textual search" in instructions, instructions
    for tool in QUERY_TOOLS | LIFECYCLE_TOOLS:
        assert tool in instructions, f"the instructions never mention `{tool}`"
    for category in INDEX_STATE_CATEGORIES:
        assert category in instructions, f"the instructions name no recovery for `{category}`"
    rebuild_line = next(line for line in instructions.splitlines() if Category.ABSENT_INDEX in line)
    assert Category.INCOMPATIBLE_STORE in rebuild_line, rebuild_line
    assert "build" in rebuild_line, rebuild_line
    unrecognized_line = next(line for line in instructions.splitlines() if Category.UNRECOGNIZED_STORE in line)
    assert re.search(r"\b(never|not|don't)\b[^.]*\bbuild\b", unrecognized_line), unrecognized_line
    for language in COVERED_LANGUAGES:
        assert language in instructions, f"the instructions never say the graph covers {language}"


@pytest.mark.parametrize("tool", sorted(QUERY_TOOLS | LIFECYCLE_TOOLS))
async def test_every_tool_carries_a_description(server: FastMCP, tool: str) -> None:
    """A tool with no description cannot be chosen between by a model reading the list."""
    async with client(server) as connected:
        described = {t.name: t.description for t in await connected.list_tools()}

    assert described[tool], f"{tool} advertises no description"


async def _description(server: FastMCP, tool: str) -> str:
    async with client(server) as connected:
        described = {t.name: t.description for t in await connected.list_tools()}
    return " ".join((described[tool] or "").split())


async def test_trace_description_scopes_an_empty_answer_to_resolved_instances(server: FastMCP) -> None:
    """The reference-derived relations never advertise a definite none."""
    description = await _description(server, "trace")

    start = description.index("An empty answer of `references`")
    claim = description[start : description.index("are not seen", start)]
    assert "no resolved instance was recorded" in claim, claim
    for relation in ("references", "dependents", "importers", "tests"):
        assert f"`{relation}`" in claim, claim
    for definite in ("containers", "contains", "implementers", "implements"):
        assert f"`{definite}`" not in claim, claim
    assert "definite" not in claim, claim
    assert "complete" not in claim, claim


async def test_trace_description_states_what_the_implementation_relations_leave_out(server: FastMCP) -> None:
    """`implementers` and `implements` are never advertised as a definite none."""
    description = await _description(server, "trace")

    definite = description[: description.index("definite none")]
    definite = definite[definite.rindex("An empty answer") :]
    for relation in ("implementers", "implements"):
        assert f"`{relation}`" not in definite, definite
    assert "leave out implementations that macros generate" in description, description


async def test_impact_description_scopes_an_empty_answer_to_resolved_instances(server: FastMCP) -> None:
    description = await _description(server, "impact")

    assert "no resolved dependent was recorded" in description, description
    assert "definite" not in description, description
    assert "complete" not in description, description


async def test_instructions_name_binary_recovery_and_skill(server: FastMCP) -> None:
    """The instructions send a missing or mismatched binary to `install_c10r` and say the skill is served."""
    async with client(server, HANDSHAKE_ERA) as connected:
        instructions = connected.instructions

    recovery = next(line for line in instructions.splitlines() if Category.BINARY_MISSING in line)
    assert Category.SURFACE_MISMATCH in recovery, recovery
    assert "install_c10r" in recovery, recovery
    flattened = " ".join(instructions.split())
    assert "agent skill" in flattened, instructions
    assert "available from this server" in flattened, instructions
