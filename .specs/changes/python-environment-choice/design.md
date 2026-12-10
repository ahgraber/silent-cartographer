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

**Chosen:** For scip-python, search the workspace root and then each parent directory for the nearest `pyrightconfig.json`.
If no directory has one, search the same directories for the nearest `pyproject.toml`, and read its `[tool.pyright]` table.
The file found is the only file read: a nearer file without environment keys hides a farther file that has them.
A declaration exists when both `venvPath` and `venv` are set; the environment is `venvPath/venv`, with a relative `venvPath` taken from the configuration file's directory.
For ty-scip, search the workspace root and then each parent directory for the nearest directory that has a `ty.toml`, or a `pyproject.toml` with a `[tool.ty]` table; when it has both, `ty.toml` is the file found.
In that file, read `environment.python` (`[environment]` in `ty.toml`, `[tool.ty.environment]` in `pyproject.toml`), relative to the file's directory.
When `python` names an interpreter file, the environment is the directory two levels above it (`<env>/bin/python` gives `<env>`), without resolving the interpreter's symbolic link.

**Rationale:** A reader that disagrees with the indexer recreates the defect this change removes.
Each rule follows the indexer's documentation, and task group 1 confirms the cases the documentation leaves open against the real indexers before the parser is written.

**Alternatives considered:**

- Refuse whenever a declaration exists and differs from the resolved environment: correct, but it makes the user restate in a flag what the project already states.

**Observed behavior (2026-12-06):** Each case ran the indexer from the workspace root with `VIRTUAL_ENV` and `PATH` set to a third environment, as c10r runs it.
Each environment held a package of the same name that defines a function only that environment has, so the reference the indexer resolved identifies the environment.

scip-python 0.6.6:

| Case                                                                                                 | Resolved environment                             |
| ---------------------------------------------------------------------------------------------------- | ------------------------------------------------ |
| `pyrightconfig.json` with `venvPath` and `venv`                                                      | declared                                         |
| `[tool.pyright]` with `venvPath` and `venv`                                                          | declared                                         |
| both files in the workspace root, naming different environments                                      | the `pyrightconfig.json` one                     |
| `pyrightconfig.json` without environment keys, and `[tool.pyright]` with them, in the workspace root | passed                                           |
| `venv` without `venvPath`, in either file, including a `venv` directory in the workspace root        | passed                                           |
| `venvPath` without `venv`                                                                            | passed                                           |
| `[tool.pyright]` in the parent directory only                                                        | declared, with `venvPath` relative to the parent |
| `pyrightconfig.json` in the parent directory only                                                    | declared                                         |
| `pyrightconfig.json` two directories up                                                              | declared                                         |
| parent `[tool.pyright]` with the keys, workspace `pyproject.toml` without a `[tool.pyright]` table   | passed                                           |
| parent `[tool.pyright]` with the keys, workspace `[tool.pyright]` without them                       | passed                                           |
| parent `pyrightconfig.json`, workspace `pyproject.toml` with or without `[tool.pyright]`             | declared                                         |
| `pyrightconfig.json` with comments and a trailing comma                                              | declared                                         |
| absolute `venvPath`                                                                                  | declared                                         |
| declared environment does not exist                                                                  | passed, with no error                            |
| `pyrightconfig.json` that does not parse                                                             | none: no import resolved                         |
| `pyproject.toml` that does not parse                                                                 | passed                                           |

ty-scip 0.1.0:

