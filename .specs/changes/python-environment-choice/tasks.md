# Tasks: python-environment-choice

## 1. Pin the declaration rules against the real indexers

- [x] 1.1 With scip-python 0.6.6, build fixture workspaces that declare an environment through (a) `pyrightconfig.json`, (b) `[tool.pyright]`, (c) both, naming different environments, (d) `venv` without `venvPath`, (e) a `pyproject.toml` with `[tool.pyright]` in the parent directory only; record which environment each index resolves against in `design.md` and resolve the OPEN QUESTION there.
- [x] 1.2 With ty-scip, build fixture workspaces that declare `environment.python` as (a) a virtual environment directory, (b) an interpreter path inside one, (c) a relative path, in `ty.toml` and in `[tool.ty.environment]`, plus (d) both files naming different environments and (e) the declaration in a parent directory only; record the observed environment for each in `design.md`.

## 2. Dependencies

- [x] 2.1 Add `toml` and `jsonc-parser` (with its `serde` feature) to `Cargo.toml`, and commit the updated `Cargo.lock`.

## 3. Declaration readers

- [x] 3.1 Implement the pyright declaration reader in `src/semantic/python_adapter.rs`, following the rules task 1.1 recorded.
- [x] 3.2 Unit-test the pyright reader: `pyrightconfig.json` outranks `[tool.pyright]`; a `pyrightconfig.json` in a parent directory outranks a `pyproject.toml` in the workspace root; the nearest `pyproject.toml` is the only one read, even without a `[tool.pyright]` table; a nearer file without environment keys gives no declaration; a relative `venvPath` resolves from the file's directory; no declaration when `venv` or `venvPath` is missing; a file that does not parse returns a typed error naming the file; comments and trailing commas in `pyrightconfig.json` parse.
- [x] 3.3 Implement the ty declaration reader, following the rules task 1.2 recorded.
- [x] 3.4 Unit-test the ty reader: `ty.toml` outranks `[tool.ty]`; the nearest file searching upward wins; a `pyproject.toml` without a `[tool.ty]` table does not stop the search; an interpreter path gives the directory two levels above it without resolving its symbolic link; a relative path resolves from the file's directory; a file that does not parse returns a typed error naming the file.

## 4. Resolution rule

- [x] 4.1 Change `resolve_environment` to take the selected indexer, the option, the recorded environment, and `$VIRTUAL_ENV`, and to return the resolved path with its source, in the order `design.md` § Rule order states.
- [x] 4.2 Replace the unit test `env_resolution_prefers_explicit_then_virtual_env_then_dot_venv`, which asserts the order this change replaces, with unit tests for each step of the new order: declaration first; option second; `.venv` before `venv`; workspace directories before the recorded environment; a recorded path that is not a directory is skipped; `$VIRTUAL_ENV` last; nothing resolves refuses.
- [x] 4.3 Unit-test the refusals: an option naming a non-directory, an option conflicting with a declaration (the same directory under two spellings is not a conflict), and a declared path that is not a directory, each naming the path or the declaration.
- [x] 4.4 Add an exhaustive table-driven test over every combination of present and absent sources (declaration, option, `.venv`, `venv`, recorded environment as directory or missing, `$VIRTUAL_ENV`): the oracle is the first present source in rule order, or the conflict refusal when the option and the declaration differ.

## 5. Build

- [x] 5.1 In the build (`src/commands.rs`), select the Python indexer before resolving the environment, read the recorded environment from the existing store, and pass both to the rule; use the same resolution in the build's currency check.
- [x] 5.2 Add `environment_inputs` to `BuildOutcome`, set on the path that analyzes and on the already-current path, and render it in `build_outcome_line` and `build_outcome_json` as `design.md` § Machine-answer shape states.
- [x] 5.3 Integration test through the built binary with stub indexers: five Python workspaces, one per source of the rule, each build names its path and source in both answers.
- [x] 5.4 Integration test: an already-current build names the environment and its source in both answers.
- [x] 5.5 Integration test: a Rust build carries an empty `environment_inputs` list and prints no environment line.
- [x] 5.6 Integration tests for the rule scenarios in the code-graph delta that the unit tests cannot reach: a declaration is recorded as the index's environment for each indexer; a conflicting option and a missing declared path refuse and persist nothing; `.venv` outranks `$VIRTUAL_ENV`; a rebuild without the option keeps the recorded environment in a workspace without its own; a removed recorded environment falls through to `$VIRTUAL_ENV`.

## 6. Freshness

