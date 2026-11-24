"""Every query tool's parameters reach its mirrored command.

Each tool assembles its own argument list, so a mistake in one is invisible from
the others. `impact` is the least like the rest — it is the only tool that emits
a `--` separator before paths, and the only one with a bare flag — so its shapes
are exercised separately.

Each case is compared against the same command run in a shell, which is the same
standard the passthrough tests hold the answer to: the tool is correct when it
produces what the command produces, not when it produces something plausible.
"""

from __future__ import annotations

import json
from pathlib import Path
import subprocess
from typing import TYPE_CHECKING

from c10r_mcp.errors import Category
from c10r_mcp.server import create_server
from conftest import FIXTURE_LIB_RS, build_index, call, init_git_repo, run_c10r, write_fixture_crate
import pytest

if TYPE_CHECKING:
    from fastmcp import FastMCP


def direct(c10r_binary: str, args: list[str], root: Path) -> dict:
    """The answer the command produces when run in a shell."""
    completed = run_c10r(c10r_binary, args, root)
    assert completed.returncode == 0, completed.stderr.decode(errors="replace")
    return json.loads(completed.stdout)


PAGED_ADDITIONS = """
pub fn caller_a() -> u64 {
    add_numbers(1, 2)
}

pub fn caller_b() -> u64 {
    add_numbers(3, 4)
}

pub mod bulk {
    pub fn item_1() -> u64 {
        1
    }

    pub fn item_2() -> u64 {
        2
    }

    pub fn item_3() -> u64 {
        3
    }
}
"""
"""Gives `add_numbers` three direct dependents and `bulk` three contained symbols, so a one-row page is cut short."""


@pytest.fixture(scope="module")
def paged_workspace(c10r_binary: str, tmp_path_factory: pytest.TempPathFactory) -> Path:
    """An indexed worktree with several rows per relation and a second commit editing `add_numbers`."""
    root = tmp_path_factory.mktemp("paged")
    write_fixture_crate(root)
    source = root / "src" / "lib.rs"
    source.write_text(source.read_text() + PAGED_ADDITIONS)
    init_git_repo(root)
    build_index(c10r_binary, root)
    source.write_text(source.read_text().replace("left + right", "right + left"))
    subprocess.run(  # noqa: S603
        [
            *["git", "-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid"],
            *["-c", "commit.gpgsign=false", "commit", "-q", "-am", "edit add_numbers"],
        ],
        cwd=root,
        check=True,
    )
    return root


QUERY_CASES = [
    pytest.param(
        "get",
        {"reference": "double_value", "detail": "signature"},
        ["get", "double_value", "--detail", "signature"],
        id="get",
    ),
    pytest.param(
        "trace",
        {"reference": "add_numbers", "relation": "references"},
        ["trace", "add_numbers", "--relation", "references"],
        id="trace",
    ),
    pytest.param(
        "find",
        {"fragment": "value", "limit": 5},
        ["find", "value", "--limit", "5"],
        id="find",
    ),
    pytest.param(
        "search",
        {"query": "adds two numbers together", "detail": "signature", "max_lines": 4, "limit": 3},
        ["search", "adds two numbers together", "--detail", "signature", "--max-lines", "4", "--limit", "3"],
        id="search",
    ),
    pytest.param(
        "similar",
        {"reference": "double_value", "detail": "location", "limit": 3},
        ["similar", "double_value", "--detail", "location", "--limit", "3"],
        id="similar",
    ),
    # Each case below sets a parameter to a value that changes the answer, so a tool that dropped it
    # would diverge from the command.
    pytest.param(
        "get",
        {"reference": "escaped_banner", "detail": "body", "max_lines": 1},
        ["get", "escaped_banner", "--detail", "body", "--max-lines", "1"],
        id="get-max-lines",
    ),
    pytest.param(
        "get",
        {"reference": "add_numbers", "detail": "body", "from_line": 2},
        ["get", "add_numbers", "--detail", "body", "--from", "2"],
        id="get-from-line",
    ),
    pytest.param(
        "get",
        {"reference": "shared_name", "limit": 1},
        ["get", "shared_name", "--limit", "1"],
        id="get-limit",
    ),
    pytest.param(
        "trace",
        {"reference": "add_numbers", "relation": "dependents", "depth": 2},
        ["trace", "add_numbers", "--relation", "dependents", "--depth", "2"],
        id="trace-depth",
    ),
    pytest.param(
        "trace",
        {"reference": "add_numbers", "relation": "dependents", "detail": "signature"},
        ["trace", "add_numbers", "--relation", "dependents", "--detail", "signature"],
        id="trace-detail",
    ),
    pytest.param(
        "trace",
        {"reference": "add_numbers", "relation": "dependents", "order": "unranked"},
        ["trace", "add_numbers", "--relation", "dependents", "--order", "unranked"],
        id="trace-order",
    ),
    pytest.param(
        "trace",
        {"reference": "add_numbers", "relation": "dependents", "detail": "body", "max_lines": 1},
        ["trace", "add_numbers", "--relation", "dependents", "--detail", "body", "--max-lines", "1"],
        id="trace-max-lines",
    ),
    pytest.param(
        "search",
        {"query": "adds two numbers together", "detail": "body", "max_lines": 1, "limit": 1},
        ["search", "adds two numbers together", "--detail", "body", "--max-lines", "1", "--limit", "1"],
        id="search-max-lines",
    ),
    pytest.param(
        "similar",
        {"reference": "double_value", "detail": "body", "max_lines": 1, "limit": 2},
        ["similar", "double_value", "--detail", "body", "--max-lines", "1", "--limit", "2"],
        id="similar-max-lines",
    ),
]


