# Design: python-environment-choice

## Context

`resolve_environment` in `src/semantic/python_adapter.rs` picks the interpreter environment from `--environment`, `$VIRTUAL_ENV`, `.venv`, and `venv`, in that order.
Three callers in `src/commands.rs` use it: the build, the build's currency check, and the freshness judgment that queries and `status` share.
Queries and `status` pass no option, and read `$VIRTUAL_ENV` from the caller's shell.

Freshness compares the recorded `EnvironmentFacts` (path, interpreter version, package fingerprint) with the facts of the environment in effect (`stale_reasons_of` in `src/graph/store.rs`).
The baseline requirement "Staleness reflects underlying change" defines staleness against "the one in effect" without saying how that environment is found.
This change defines it through the resolution rule, so the baseline text stays as it is.

The refresh command a stale answer carries already names `--environment` with the environment in effect (`refresh_command` in `src/commands.rs`).
Under the new rule, that value is what the rule resolves, so running the command reproduces it.

Both indexers obey their own project configuration over the environment c10r passes them.
An empirical test on 2026-12-05 showed this with scip-python 0.6.6 and `[tool.pyright]`, and with ty-scip 0.1.0 and `[tool.ty.environment]`.
Pyright's documentation states that `pyrightconfig.json` takes precedence over `[tool.pyright]`, that relative paths are relative to the configuration file, and that an environment is named by `venvPath` together with `venv`.
ty's documentation states that `ty.toml` takes precedence over `[tool.ty]`, that `python` names an interpreter, a virtual environment directory, or a `sys.prefix` directory, and that ty searches the current directory and then each parent for its configuration.

The MCP server runs `c10r` through `run` in `mcp/src/c10r_mcp/binary.py`, which passes the server's whole environment.

## Decisions

### Decision: Select the indexer before resolving the environment

**Chosen:** The build selects the Python indexer first, then resolves the environment with that indexer's declaration reader.
Queries and `status` take the indexer from the recorded analyzer name.

**Rationale:** The first source of the rule depends on which indexer runs.
Today the build resolves the environment before it selects the indexer.

**Alternatives considered:**

- Read both indexers' declarations whatever the indexer: a declaration the running indexer ignores would then choose the environment, which reintroduces a recorded environment that differs from the one the index used.

### Decision: Read declarations exactly as each indexer reads them

**Chosen:** For scip-python, read `pyrightconfig.json` in the workspace root if it exists, else `[tool.pyright]` in the workspace root's `pyproject.toml`.
A declaration exists when both `venvPath` and `venv` are set; the environment is `venvPath/venv`, with a relative `venvPath` taken from the configuration file's directory.
For ty-scip, search the workspace root and then each parent directory for the nearest `ty.toml`, or `pyproject.toml` with a `[tool.ty]` table; in that file, read `environment.python` (`[environment]` in `ty.toml`, `[tool.ty.environment]` in `pyproject.toml`), relative to the file's directory.
When `python` names an interpreter file, the environment is the directory two levels above it (`<env>/bin/python` gives `<env>`), without resolving the interpreter's symbolic link.

**Rationale:** A reader that disagrees with the indexer recreates the defect this change removes.
Each rule follows the indexer's documentation, and task group 1 confirms the cases the documentation leaves open against the real indexers before the parser is written.

**Alternatives considered:**

- Refuse whenever a declaration exists and differs from the resolved environment: correct, but it makes the user restate in a flag what the project already states.

OPEN QUESTION: whether scip-python 0.6.6 searches parent directories for `pyrightconfig.json` or `pyproject.toml`, and whether it honors `venv` without `venvPath`.
Task 1.1 answers both; the reader follows the observed behavior, and this section records the result.

### Decision: Rule order

**Chosen:** Declaration, then `--environment`, then `.venv`, then `venv`, then the recorded environment while it is a directory, then `$VIRTUAL_ENV`.
An option that names an environment other than the declared one is refused.

**Rationale:** The declaration is first because the indexer obeys it whatever c10r passes.
The workspace directories rank above the recorded environment, so a one-time `--environment` in a workspace with its own environment does not persist past the next rebuild.
The recorded environment ranks above `$VIRTUAL_ENV`, so an MCP rebuild or a refresh hook in a workspace without its own environment keeps the environment a terminal build chose.
`$VIRTUAL_ENV` is last because an activated environment says nothing about which workspace it belongs to.
`uv` makes the same choice for its own project environments.

