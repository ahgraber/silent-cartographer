"""The tool schemas are held to the installed binary's own surface index.

The tools are hand-written, because a tool description is read by a model
choosing between tools while help text is read by a person who has already
chosen. This test recovers what generating them would have given for free: the
descriptions stay hand-written, but every factual claim in them is checked
against the binary rather than trusted.

It fails, rather than skips, when no binary is available. A skipped conformance
check reports as a pass, which is exactly the silent drift it exists to prevent.
"""

from __future__ import annotations

import asyncio
import json
import re
from typing import Any

from c10r_mcp.server import MIRRORED_COMMAND, MIRRORED_OPTION, WRAPPER_PARAMETERS
from conftest import run_c10r, serve
from fastmcp import Client, FastMCP
import pytest

STATED_DEFAULT = re.compile(r"Defaults to `([^`]+)` when omitted\.")


@pytest.fixture(scope="module")
def installed_surface(c10r_binary: str, tmp_path_factory: pytest.TempPathFactory) -> dict[str, Any]:
    """The installed binary's structural index, keyed by command name."""
    completed = run_c10r(c10r_binary, ["manifest"], tmp_path_factory.mktemp("manifest"))
    assert completed.returncode == 0, completed.stderr.decode(errors="replace")
    manifest = json.loads(completed.stdout)
    return {command["name"]: command for command in manifest["commands"]}


@pytest.fixture(scope="module")
def advertised_tools(c10r_binary: str, tmp_path_factory: pytest.TempPathFactory) -> dict[str, Any]:
    """Every tool's input schema, keyed by tool name, as a client would see it."""
    server: FastMCP = serve(c10r_binary, tmp_path_factory.mktemp("schemas"))

    async def listed() -> dict[str, Any]:
        async with Client(server) as connected:
            return {tool.name: tool.input_schema for tool in await connected.list_tools()}

    return asyncio.run(listed())


def options_of(command: dict[str, Any]) -> dict[str, dict[str, Any]]:
    """Every positional argument and flag the surface index reports for a command."""
    return {entry["name"]: entry for entry in [*command["args"], *command["flags"]]}


def mirrored_option(parameter: str) -> str:
    """The command option a tool parameter mirrors."""
    return MIRRORED_OPTION.get(parameter, parameter)


def enum_values(schema: dict[str, Any]) -> list[str]:
    """The enumerated values a parameter accepts, across the optional-union and list shapes."""
    if "enum" in schema:
        return list(schema["enum"])
    if "items" in schema:
        return enum_values(schema["items"])
    for arm in schema.get("anyOf", []):
        values = enum_values(arm)
        if values:
            return values
    return []


def parameters_of(schema: dict[str, Any]) -> dict[str, dict[str, Any]]:
    """The mirrored parameters of a tool, excluding the ones this server owns."""
    return {name: value for name, value in schema.get("properties", {}).items() if name not in WRAPPER_PARAMETERS}


@pytest.mark.parametrize("tool", sorted(MIRRORED_COMMAND))
def test_every_parameter_names_a_real_option(
    tool: str, advertised_tools: dict[str, Any], installed_surface: dict[str, Any]
) -> None:
    """No tool offers a parameter the installed binary has no option for."""
    command = MIRRORED_COMMAND[tool]
    assert command in installed_surface, f"`{command}` is not a command of the installed binary"
    reported = options_of(installed_surface[command])

    for parameter in parameters_of(advertised_tools[tool]):
        assert mirrored_option(parameter) in reported, (
            f"tool `{tool}` offers `{parameter}`, which `c10r {command}` does not accept; "
            f"it accepts {sorted(reported)}"
        )


NOT_EXPOSED: dict[tuple[str, str], frozenset[str]] = {}
"""Values a command accepts for a closed option that its tool deliberately omits, keyed by (tool, parameter).

Empty because every tool offers the whole set its command reports. An entry states the omission and why
next to the value, so a value dropped from a tool is a decision rather than drift.
"""


