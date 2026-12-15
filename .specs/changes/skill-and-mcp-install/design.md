# Design: skill-and-mcp-install

## Context

- `c10r` and `c10r-mcp` ship as two PyPI packages: `silent-cartographer` (a maturin wheel holding the `c10r` binary) and `silent-cartographer-mcp`.
  `c10r-mcp` does not depend on `silent-cartographer`.
- `c10r-mcp` finds the binary in `mcp/src/c10r_mcp/binary.py`: `C10R_BINARY` first, then `PATH`.
  Its install hint names `cargo install --git`.
- `c10r-mcp` pins the command-surface version in `mcp/src/c10r_mcp/surface.py` (`SURFACE_VERSION = 16`), and refuses to start on a difference.
- `c10r-mcp` is built with `uv_build`, which packages only the files under `mcp/src/c10r_mcp/`.
- FastMCP 4.1.4 serves a skill with `SkillProvider`, which reads a skill folder from disk.
- The MCP lifecycle tools (`build`, `hooks_install`) share one gate, `gated()` in `server.py`: the acknowledgment check, then the elicitation question, then the run.
- The CLI asks confirmation questions through `ask_confirmation` in `src/commands.rs`, under the requirement "Non-interactive operation".
- `src/git.rs` runs Git metadata commands for the hooks command.
- scip-python 0.6.6 lists packages by running the first `pip3` or `pip` on `PATH` (`pip3 list --format=json`), then a `python3` script that reads `importlib.metadata`.
  Given `--environment <file>`, it reads a JSON array of `{name, version, files}` from the file instead and runs neither.
  `files` holds the paths from each distribution's `RECORD`, relative to site-packages, keeping only `.py` and `.pyi` files and dropping paths that start with `..` or contain `__pycache__`.
- c10r already reads each environment's `site-packages/*.dist-info` folder names for the installed-package fingerprint (`src/semantic/python_adapter.rs`).

## Decisions

### Decision: One skill folder in the repository

**Chosen:** The skill lives at `skills/c10r/`, with `SKILL.md` and `references/environments.md`.
The `c10r` binary embeds each file with `include_str!`, listed in one table of relative paths and contents.
`c10r-mcp` carries a committed copy at `mcp/src/c10r_mcp/skill/`, which `SkillProvider` serves.
A test in each package compares its copy with `skills/c10r/` byte for byte, and a `just` recipe refreshes the MCP copy.

**Rationale:** `uv_build` cannot package files outside `mcp/src/c10r_mcp/`, so the MCP package needs its own copy.
A committed copy with an equality test is simpler than a build-time copy step, and a drift fails CI before a release.

**Alternatives considered:**

- A symbolic link from the MCP package to `skills/c10r/`: whether `uv_build` follows links into a wheel is not documented, and a link that becomes a missing file in the wheel fails only at run time.
- The MCP server asks the binary for the skill: the server must serve the skill when no binary is installed.

### Decision: Environment guidance in a reference file

**Chosen:** `SKILL.md` holds the workflows and a short pointer, and `references/environments.md` holds the Python environment guidance the requirement "Agent skill content" names: the order of sources, the activated environment being last, when `--environment` is needed, what a changed-environment staleness reason means, and reading the environment in use from the build answer or `c10r status`.
The file has one section per language that has an environment input; Python is the only one now.

**Rationale:** An agent loads `SKILL.md` on every use and the environment guidance only for Python setup questions.
Splitting by language into several files waits until a second language has an environment input.

**Alternatives considered:**

- All guidance in `SKILL.md`: it adds Python setup text to every load.
- One reference file per language now: Rust has no environment input, so its file would be empty.

### Decision: `c10r skill` prints only `SKILL.md`

**Chosen:** `c10r skill` prints `SKILL.md`.
`SKILL.md` names `c10r skill install` as the way to get the reference files.

**Rationale:** The output stays byte-identical to one file, so an agent or a test can compare it.
An agent that reads the skill from standard output gets the workflows; the environment guidance needs the installed folder or the MCP resources.

**Alternatives considered:**

- Print every file, with a path line before each: the output matches no single file, and the requirement "Agent skill output" loses its byte-identity check.

### Decision: Skill installation writes one folder and one link

**Chosen:** `c10r skill install` finds the Git repository root with `git rev-parse --show-toplevel` through `src/git.rs`, and uses the current directory when the command fails because the directory is in no repository.
`--global` uses the home directory.
For each file in the embedded table, the command compares the existing file with the embedded content and writes only on a difference.
It does not delete other files in `.agents/skills/c10r/`.
The Claude Code link is the relative path `../../.agents/skills/c10r`, so it still resolves after the repository moves.
`--claude` creates the link and `--no-claude` does not; without either, `ask_confirmation` asks, and a headless run makes no link and names `--claude` in the report.
The conflict checks run before any write to a path: `.agents/skills/c10r` must be absent or a folder, and `.claude/skills/c10r` must be absent or a link that resolves to the skill folder.

**Rationale:** A relative link works for a cloned repository and for `--global`.
Comparing before writing gives the unchanged report and leaves file times alone.

**Alternatives considered:**

- An absolute link: it breaks when the repository moves or is cloned.
- Deleting files in the skill folder that the build does not carry: the command would delete files a user added; a file that a later release drops stays until the user removes it.

### Decision: The MCP server starts without a verified binary

