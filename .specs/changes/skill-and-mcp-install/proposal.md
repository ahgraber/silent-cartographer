# Proposal: skill-and-mcp-install

## Intent

An agent that has c10r available gets no guidance on when to use it unless it connects through MCP, and then only the short instructions the server sends at connect.
The MCP server refuses to start when `c10r` is missing or reports a different command-surface version, so a user who installs only `c10r-mcp` has no working server.

A Python build fails, or indexes against the wrong packages, when the project's environment has no pip, which is the default for an environment that uv creates.
scip-python lists the environment's packages with the first `pip3` or `pip` on `PATH`, so without pip in the environment it runs another interpreter's pip, and that pip's own configuration can stop the build.

This change ships an agent skill that teaches an agent how to use c10r, lets the MCP server install the matching `c10r` release after the user confirms, and has c10r give scip-python the environment's package list so a Python build does not run pip.
The documentation site and PyPI publishing are in `user-onboarding`, which is a todo list without specs.

## User Stories

### Story: agent-knows-when-to-use-c10r

As a developer whose coding agent has c10r available, I want the agent to load guidance on when and how to use c10r, so that the agent uses c10r in place of text search for the questions c10r answers.

> Ladders to the north-star measure of success: an agent trusts c10r enough to stop grepping.

### Story: install-with-a-package-manager

As a developer, I want to install c10r and its MCP server with a package manager I already use, so that I do not download, extract, and place a binary by hand.

> Ladders to the current horizon: c10r is delivered as an on-demand CLI plus MCP.

### Story: python-build-without-pip

As a developer whose Python project's environment has no pip, such as one created by `uv venv` or `uv sync`, I want my first build to succeed and to index against my project's own packages, so that I do not install pip or change my pip configuration before c10r works.

> Ladders to the current horizon: trustworthy exact navigation for Python.

## Scope

**In scope:**

- One agent skill file, `skills/c10r/SKILL.md`, in the Agent Skills format.
- `c10r skill`, which prints the skill.
- `c10r skill install`, which writes the skill folder to `.agents/skills/c10r/` at the Git repository root (the current directory outside a repository, or the home directory with `--global`), and links `.claude/skills/c10r` to it for Claude Code users.
  It asks whether to link when run at a terminal; flags answer the question ahead of time, and without a terminal or a flag it makes no link and names the flag.
- The MCP server serves the same skill as MCP resources.
- The MCP server starts when `c10r` is missing or reports a different command-surface version, and offers a lifecycle tool that installs the matching `c10r` release after the user confirms.
- The MCP install tools share the `install_` prefix: `install_c10r` (new), `install_skill` (new, runs `c10r skill install`), and `install_hooks` (renamed from `hooks_install`).
- The command-surface version and the MCP server's pin move from 16 to 17 for the new command.
- The README's MCP configuration launches the server as an installed tool (`uv tool install`), not with `uv run --project …/mcp`.
  `uv run` sets `$VIRTUAL_ENV` to the MCP package's own environment; `python-environment-choice` makes the server withhold it from `c10r`, and the installed launch does not set it at all.
- A scip-python build passes the resolved environment's package list to scip-python with its `--environment <json-file>` option, so scip-python does not run pip.
- The Rust CI job installs scip-python and ty-scip, and a test that would skip because an indexer is missing fails there instead, so the Python build tests run in CI.

**Out of scope:**

- Detecting which agents a host has, or selecting agents with a flag.
- Removing an installed skill.
- Other instruction formats, such as a block in `AGENTS.md`.

## Approach

The skill text lives once, at `skills/c10r/SKILL.md`.
The `c10r` binary compiles it in.
The `c10r-mcp` package carries a copy of the folder, made at build time, and serves it with FastMCP's `SkillProvider`.
FastMCP 4.1.4's `SkillProvider` reads a skill folder from disk and cannot take text from another process, so the server does not get the skill from the binary.

`c10r skill install` follows the convention that Redocly CLI and flypod use: it writes the same file into both folders, and running it again reports each file as created, updated, or unchanged.
`.agents/skills/` is read by Codex, Cursor, Copilot, Gemini CLI, OpenCode, and pi.
Claude Code reads only `.claude/skills/`.

