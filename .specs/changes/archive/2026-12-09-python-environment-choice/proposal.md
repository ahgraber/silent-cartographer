# Proposal: python-environment-choice

## Intent

A Python index resolves the workspace's imports against one interpreter environment.
c10r chooses that environment in this order: the `--environment` option, then the activated environment named by `$VIRTUAL_ENV`, then a `.venv` or `venv` directory in the workspace root.
Queries and `status` repeat that choice in the caller's shell to judge whether the environment changed.
No answer names the chosen environment.

This order fails in four observed ways.

- An activated environment that belongs to another project wins over the workspace's own.
  If it holds a regular install of the workspace's package, each of the package's symbols gets two identities: an in-workspace one named by file path, and an external one that receives every reference made through the import name.
  `references`, `dependents`, `tests`, and `impact` then miss those references, and `status` reports the index fresh.
  This happened on 2026-12-02 with a Flask index built from a shell whose `$VIRTUAL_ENV` named `evals/.venv`.
  `trace flask.helpers.url_for --relation tests` answered empty; a build against Flask's own `.venv` finds 25 tests.
- The refresh hooks rebuild with the committer's activated environment.
  One commit from a shell with another environment active switches a correct index to the wrong environment.
- The MCP server passes its own environment variables to `c10r`.
  Launched with `uv run --project …/mcp`, as the README shows, the server carries `$VIRTUAL_ENV` naming the MCP package's own environment, and `uv run` overrides any `$VIRTUAL_ENV` the client configuration sets.
  A global server inherits the client's `$VIRTUAL_ENV` and applies one project's environment to every workspace it serves.
- An environment chosen with `--environment` is known only to that build.
  Every later query re-resolves without it and reports a changed environment, and every MCP or hook rebuild resolves a different environment or refuses.

A fifth gap hides the first four: scip-python obeys a `[tool.pyright]` environment declaration, and ty-scip obeys a `[tool.ty.environment]` declaration, over the environment c10r passes.
c10r then records one environment while the index resolved against another.

## User Stories

### Story: one-environment-per-workspace

As a developer or agent who indexes a Python workspace from a terminal, a refresh hook, a per-project MCP server, or a global MCP server, I want every surface to resolve the same environment for that workspace, so that the index describes the workspace's own packages and its freshness verdict does not depend on which shell or server asked.

> Ladders to north-star outcome 5 (**Calibrated trust**): the provenance and staleness an answer carries must describe the workspace, not the caller's shell.

### Story: chosen-environment-is-named

As a developer or agent who builds or inspects a Python index, I want the answer to name the interpreter environment the index resolved against, and how the build chose it, so that I can see when the index describes another project's packages.

> Ladders to north-star outcome 5 (**Calibrated trust**): every answer carries its provenance, so the consumer can calibrate how far to lean on it.

## Scope

**In scope:**

- code-graph: one resolution rule for the Python environment, used by every build and by every freshness judgment.
  The rule takes the first source that names an environment: the environment the selected indexer's project configuration declares; the `--environment` option (build only); the workspace's `.venv`, then `venv`; the environment the existing index was built against, while it is still a directory; the activated `$VIRTUAL_ENV`.
  An `--environment` that conflicts with a declaration is refused, because the indexer would not obey it.
- code-graph: a build's human and machine answers name each environment input its backend declares material, and the source that chose it.
  The requirement is backend-neutral; the Rust backend declares none, so its behavior does not change.
- code-navigation: the index status report names the recorded environment path.
- mcp-surface: the server runs every `c10r` without `$VIRTUAL_ENV`.
- README: the MCP configuration section states that the server never passes an activated environment to `c10r`, and how c10r chooses the environment.

**Out of scope:**

- A c10r setting for the environment.
  The project declarations, the option, and the previously recorded environment cover the observed cases.
  A per-machine path does not belong in the committed settings file that `c10r-settings` proposes.
- An environment parameter on the MCP tools.
  An environment given at build time only is unknown to later queries; the recorded environment carries the choice instead.
- Recording how the environment was chosen in the store.
  That changes stored data and needs a schema version bump and a rebuild of every Python index.
  `status` names the recorded path only.
- New environment inputs for the Rust backend, such as `RUSTUP_TOOLCHAIN` or Cargo configuration in parent directories.
  No evidence yet shows that they produce wrong answers.
- `c10r build --json` printing scip-python's progress lines on standard output before its JSON.
  It breaks every MCP `build` that runs scip-python, but it is not an environment defect.
- The README's recommended MCP launch command.

## Approach

`resolve_environment` in `src/semantic/python_adapter.rs` takes the selected indexer, the existing index's recorded environment, and the option, and returns the chosen path and its source.
Build, query, and `status` call it the same way; only a build passes the option.
Reading the declarations needs a small parser for each indexer's configuration files; the exact files and keys are design decisions.
`BuildOutcome` carries the environment and its source, and `build_outcome_line` and `build_outcome_json` render them.
`status` reads the `environment_path` already stored in the index metadata.
No stored data changes, and no command or flag changes, so neither the schema version nor `SURFACE_VERSION` moves.

The MCP server removes `VIRTUAL_ENV` from the environment of every `c10r` it runs (`run` in `mcp/src/c10r_mcp/binary.py`).
A test with a prototype of this change made every MCP scenario resolve the same environment as a clean terminal.
`PATH` stays as it is: c10r puts the resolved environment's `bin/` first for the indexer, so an MCP environment's `bin/` later in `PATH` changes nothing.

## Resolved Questions

- `status` names the recorded environment path only, not the source that chose it.
  Decided by the user on 2026-12-03.
- The environment-naming requirement is backend-neutral, with no change to Rust behavior.
  Decided by the user on 2026-12-03.
- The MCP fix is part of this change.
  Decided by the user on 2026-12-03.
- The resolution rule above replaces the earlier order, and freshness judgments use the same rule.
  An empirical test showed that the earlier order, which let an activated environment win in a terminal, reproduces the Flask failure and lets the refresh hooks switch an index to the committer's environment.
  `uv` makes the same choice: it ignores an activated environment that does not match the project's own.
  Decided by the user on 2026-12-05.
- No warning when an activated environment overrides the workspace's own: under the new rule, an activated environment never overrides a workspace environment.
  Decided by the user on 2026-12-05.
- The recorded environment comes only from an index recorded for the workspace being built or queried; the indexer and the language a build reads from the index at `--db` are unchanged, and sharing one `--db` between projects is not supported.
  Decided by the user on 2026-12-06.
- A declared environment path may use `~`, `$NAME` or `${NAME}` with either indexer, expanded the way ty-scip expands it, and a variable that is not set is refused.
  Decided by the user on 2026-12-07.
- When a declared environment cannot be used, the error names the configuration file that declares it instead of advising `--environment`.
  Decided by the user on 2026-12-07.
- A `$VIRTUAL_ENV` that is not a directory is refused before indexing with the setup exit code, the same as a declared or `--environment` path that is not a directory.
  Decided by the user on 2026-12-08.