- [x] 6.1 Change the query and `status` freshness path (`src/commands.rs`) to resolve the environment through the rule, with the indexer from the recorded analyzer name, the recorded environment, and no option.
- [x] 6.2 Integration tests through the built binary: a query with `$VIRTUAL_ENV` naming another environment reports no changed environment for a `.venv` workspace; a query reports no changed environment for an index built with `--environment` in a workspace without its own; editing a declaration to name another environment makes a query report a changed environment; running the refresh command of that stale answer makes the query fresh.
- [x] 6.3 Integration test in `tests/hooks.rs`: with the refresh hooks installed on a `.venv` workspace, a commit from a shell whose `$VIRTUAL_ENV` names another environment leaves the recorded environment unchanged.

## 7. Status

- [x] 7.1 Add `environment_inputs` to the `status` machine answer and an `environment:` line to its human rendering, from the recorded environment.
- [x] 7.2 Integration tests: a Python index names its recorded path; a workspace indexed against an activated environment, in which a `.venv` is created afterward, reports a changed environment and still names the activated environment's path; a Rust index carries an empty list and no line.

## 8. MCP server

- [x] 8.1 In `mcp/src/c10r_mcp/binary.py`, pass every `c10r` subprocess a copy of the server's environment without `VIRTUAL_ENV`.
- [x] 8.2 Test in `mcp/tests/`: with `VIRTUAL_ENV` set in the server's environment, to the server's own environment and to another path, a stub binary that prints its environment shows no `VIRTUAL_ENV`.
- [x] 8.3 Integration test in `mcp/tests/` with the built `c10r` and a stub indexer: a `.venv` workspace indexed from a terminal with no activated environment, then queried and built through the server with `VIRTUAL_ENV` set in the server's environment, reports no changed environment and an already-current build.

## 9. Documentation

- [x] 9.1 Update `docs/commands/build.md`: the `--environment` default row states the rule's order, and the output section names the environment line.
- [x] 9.2 Update the `status` command documentation with the environment line.
- [x] 9.3 State in the README's MCP configuration section that the server never passes an activated environment to `c10r`, and how c10r chooses the environment.
- [x] 9.4 Add `Unreleased` entries to `CHANGELOG.md` (the changed resolution order, the environment in `build` and `status`) and to `mcp/CHANGELOG.md` (the withheld `VIRTUAL_ENV`).

## 10. Verification

- [x] 10.1 Run the full Rust suite, the MCP suite, and every hook on the changed files.
- [x] 10.2 Rebuild the Flask clone with the working-tree binary from a shell whose `$VIRTUAL_ENV` names `evals/.venv`: the build names Flask's own `.venv` with the workspace-directory source, `trace flask.helpers.url_for --relation tests` finds the tests, and no symbol of the `flask` package carries a `src::` path identity.
  Observed 2026-12-06: the build named Flask's `.venv` (workspace directory) and the trace found 46 tests.
  25 symbols of `examples/celery/src/task_app`, an example project outside Flask's import path, carry `src::` identities; an index built before this change holds the same 25.
- [x] 10.3 Install the MCP server from the local checkout with `uv tool install ./mcp`, point it at the working-tree `c10r`, and from a client session whose `$VIRTUAL_ENV` names an unrelated environment, build and query two Python projects with their own `.venv` through it: each index records its own `.venv`, and each query reports no changed environment.

## 11. Review remediation

- [x] 11.1 Take the recorded environment only from an index recorded for the workspace root, in the build and in the freshness judgment; integration test with another workspace's index for a build and for `status`.
- [x] 11.2 With a declaration, refuse an `--environment` that names another path for the conflict before checking that it is a directory; unit test with a missing path.
- [x] 11.3 Print the reason on standard error when a query or `status` cannot resolve the environment; integration test with an unparseable `pyrightconfig.json`.
- [x] 11.4 Describe the current rule in the adapter's module documentation and in the comment on the activated environment.

## 12. Re-review remediation

- [x] 12.1 Expand a leading `~` and `$NAME` or `${NAME}` in declared paths for both readers, and refuse a variable that is not set; unit test of the forms, and an integration test of a `~` declaration with each indexer, with `HOME` set and unset.
- [x] 12.2 Run both real indexers with `~` and `$VAR` declarations, and record the results in design.md.
- [x] 12.3 When the resolved environment cannot be used, advise by source: name the declaring configuration file for a declared environment, and `--environment` for any other source; unit test of both, and an integration test of an unusable declared environment with each indexer.
- [x] 12.4 Remove the AGENTS.md rule to pass `--environment` to dogfood builds; a workspace `.venv` now comes before `$VIRTUAL_ENV`.
- [x] 12.5 State the ty-scip search in build.md and design.md as the nearest directory with either file, with `ty.toml` read when a directory has both.
- [x] 12.6 Test an already-current build for every source, and the human status answer for a changed environment.
- [x] 12.7 Refuse a `$VIRTUAL_ENV` that is not a directory with a typed setup error naming the variable and the path; integration test with each indexer.
- [x] 12.8 Test that a workspace or `--environment` reached through a symbolic link answers fresh, and that a `$VIRTUAL_ENV` reached through a symbolic link is the environment a later build names by its real path.