`c10r-mcp` does not depend on the `c10r` package, so a host has one copy of `c10r` that both the user and the agent run.
`c10r-mcp` records, at build time, the `c10r` release whose command-surface version it was built against.
When the binary is missing or its surface version differs, the server still starts.
Each query tool then fails with a typed error that names `install_c10r`.
`install_c10r` takes the same acknowledgment and consent as `build` and `install_hooks`.
It runs `uv tool install` for the recorded release of the `silent-cartographer` PyPI package, then runs the startup check again against the installed binary.
The confirmation names the installed version, if any, and the version that replaces it.
The install is c10r's first network access, and it runs only after the user confirms.
When `uv` is missing or the client cannot be asked to confirm, the tool refuses and names the command that performs the install.
On a mismatch, the tool replaces the existing `c10r` only when `uv` manages it, which `uv tool list` shows.
A `c10r` installed another way would stay on the host next to the new one, and the user and the agent would run different versions against the same store.
In that case the tool refuses, names the existing binary's path, and states the two remedies: update `c10r` the way it was installed, or remove it and run the install tool again.

The install tool installs from PyPI, so this change depends on the PyPI publishing in `user-onboarding`.

The server's connect-time instructions keep their current content: when to prefer the tools over text search, what the index covers, and how to recover from each failure.
They gain one line that points to the skill, and a recovery line for a missing or mismatched `c10r`: call the install tool.
The skill covers workflows and names each command once, because every MCP query tool has the same name as its CLI command.
A test checks that every command the skill names exists in `c10r manifest`.

For a scip-python build, c10r writes the package list of the environment it resolved, with each package's name, version, and installed files, to a file in the format scip-python's `--environment` option reads.
The data comes from the environment's installed-package records, which c10r already reads to detect a changed environment.
scip-python labels the option experimental, so the file format can change in a scip-python release.
c10r does not pin the scip-python version; the user installs it with `npm`.
ty-scip does not use the file.

## Resolved Questions

- 2026-12-02 Where the skill lives: one copy in the repository, built into each package, because FastMCP's skill provider reads only from disk.
  Decided with the user.
- 2026-12-02 CLI skill commands: both `c10r skill` (print) and `c10r skill install` (write to `.agents/skills/` and `.claude/skills/`).
  Decided with the user.
- 2026-12-03 How the MCP server gets `c10r`: the packages stay separate, and the server offers to install the matching `c10r` release when the binary is missing or reports a different surface version.
  This changes the startup refusal in the `mcp-surface` requirement "The server refuses a surface it was not built against".
  Decided with the user.
- 2026-12-03 A mismatch install when `uv` does not manage the existing `c10r`: the tool refuses and names the remedies, so the host never holds two versions that share one store.
  Decided with the user.
- 2026-12-03 The skill and the MCP install tool are a separate change from the docs and publishing work.
  Decided with the user.
- 2026-12-10 The server's instructions and the skill: each keeps its own job, and the instructions point to the skill in one line.
  Decided with the user.
- 2026-12-12 How a scip-python build gets the environment's packages: c10r supplies the package list through scip-python's `--environment` option, in place of warning or refusing when the environment has no pip.
  Decided with the user.
- 2026-12-15 Install naming: the CLI keeps its noun-first commands (`c10r hooks install`, `c10r skill install`) and has no command that installs `c10r` itself; the MCP install tools are `install_c10r`, `install_hooks`, and `install_skill`, one tool each so that clients can allow or deny each by name.
  Decided with the user.
- 2026-12-15 Skill location: `.agents/skills/c10r/` at the Git repository root, with a `.claude/skills/c10r` link for Claude Code users; the command asks at a terminal, and link flags answer ahead of time.
  Decided with the user.
- 2026-12-15 A path the skill install would replace holds something else (`.agents/skills/c10r` that is not a folder, or `.claude/skills/c10r` that is not a link to the skill folder): the command leaves it unchanged, fails, explains the conflict, and tells the user to remove it and rerun.
  Decided with the user.
- 2026-12-15 The no-pip build scenario checks that the index records the workspace's call into the package, not that the call resolves to it, so the scenario does not state what each indexer can record.
  Decided with the user.
- 2026-12-15 The scenario about another interpreter's packages is removed, because its test could not fail; the scenario with a failing pip on `PATH` shows that the build consults no pip.
  Decided with the user.
- 2026-12-15 CI coverage for the Python indexers belongs to this change: the Rust CI job installs scip-python and ty-scip, and a missing indexer fails a test in CI instead of skipping it.
  Decided with the user.