@pytest.mark.parametrize(("tool", "arguments", "command"), QUERY_CASES)
async def test_a_query_tool_answers_as_its_command_does(
    server: FastMCP,
    c10r_binary: str,
    indexed_workspace: Path,
    tool: str,
    arguments: dict,
    command: list[str],
) -> None:
    """The tool's assembled invocation produces the command's own answer."""
    result = await call(server, tool, arguments)

    assert not result.is_error, result.content
    assert result.structured_content == direct(c10r_binary, command, indexed_workspace)


IMPACT_CASES = [
    pytest.param({}, ["impact"], id="working-tree"),
    pytest.param({"depth": 0}, ["impact", "--depth", "0"], id="aggregate-only"),
    pytest.param({"order": "unranked"}, ["impact", "--order", "unranked"], id="unranked"),
    pytest.param({"staged": True}, ["impact", "--staged"], id="staged"),
    pytest.param({"paths": ["src/lib.rs"]}, ["impact", "--", "src/lib.rs"], id="narrowed-to-paths"),
]


@pytest.mark.parametrize(("arguments", "command"), IMPACT_CASES)
async def test_impact_answers_as_its_command_does(
    c10r_binary: str, stale_workspace: Path, arguments: dict, command: list[str]
) -> None:
    """Each of `impact`'s shapes reaches the command, separator and bare flag alike."""
    server = create_server(c10r_binary, stale_workspace)

    result = await call(server, "impact", arguments)

    assert not result.is_error, result.content
    assert result.structured_content == direct(c10r_binary, command, stale_workspace)


PAGED_CASES = [
    pytest.param("find", {"fragment": "item"}, ["find", "item"], id="find"),
    pytest.param(
        "trace",
        {"reference": "bulk", "relation": "contains"},
        ["trace", "bulk", "--relation", "contains"],
        id="trace",
    ),
    pytest.param(
        "search", {"query": "adds two numbers together"}, ["search", "adds two numbers together"], id="search"
    ),
    pytest.param("similar", {"reference": "double_value"}, ["similar", "double_value"], id="similar"),
    pytest.param("impact", {"revspec": "HEAD~1..HEAD"}, ["impact", "HEAD~1..HEAD"], id="impact-revspec"),
]


