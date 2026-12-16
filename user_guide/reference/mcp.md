---
title: MCP reference
---

`c10r` is a CLI (command-line interface) tool.
The `silent-cartographer-mcp` package provides the `c10r-mcp` command, which makes the `c10r` CLI available to local AI agents through MCP (Model Context Protocol), over stdio.
See [agent setup](../tutorials/first-agent.md) for installation.

## Settings

| Setting            | Effect                                           |
| ------------------ | ------------------------------------------------ |
| `--workspace PATH` | Default project directory.                       |
| `C10R_WORKSPACE`   | Default directory when `--workspace` is omitted. |
| `C10R_BINARY`      | Executable path; otherwise search `PATH`.        |

Without a workspace setting, the server uses its launch directory.
Every tool accepts optional `root: string` to select another project for that call.

## Query tools

All query tools accept `limit: integer` (default 25, 0 for unbounded) and `cursor: string` for the next result page.
Unset options use the CLI defaults.

| Tool      | Required input                                            | Optional input                                                                 | Returns                                             |
| --------- | --------------------------------------------------------- | ------------------------------------------------------------------------------ | --------------------------------------------------- |
| `find`    | `fragment: string`                                        | Shared parameters.                                                             | Matching names.                                     |
| `get`     | `reference` or `at`                                       | `position`, `detail`, `max_lines`, `from_line`.                                | A definition or ambiguity candidates.               |
| `trace`   | `reference: string`, `relation`                           | `depth`, `order`, `detail`, `max_lines`.                                       | Related code.                                       |
| `search`  | `query: string`                                           | `detail`, `max_lines`.                                                         | Estimated matches for a description.                |
| `similar` | `reference`, `at`, or `subjects`; none for `mutual` mode. | `position`, `mutual`, `exclude`, `detail`, `max_lines`.                        | Similar code or mutual pairs.                       |
| `clones`  | None.                                                     | `reference` or `at`, `position`.                                               | Clone groups, or copies and fragments of a subject. |
| `impact`  | None.                                                     | `revspec: string`, `staged: boolean`, `paths: list[string]`, `depth`, `order`. | Code a Git diff could affect.                       |

| Parameter                | Values or default                                                                                                                         |
| ------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------- |
| `reference: string`      | Short name, qualified name, or full identity.                                                                                             |
| `at: string`             | `path:line[:column]`, or `path:byte_offset` under byte positions; use instead of `reference`.                                             |
| `position`               | `line` (default) or `byte`.                                                                                                               |
| `detail`                 | `location`, `signature`, `interface`, `body`; `get` defaults to `location`, `search` and `similar` to `signature`, `trace` to no content. |
| `max_lines: integer`     | 100 for `get`, 10 for other content-bearing queries; 0 for unbounded.                                                                     |
| `from_line: integer`     | First line within returned symbol content; default 1.                                                                                     |
| `depth: integer`         | Default 1; 0 gives counts only.                                                                                                           |
| `order`                  | `ranked` (default) or `unranked`.                                                                                                         |
| `relation`               | `containers`, `contains`, `references`, `dependents`, `importers`, `implementers`, `implements`, `tests`.                                 |
| `subjects: list[string]` | Non-blank, single-line references for a batch.                                                                                            |
| `mutual: boolean`        | Find pairs that are each the other's first result; default false.                                                                         |
| `exclude: list[string]`  | Any of `uses_subject`, `used_by_subject`, `tests_subject`, `type_family`.                                                                 |

For `trace`, `depth` and `order` apply only to `dependents`.

- `subjects` cannot combine with `reference`, `at`, `cursor`, or `mutual`.
- `mutual` cannot combine with `reference`, `at`, or `subjects`.
- `impact` defaults to the working-tree diff against `HEAD`; `staged` and `revspec` cannot combine.

See the [command reference](../../docs/commands/common.md) for positions and result controls.

For example, an agent that calls `find` with `{"fragment": "url_for"}` receives the same answer as `c10r find url_for --json` in a terminal.

## Tools that change files

Four tools write files.
`build` writes the index, `install_hooks` adds Git hooks to the repository, `install_skill` writes the c10r skill into the repository, and `install_c10r` installs `c10r` itself.
An agent can call any tool on its own, so these tools run only after two separate approvals:

1. The agent must send `acknowledge: true`.
   This keeps an agent from running the tool by accident, for example while it tries out the available tools.
2. Your app must ask you to approve the call, and you must accept.
   This approval comes from you, so the agent cannot give it.

If your app cannot ask you, the server refuses the call and names the terminal command that does the same job.

| Tool            | Parameters                                  | Effect                                                                     |
| --------------- | ------------------------------------------- | -------------------------------------------------------------------------- |
| `build`         | `root`, `acknowledge`, `language`, `force`. | Build or update the index, like `c10r build`.                              |
| `install_hooks` | `root`, `acknowledge`.                      | Install the hooks that keep the index current, like `c10r hooks install`.  |
| `install_skill` | `root`, `acknowledge`, `claude`, `global`.  | Install the c10r skill, like `c10r skill install`.                         |
| `install_c10r`  | `acknowledge`.                              | Install the `c10r` release this server works with, with `uv tool install`. |

| Parameter              | Values or default                                                                                                                           |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `acknowledge: boolean` | Default false; the tool refuses until it is true.                                                                                           |
| `claude: boolean`      | True links the skill into `.claude/skills/` for Claude Code, like `--claude`; false does not. Unset adds no link.                           |
| `global: boolean`      | Default false. True installs the skill under your home directory, like `--global`.                                                          |
| `language`             | `rust` or `python`. Without it, the project's `Cargo.toml` or `pyproject.toml` selects the language; a project with both files requires it. |
| `force: boolean`       | Default false. True builds a new index from scratch, like `c10r build --force`.                                                             |

`install_c10r` installs nothing when `c10r` already matches the server.
It refuses, before it asks you, when `C10R_BINARY` names a binary, or when the `c10r` it found was not installed by `uv tool install`, because a second install would leave the server running the first one.
The refusal names the binary and says how to update or remove it.

::: {.callout-note}
The server always uses the project's default index file, `.c10r/index.db`.
To use another index file, or a build option these tools do not offer, run the command in a terminal.
The server's `--workspace` takes a project directory.
The CLI's `--workspace` option is different: it sets the project name at the start of each identity.
:::

## Errors

Successful calls return the CLI's structured answer unchanged.
An empty answer is not an error.

| Exit code | Error category       |
| --------- | -------------------- |
| 1         | `general`            |
| 2         | `usage`              |
| 3         | `absent_index`       |
| 4         | `incompatible_store` |
| 5         | `indexer_or_setup`   |
| 6         | `unrecognized_store` |

Errors include the category, exit code, and original diagnostic.
Invalid tool arguments return `usage` with no exit code, because the command never runs.
Two more categories have no exit code, because no command runs: `binary_missing` when the server cannot find or run `c10r`, and `surface_mismatch` when `c10r` is a release with different commands.
For both, call `install_c10r`.

## Skill

The server provides the c10r skill as MCP resources, `skill://c10r/SKILL.md` and `skill://c10r/references/environments.md`, whether or not `c10r` is installed.
The files are the same as those `c10r skill install` writes.
See [Troubleshooting](../how-to/troubleshooting.md) for recovery.