**Alternatives considered:**

- Recorded environment above `.venv`: a mistaken `--environment` would persist through every rebuild, which is the 2026-12-02 failure in another form.
- `$VIRTUAL_ENV` above `.venv`, as today: it reproduces the 2026-12-02 failure, and the refresh hooks switch an index to the committer's environment.

### Decision: Machine-answer shape

**Chosen:** The `build` answer carries `environment_inputs`, a list of objects with `name`, `value`, and `source`.
The Python backend contributes one entry, `name` = `interpreter_environment`, with `source` one of `project_declaration`, `option`, `workspace_directory`, `previous_build`, `activated_environment`.
The `status` answer carries `environment_inputs` with `name` and `value` only.
The Rust backend contributes no entry, so both lists are empty for a Rust index.
The human answers print one line per entry: `environment: <path> (<source in words>)` for `build`, and `environment: <path>` for `status`.

**Rationale:** A list keyed by input name is the backend-neutral form the requirement states, and a later backend adds entries without a new field.
`status` has no source to report, because the store does not record it.

**Alternatives considered:**

- A single `environment` object: it would need a new field for a second backend's input.

### Decision: Parse declarations with `toml` and a JSON-with-comments reader

**Chosen:** Add the `toml` crate for `pyproject.toml` and `ty.toml`, and `jsonc-parser` with its `serde` feature for `pyrightconfig.json`, which pyright accepts with comments and trailing commas.
A configuration file that cannot be parsed refuses the build with a typed setup error naming the file.

**Rationale:** A hand-written reader for either format would disagree with the indexers on valid inputs.
A file that does not parse is refused, not skipped, because the indexer may still read it.

**Alternatives considered:**

- Skip unparseable files: c10r would resolve one environment while the indexer, which may accept the file, resolves another.

### Decision: The MCP server removes `VIRTUAL_ENV` and leaves `PATH` alone

**Chosen:** `run` passes an environment copy without `VIRTUAL_ENV` to every `c10r` subprocess.

**Rationale:** A server shared by several workspaces cannot tell which workspace an inherited activated environment belongs to, and under `uv run` the user's activated environment is already replaced by the server's own.
`PATH` needs no change: c10r puts the resolved environment's `bin/` first for the indexer, and the empirical test resolved the right environment with another environment's `bin/` first on `PATH`.

**Alternatives considered:**

- Remove it only when it names the server's own environment: a client's inherited environment then applies to every workspace a global server serves, and `uv run --with` sets a temporary path that this check misses.
- An `environment` parameter on the MCP tools: a value given to a build only is unknown to later queries.

## Architecture

```text
build (CLI, hook, MCP)            query / status
        |                                |
select indexer                 indexer from recorded analyzer
        |                                |
        +---------> resolve_environment(indexer, option?, recorded, $VIRTUAL_ENV)
                      1 declaration reader (pyright | ty)
                      2 option (build only; conflict with 1 refuses)
                      3 .venv, venv
                      4 recorded environment, if a directory
                      5 $VIRTUAL_ENV
                                 |
                     (path, source) ------> BuildOutcome.environment_inputs
                                 |
                      environment_facts(path) --> record (build) | compare (freshness)

MCP server: run() --(environment without VIRTUAL_ENV)--> c10r
```

## Risks

- **A declaration the reader misreads**: the recorded environment again differs from the one the index used.
  Mitigation: task group 1 pins each reader rule against the real indexers, and the integration tests drive real configuration files.
- **ty's parent-directory search reaches outside the workspace**: a monorepo's top-level `pyproject.toml` can choose the environment for a nested workspace.
  This matches what ty does, so the recorded environment stays correct; `build` names it, so the choice is visible.
- **A declared `sys.prefix` directory such as `/usr`**: `environment_facts` may not find a `site-packages` directory and refuses as an unresolvable environment.
  The refusal names the declaration, so the user can see the cause.
- **A workspace without its own environment, first built through MCP**: no source names an environment, so the build refuses, and the refusal's remedies (`--environment`, a declaration, a `.venv`) need a terminal or a file edit.
  This is preferred to indexing against the server's environment.