@pytest.mark.parametrize("tool", sorted(MIRRORED_COMMAND))
def test_every_enumerated_parameter_accepts_exactly_the_reported_set(
    tool: str, advertised_tools: dict[str, Any], installed_surface: dict[str, Any]
) -> None:
    """An enumerated parameter accepts every value its option reports, minus the stated exceptions, and no other."""
    command = MIRRORED_COMMAND[tool]
    reported = options_of(installed_surface[command])

    for parameter, schema in parameters_of(advertised_tools[tool]).items():
        accepted = set(enum_values(schema))
        if not accepted:
            continue
        valid = set(reported[mirrored_option(parameter)].get("values", []))
        assert valid, (
            f"tool `{tool}` types `{parameter}` as an enumeration, but `c10r {command}` reports no valid set for it"
        )
        expected = valid - NOT_EXPOSED.get((tool, parameter), frozenset())
        assert accepted <= expected, (
            f"tool `{tool}` accepts {sorted(accepted - expected)} for `{parameter}`, "
            f"which `c10r {command}` does not, or which the exception map omits"
        )
        assert accepted >= expected, (
            f"tool `{tool}` omits {sorted(expected - accepted)} for `{parameter}`, which `c10r {command}` accepts"
        )


@pytest.mark.parametrize("tool", sorted(MIRRORED_COMMAND))
def test_every_closed_option_is_typed_as_an_enumeration(
    tool: str, advertised_tools: dict[str, Any], installed_surface: dict[str, Any]
) -> None:
    """A parameter whose option takes a closed set of values advertises that set rather than a free string."""
    command = MIRRORED_COMMAND[tool]
    reported = options_of(installed_surface[command])

    for parameter, schema in parameters_of(advertised_tools[tool]).items():
        if reported[mirrored_option(parameter)].get("values") and not enum_values(schema):
            pytest.fail(
                f"tool `{tool}` takes `{parameter}` as a free value, but `c10r {command}` accepts a closed set"
            )


@pytest.mark.parametrize("tool", sorted(MIRRORED_COMMAND))
def test_every_stated_default_matches_the_reported_default(
    tool: str, advertised_tools: dict[str, Any], installed_surface: dict[str, Any]
) -> None:
    """A default a description states is the default the installed binary applies."""
    command = MIRRORED_COMMAND[tool]
    reported = options_of(installed_surface[command])

    for parameter, schema in parameters_of(advertised_tools[tool]).items():
        stated = STATED_DEFAULT.search(schema.get("description", ""))
        if stated is None:
            continue
        option = reported[mirrored_option(parameter)]
        assert stated.group(1) == option.get("default"), (
            f"tool `{tool}` states `{parameter}` defaults to {stated.group(1)!r}, but "
            f"`c10r {command}` reports {option.get('default')!r}"
        )


QUERY_TOOLS = sorted(tool for tool in MIRRORED_COMMAND if tool not in {"build", "install_hooks", "install_skill"})

NEVER_REQUIRED = frozenset({"db", "json", "color", "workspace"})
"""Options every command carries that no tool exposes.

The store location, the output mode and colour, and the workspace root are the server's own concern: the
workspace is the child's working directory, the output is always JSON, and the store follows from the root.
"""


def required_controls(command: dict[str, Any]) -> set[str]:
    """The tool parameters a query command's own surface obliges its tool to advertise.

    `position` is reported by every command but only means anything beside `at`, so a command with no
    `at` does not require it.
    """
    inverse = {option: parameter for parameter, option in MIRRORED_OPTION.items()}
    options = set(options_of(command)) - NEVER_REQUIRED
    if "at" not in options:
        options.discard("position")
    return {inverse.get(option, option) for option in options}


@pytest.mark.parametrize("tool", QUERY_TOOLS)
def test_every_option_of_a_query_command_is_still_advertised(
    tool: str, advertised_tools: dict[str, Any], installed_surface: dict[str, Any]
) -> None:
    """No subject, bounding, or projection option the command reports has quietly stopped being exposed.

    The other direction of the conformance check. Comparing advertised parameters against the surface
    index proves nothing about a parameter that has been *deleted*: it simply stops being iterated over.
    Deriving the required set from the index also catches an option the command gained that its tool
    never offered.
    """
    required = required_controls(installed_surface[MIRRORED_COMMAND[tool]])
    advertised = set(parameters_of(advertised_tools[tool]))

    assert required, f"`c10r {MIRRORED_COMMAND[tool]}` reports no options to require"
    assert not required - advertised, f"tool `{tool}` does not advertise {sorted(required - advertised)}"


def test_at_least_one_default_is_actually_stated(advertised_tools: dict[str, Any]) -> None:
    """The default check would pass vacuously if no description stated one."""
    stated = [
        (tool, parameter)
        for tool, schema in advertised_tools.items()
        for parameter, value in parameters_of(schema).items()
        if STATED_DEFAULT.search(value.get("description", ""))
    ]

    assert len(stated) >= 10, stated