| Case                                                                                               | Resolved environment                      |
| -------------------------------------------------------------------------------------------------- | ----------------------------------------- |
| `ty.toml` naming an environment directory, relative                                                | declared                                  |
| `ty.toml` naming `<env>/bin/python`, a symbolic link to an interpreter outside the environment     | declared                                  |
| `[tool.ty.environment]` naming a directory or an interpreter                                       | declared                                  |
| both files in the workspace root, naming different environments                                    | the `ty.toml` one                         |
| `ty.toml` without `environment.python`, and `[tool.ty.environment]` with it, in the workspace root | passed                                    |
| `ty.toml` or `[tool.ty.environment]` in the parent directory only                                  | declared, relative to the parent          |
| parent declaration, workspace `pyproject.toml` without a `[tool.ty]` table                         | declared                                  |
| parent declaration, workspace `pyproject.toml` with a `[tool.ty]` table and no environment         | passed                                    |
| a user-level `ty.toml` under `$XDG_CONFIG_HOME/ty/`, and no project declaration (2026-12-07)       | passed                                    |
| `python` naming a system interpreter, `/usr/bin/python3` or a Nix store interpreter (2026-12-07)   | the indexer fails: no site-packages found |
| absolute path                                                                                      | declared                                  |
| declared path does not exist                                                                       | the indexer fails, naming the declaration |
| `ty.toml` that does not parse                                                                      | the indexer fails, naming the file        |
| `pyproject.toml` that does not parse, in the parent directory of a workspace without configuration | the indexer fails, naming the file        |
| the same, behind a workspace `pyproject.toml` without a `[tool.ty]` table                          | the indexer fails, naming the file        |

scip-python 0.6.6 passes the environment it is given when the parent directory's `pyproject.toml` does not parse.

The readers follow these results.
c10r refuses a declared path that is not a directory for both indexers, although scip-python ignores it, because the user stated an environment that cannot be used.
c10r refuses a file that does not parse for both indexers and both file names.
For a `pyproject.toml` that scip-python ignores, this refusal is stricter than the indexer; it avoids a second rule for which unparseable files the upward search skips.

### Decision: Expand `~` and environment variables in declared paths for both indexers

**Chosen:** Both readers expand a declared path as ty-scip expands `environment.python`: a leading `~`, alone or before `/`, is `$HOME`, and each `$NAME` or `${NAME}` is the value of that variable.
Other text is kept as written, including `~user`, a `~` after the start, `${NAME:-default}`, an unclosed `${`, and a trailing `$`.
A variable that is not set refuses the build, naming the variable and the configuration file.

**Rationale:** The same configuration text then names the same environment for either indexer.
ty-scip expands these forms itself.
scip-python does not, so the literal path does not exist, and scip-python uses the environment c10r passes, which is the expanded path.
Both indexers therefore index against the environment c10r records.
A variable that is not set is refused, because ty-scip fails on it and scip-python would use whatever other environment c10r resolved.

**Alternatives considered:**

- Expand for neither indexer: consistent, but c10r would refuse a `ty.toml` that ty-scip and ty itself accept.
- Expand only for ty-scip: matches each indexer exactly, but the same text would work with one indexer and be refused with the other.

**Observed behavior (2026-12-07):** Each case ran the indexer as c10r runs it, with `HOME` set to a directory that holds the declared environment, and the passed environment either the expanded declared one or a third one.

| Case                                                                                      | scip-python 0.6.6 | ty-scip 0.1.0                                             |
| ----------------------------------------------------------------------------------------- | ----------------- | --------------------------------------------------------- |
| `~` or `$VAR` declaration, passed the expanded environment                                | declared          | declared                                                  |
| `~` or `$VAR` declaration, passed a third environment                                     | passed            | declared                                                  |
| `${VAR}`, and `~` alone                                                                   | not probed        | expanded                                                  |
| a variable that is not set                                                                | not probed        | the indexer fails, naming the setting                     |
| `~user`, a `~` after the start, `${VAR:-default}`, an unclosed `${`, a trailing `$`, `$$` | not probed        | the indexer fails: the path does not point to a directory |

Through the working-tree build with both real indexers, a `~` declaration and a `$VAR` declaration each record the expanded environment with the source `project_declaration`.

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

With a declaration, an `--environment` that names another path is refused for the conflict before the path is checked, so a path that does not exist gets the refusal that names the declaration.

### Decision: Only the workspace's own index supplies the recorded environment

**Chosen:** The recorded environment is taken from the index at `--db` only when that index records the workspace root being built or queried.
The indexer and the language a build takes from the index at `--db` do not depend on the recorded root.