@pytest.mark.parametrize(("tool", "arguments", "command"), PAGED_CASES)
async def test_a_query_tool_pages_as_its_command_does(
    c10r_binary: str, paged_workspace: Path, tool: str, arguments: dict, command: list[str]
) -> None:
    """`limit` cuts the answer short, and `cursor` resumes it exactly as the command does."""
    server = create_server(c10r_binary, paged_workspace)

    first = await call(server, tool, {**arguments, "limit": 1})

    assert not first.is_error, first.content
    expected_first = direct(c10r_binary, [*command, "--limit", "1"], paged_workspace)
    assert first.structured_content == expected_first
    assert expected_first["page"]["truncated"] is True, expected_first["page"]
    cursor = expected_first["page"]["cursor"]

    second = await call(server, tool, {**arguments, "limit": 1, "cursor": cursor})

    assert not second.is_error, second.content
    assert second.structured_content == direct(
        c10r_binary, [*command, "--limit", "1", "--cursor", cursor], paged_workspace
    )
    assert second.structured_content["outcome"] != first.structured_content["outcome"]


async def test_the_staged_flag_changes_what_impact_seeds_from(c10r_binary: str, stale_workspace: Path) -> None:
    """A bare flag is not merely accepted; it selects a different seed.

    Comparing against the shell would pass even if the flag were dropped on both
    sides, so the answer's own account of what it seeded from is checked too.
    """
    server = create_server(c10r_binary, stale_workspace)

    working_tree = await call(server, "impact", {})
    staged = await call(server, "impact", {"staged": True})

    assert working_tree.structured_content["outcome"]["results"][0]["seed_mode"] == "working_tree"
    assert staged.structured_content["outcome"]["results"][0]["seed_mode"] == "staged"


INSIDE_SHARED_NAME = "        1\n"
"""A line inside the body of `alpha::shared_name`."""

BYTE_OFFSET = FIXTURE_LIB_RS.encode().index(INSIDE_SHARED_NAME.encode())
LINE_NUMBER = FIXTURE_LIB_RS[: FIXTURE_LIB_RS.index(INSIDE_SHARED_NAME)].count("\n") + 1


# Evidences the scenario "A byte-offset position reaches a position-taking tool": a tool that accepts a
# source position accepts it in every unit its command accepts. The two units name the same symbol with
# different numbers, so a tool that sent one unit for both would answer for the wrong position.
@pytest.mark.parametrize("tool", ["get", "similar", "clones"])
@pytest.mark.parametrize(
    ("position", "at"), [("byte", f"src/lib.rs:{BYTE_OFFSET}"), ("line", f"src/lib.rs:{LINE_NUMBER}")]
)
async def test_a_position_tool_reads_at_in_the_unit_it_is_given(
    server: FastMCP, c10r_binary: str, indexed_workspace: Path, tool: str, position: str, at: str
) -> None:
    result = await call(server, tool, {"at": at, "position": position})

    assert not result.is_error, result.content
    assert result.structured_content == direct(
        c10r_binary, [tool, "--at", at, "--position", position], indexed_workspace
    )


DASH_LED_POSITIONALS = [
    pytest.param("get", {}, "reference", id="get"),
    pytest.param("trace", {"relation": "references"}, "reference", id="trace"),
    pytest.param("find", {}, "fragment", id="find"),
    pytest.param("search", {}, "query", id="search"),
    pytest.param("similar", {}, "reference", id="similar"),
    pytest.param("clones", {}, "reference", id="clones"),
]


@pytest.mark.parametrize(("tool", "arguments", "positional"), DASH_LED_POSITIONALS)
async def test_a_dash_led_positional_value_is_not_read_as_an_option(
    server: FastMCP, indexed_workspace: Path, tmp_path: Path, tool: str, arguments: dict, positional: str
) -> None:
    """A value such as `--db=<path>` reaches the command as the positional value, never as an option the tool
    does not expose, so the answer still comes from the workspace's own index."""
    elsewhere = tmp_path / "elsewhere.db"

    result = await call(server, tool, {**arguments, positional: f"--db={elsewhere}"})

    assert result.structured_content is not None, result.content
    assert result.structured_content.get("provenance", {}).get("analyzer_name") is not None, result.structured_content
    assert not elsewhere.exists()


async def test_impact_refuses_a_revspec_that_starts_with_a_dash(c10r_binary: str, stale_workspace: Path) -> None:
    server = create_server(c10r_binary, stale_workspace)

    result = await call(server, "impact", {"revspec": "--staged"})

    assert result.is_error, result.content
    assert result.structured_content["category"] == Category.USAGE, result.structured_content
    assert result.structured_content["exit_code"] is None, (
        "the command accepts `--staged`, so only the tool refused it"
    )