**Chosen:** `binary.locate_binary` and the surface check return a binary state (verified path, missing, or other surface version) instead of raising.
The server registers every tool in every state.
Each tool other than `install_c10r` checks the state first and raises a typed error with a new category: `binary_missing` or `surface_mismatch`.
These categories are added to `Category` in `errors.py`; neither maps to a `c10r` exit code.
The lifecycle tools check the state before `gated()` runs, so no confirmation is asked.
The state is held in one object that `install_c10r` replaces after a successful install, and every tool reads the binary path from it.

**Rationale:** A server that does not start gives a user who installed only `c10r-mcp` no path forward.
One shared state object makes "the most recent successful check" one value.

**Alternatives considered:**

- Register only `install_c10r` until a check succeeds: MCP clients cache the tool list, and many do not act on a list-changed notification, so the tools could stay hidden after the install.

### Decision: `install_c10r` runs `uv tool install` for a recorded release

**Chosen:** `surface.py` records `C10R_RELEASE`, the `silent-cartographer` version whose surface the server pins.
A test reads `Cargo.toml` and checks that `C10R_RELEASE` equals the crate version, so a release from one commit pins a matching pair.
The tool runs `uv tool install silent-cartographer==<C10R_RELEASE>`, then locates the binary in `uv tool dir --bin` rather than on the server's `PATH`, because a new uv bin folder can be missing from the `PATH` the server started with.
A found binary is uv-managed when its resolved path is inside `uv tool dir --bin`; any other found binary, or one named by `C10R_BINARY`, is refused.
For a uv-managed binary at another version, the same `uv tool install` command replaces it.
The tool goes through `gated()` with a cost text that names the download and both versions.

**Rationale:** `uv tool install` puts `c10r` in one known place and can replace it, so the server can check what it installed.
The release pin keeps the installed binary at the server's surface version.

**Alternatives considered:**

- Install the latest release: it can carry a different surface version than the server.
- Depend on `silent-cartographer` from `c10r-mcp`: a host can then hold two `c10r` binaries, one in the MCP tool environment and one the user installed.

### Decision: The install tools share the `install_` prefix

**Chosen:** The MCP tools are `install_c10r`, `install_hooks`, and `install_skill`; `hooks_install` is renamed.
`install_skill` runs `c10r skill install` with `--claude` or `--no-claude` from its `claude` parameter and `--global` from its `global` parameter, through `gated()`.
The server instructions name the new tool names.
The CLI keeps `c10r hooks install` and adds `c10r skill install`.

**Rationale:** Decided with the user on 2026-12-15: one tool per install, so a client can allow or deny each by name.
The surface version moves to 17 in this change, and `c10r-mcp` releases with `c10r`, so the rename costs nothing extra now.

**Alternatives considered:**

- One `install(target)` tool: a client cannot allow one target and gate another, and options that apply to one target appear for all.

### Decision: c10r supplies scip-python's package list

**Chosen:** Before a scip-python build, c10r writes the package list of the resolved environment to a JSON file in a temporary folder and passes it with `--environment <file>`.
For each `*.dist-info` folder in the environment's site-packages, the entry takes `Name` and `Version` from `METADATA` and `files` from the first column of `RECORD`, filtered as scip-python's own script filters them.
A `.dist-info` folder without a readable `METADATA` is skipped.
ty-scip receives no file.

**Rationale:** c10r already resolves the environment and reads its site-packages, so the list comes from the environment c10r chose.
scip-python then runs no `pip` or `python3` from `PATH`, so neither pip's presence nor pip's configuration can change the build.

**Alternatives considered:**

- Install pip into the environment: it changes the user's environment.
- Refuse a build when the environment has no pip: environments that uv creates have no pip by default, so most uv users would be refused.
- Run the environment's own `python` with scip-python's script: it reproduces the file c10r writes, through one more process.

## Architecture

```text
skills/c10r/ ──include_str!──► c10r binary
  SKILL.md                       ├─ c10r skill            → SKILL.md on stdout
  references/environments.md     └─ c10r skill install    → <root>/.agents/skills/c10r/
        │                                                    <root>/.claude/skills/c10r → ../../.agents/skills/c10r
        │ committed copy + equality test
        ▼
mcp/src/c10r_mcp/skill/ ──SkillProvider──► MCP resources

c10r-mcp startup
  locate binary (C10R_BINARY, PATH) ─► surface check ─► BinaryState {verified | missing | mismatch}
                                                              │
  query tools, build, install_hooks, install_skill ──reads────┘  (typed error unless verified)
  install_c10r ─► refuse if non-uv binary or C10R_BINARY ─► gated() ─► uv tool install silent-cartographer==C10R_RELEASE
                ─► locate in `uv tool dir --bin` ─► surface check ─► replace BinaryState

scip-python build
  resolve environment ─► read site-packages/*.dist-info (METADATA, RECORD) ─► env.json
                      ─► scip-python index --environment env.json
```

## Risks

- **scip-python changes or drops the experimental `--environment` format**: c10r does not pin scip-python.
  An integration test runs the installed scip-python against an environment without pip, so a format change fails CI.
  The build already records scip-python's version as the analyzer version, so a user report names it.
- **Legacy `*.egg-info` installs are left out of the list**: scip-python's `importlib.metadata` path includes them, so the index can lose references into such a package.
  They are rare in environments that uv or current pip create; the design adds them if a user reports one.
- **The uv tool bin folder is not on the user's `PATH`**: the server finds the installed binary through `uv tool dir --bin`, so the server works.
  The user's own shell may not find `c10r`; the install report names the bin folder and `uv tool update-shell`.
- **A client does not show MCP resources to the agent**: the skill then reaches the agent only through `c10r skill install` or `install_skill`.
  The server instructions name the skill, so the agent can ask for it.