**Rationale:** An environment recorded for another root describes another project, so using it would index this workspace against that project's packages.
A moved or copied workspace also records another root; for it, forgetting the environment is safe, because a path chosen from the old location may not apply.
The indexer and the language keep their behavior, so a moved workspace keeps its indexer, and the refresh hooks of a moved workspace with two project manifests keep working.
Sharing one `--db` between projects is not supported (user decision, 2026-12-06).

**Alternatives considered:**

- Apply the root check to the indexer and the language as well: a moved workspace would silently return to scip-python, and its refresh hooks would fail when it has two project manifests, to serve a shared `--db` that is not supported.

### Decision: Advice for an unusable environment depends on its source

**Chosen:** When the resolved environment exists but cannot be used, the error advice depends on the source that chose it.
For a declared environment, the advice names the configuration file and says to change the declaration.
For any other source, the advice says to pass `--environment`.

**Rationale:** A declaration outranks `--environment`, and an option that names another path is refused for the conflict.
Advice to pass `--environment` therefore leads a user with a declaration to a second refusal.

**Alternatives considered:**

- The same `--environment` advice for every source: correct for every source except a declaration.

### Decision: Refuse a `$VIRTUAL_ENV` that is not a directory

**Chosen:** When the rule reaches `$VIRTUAL_ENV` and it names a path that is not a directory, the build refuses before indexing with the setup exit code, and the error names the variable and the path.

**Rationale:** A declared path and an `--environment` path that are not directories are refused this way, and `$VIRTUAL_ENV` is also a path the user set explicitly.
The same failure then gets the same exit code and the same kind of message, whichever explicit source named the path (user decision, 2026-12-08).
The discovered sources, `.venv`, `venv` and the recorded environment, are still skipped when missing, because the user did not name them.

**Alternatives considered:**

- Skip a missing `$VIRTUAL_ENV` as a discovered source is skipped: the build then refuses with "no environment", which does not name the stale variable.
- Keep the failure during indexing: exit 1 with indexer output that does not name the variable, unlike the other explicit sources.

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
- **The indexers' parent-directory search reaches outside the workspace**: a monorepo's top-level configuration file can choose the environment for a nested workspace.
  Both indexers do this, so the recorded environment stays correct; `build` names it, so the choice is visible.
- **A declared `sys.prefix` directory such as `/usr`**: `environment_facts` may not find a `site-packages` directory and refuses as an unresolvable environment.
  The refusal names the configuration file that declares the environment and says to change the declaration, because `--environment` cannot replace a declared environment.
  An environment chosen by any other source gets the advice to pass `--environment` instead.
- **A workspace without its own environment, first built through MCP**: no source names an environment, so the build refuses, and the refusal's remedies (`--environment`, a declaration, a `.venv`) need a terminal or a file edit.
  This is preferred to indexing against the server's environment.

## Spec Changes

- code-graph, "One rule resolves the Python environment": added the scenario "Another workspace's index does not name the environment".
  Source: the requirement's own text, "the existing index of the workspace", found unenforced in review.
  Approved by the user on 2026-12-06.
- code-graph, "One rule resolves the Python environment": added the sentence on `~` and variable expansion in declared paths, and the scenarios "A home-relative declaration resolves the same for either indexer" and "A declaration that names an unset variable refuses".
  Source: review found that c10r refused a `~` declaration that ty-scip accepts; the user chose the same expansion for both indexers on 2026-12-07.
  Approved by the user on 2026-12-07.
- code-graph, "One rule resolves the Python environment": added the sentence on a declared environment that cannot be used, and the scenario "A declared environment that cannot be used names the declaration to change".
  Source: review found that the error for an unusable declared environment advised `--environment`, which the declaration then refuses; the user chose advice by source on 2026-12-07.
  Approved by the user on 2026-12-07.
- code-graph, "One rule resolves the Python environment": added the sentence on a `$VIRTUAL_ENV` that is not a directory, and the scenario "A missing activated environment refuses".
  Source: review found that a missing `$VIRTUAL_ENV` failed during indexing with exit 1 and did not name the variable, while a missing declared or `--environment` path is refused with exit 5; the user chose the same refusal on 2026-12-08.
  Approved by the user on 2026-12-08.
