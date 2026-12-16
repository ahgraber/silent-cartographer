# Tasks: skill-and-mcp-install

## 1. Skill content

- [x] 1.1 Write `skills/c10r/SKILL.md` with `name` and `description` frontmatter: when to prefer c10r over text search, what the index covers, and the command for each of the five questions in "Agent skill content", plus a pointer to `references/environments.md` and to `c10r skill install`.
- [x] 1.2 Write `skills/c10r/references/environments.md` with a Python section: the five sources in the order of "One rule resolves the Python environment", the activated environment as the last source, when `--environment` is needed, what a changed-environment staleness reason means, and reading the environment in use from the build answer or `c10r status`.
- [x] 1.3 Add the embedded skill table (relative path and `include_str!` content per file) to the binary.
- [x] 1.4 Test `skill_frontmatter_has_name_and_description`: parse the embedded `SKILL.md` frontmatter and assert a non-empty `name` and `description`.
- [x] 1.5 Test `skill_names_only_surface_commands`: collect each `c10r <command>` the embedded skill files name and assert each is in the `c10r manifest` surface index of the same build.
- [x] 1.6 Test `skill_environment_order_matches_rule`: assert that the Python section of `references/environments.md` lists the five sources in the order the resolver applies them, and names the build answer and `c10r status`.

## 2. CLI skill commands

- [x] 2.1 Add the `skill` command, which prints the embedded `SKILL.md`, and reject an explicit `--json` as a usage error.
- [x] 2.2 Test `skill_prints_without_index`: run `c10r skill` in a directory with no index; assert standard output equals the embedded `SKILL.md` byte for byte and the success exit code.
- [x] 2.3 Test `skill_rejects_explicit_json`: run `c10r skill --json`; assert the usage exit code.
- [x] 2.4 Add `skill install` with `--global`, `--claude`, and `--no-claude`: resolve the root (Git top level, else the current directory, or the home directory with `--global`), run the conflict checks, write the embedded files with compare-before-write, create the relative Claude Code link, ask through `ask_confirmation` when neither link flag is given, and report each path as created, updated, or unchanged.
- [x] 2.5 Test `skill_install_at_repository_root`: run from a subfolder of a Git repository with `--no-claude`; assert the folder is under the root, no `.claude` folder exists, and the report says created.
- [x] 2.6 Test `skill_install_outside_repository`: run in a directory outside any Git repository with `--no-claude`; assert the folder is under the current directory.
- [x] 2.7 Test `skill_install_creates_claude_link`: run with `--claude`; assert `.claude/skills/c10r` is a link that resolves to the skill folder and both paths are reported as created.
- [x] 2.8 Test `skill_install_asks_at_terminal`: run under a pseudo-terminal without a link flag and answer yes; assert the folder and the link exist.
- [x] 2.9 Test `skill_install_headless_makes_no_link`: run with standard input not a terminal and no link flag; assert no link, no question on standard error, and a report that names `--claude`.
- [x] 2.10 Test `skill_install_rerun_is_unchanged`: run twice with `--claude`; assert every file and the link are unchanged and every path is reported as unchanged on the second run.
- [x] 2.11 Test `skill_install_replaces_edited_file`: edit the installed `SKILL.md`, rerun; assert the content is restored and the path is reported as updated.
- [x] 2.12 Test `skill_install_leaves_other_skills`: place another skill under `.agents/skills/` and `.claude/skills/`, run with `--claude`; assert the other skills are byte-for-byte unchanged.
- [x] 2.13 Test `skill_install_global_writes_home`: run with `--global --claude` and `HOME` set to a temporary directory; assert the folder and link exist under it and nothing is written in the repository.
- [x] 2.14 Test `skill_install_refuses_claude_folder`: make `.claude/skills/c10r` a folder with a `SKILL.md`, run with `--claude`; assert the folder is unchanged, the `.agents` folder is written, the general failure code, and an error that names the path, states it is a folder, and says to remove it and rerun.
- [x] 2.15 Test `skill_install_refuses_agents_link`: make `.agents/skills/c10r` a link to another folder; assert the link and its target are unchanged, the general failure code, and an error that names the path, states it is a link, and says to remove it and rerun.
- [x] 2.16 Test `skill_install_unwritable_path`: make `.agents` a file; assert the general failure code and an error that names the path and states which paths were written.
- [x] 2.17 Property test `skill_install_states` (stateful model): generate a starting state for each of the two paths (absent, matching folder, folder with other text, file, link to the skill folder, link elsewhere) and a link flag; assert each run either reaches the installed state or refuses with the conflicting path unchanged, and that a second run after a success reports every path as unchanged.
- [x] 2.18 Raise `SURFACE_VERSION` in `src/manifest.rs` to 17, and update the manifest snapshot test.

## 3. MCP binary state and `install_c10r`

- [x] 3.1 Change `binary.locate_binary` and the surface check to return a binary state (verified path, missing, or other surface version) and hold it in one object that every tool reads.
- [x] 3.2 Add the `binary_missing` and `surface_mismatch` categories to `Category` and raise them from every tool other than `install_c10r` when the state is not verified, before `gated()` runs.
- [x] 3.3 Test `matching_surface_serves`: start with a stub binary at the pinned version; assert a query tool returns the command's answer.
- [x] 3.4 Test `differing_surface_is_typed_error`: start with a stub binary at another version; assert a query tool fails with `surface_mismatch` naming both versions and `install_c10r`.
- [x] 3.5 Test `missing_binary_is_typed_error`: start with no binary; assert a query tool fails with `binary_missing` naming `install_c10r`.
- [x] 3.6 Test `failed_check_leaves_server_reachable`: start with no binary; assert a client connects, lists every tool, receives the instructions, and reads the skill.
- [x] 3.7 Test `lifecycle_tools_wait_for_binary`: start with no binary; invoke `build`, `install_hooks`, and `install_skill` with acknowledgment; assert each fails with `binary_missing` and no elicitation request is issued.
- [x] 3.8 Record `C10R_RELEASE` in `surface.py`, raise `SURFACE_VERSION` to 17, and add test `release_pin_matches_crate` that reads `Cargo.toml` and asserts equality.
- [x] 3.9 Add `install_c10r`: refuse a binary outside `uv tool dir --bin` or named by `C10R_BINARY`, refuse when `uv` cannot run, report a verified binary as current, otherwise run `uv tool install silent-cartographer==<C10R_RELEASE>` through `gated()`, locate the binary in `uv tool dir --bin`, re-check, and replace the binary state.
- [x] 3.10 Test `install_makes_tools_answer` with a stub `uv` that writes a stub binary: confirm the install; assert the confirmation names the release, and a query tool then answers without a restart.
- [x] 3.11 Test `install_replaces_uv_managed_binary`: stub binary at another version inside the stub `uv tool dir --bin`; assert the confirmation names both versions and the new binary is verified.
- [x] 3.12 Test `install_leaves_current_binary`: verified binary; assert `uv` is not run and the report says current.
- [x] 3.13 Test `install_refuses_foreign_binary`: binary at another version outside the uv bin folder; assert `uv` is not run, no confirmation is asked, and the refusal names the path, its surface version, the reason, and both remedies.
- [x] 3.14 Test `install_refuses_binary_setting`: binary named by `C10R_BINARY`; assert the refusal names that path and both remedies.
- [x] 3.15 Test `install_refuses_without_uv`: no `uv` on `PATH`; assert the refusal explains that the install needs `uv` and names the install command.
- [x] 3.16 Test `installed_binary_runs_after_install`: after a confirmed install, invoke a query tool from another workspace; assert the installed binary ran.
- [x] 3.17 Test `unacknowledged_binary_install`: invoke `install_c10r` without acknowledgment; assert nothing is installed and the refusal states the PyPI download and how to proceed.
- [x] 3.18 Change the binary-not-found hint in `binary.py` to `uv tool install silent-cartographer`.

## 4. MCP skill, `install_skill`, and tool names

- [x] 4.1 Add `mcp/src/c10r_mcp/skill/` as a copy of `skills/c10r/`, a `just` recipe that refreshes it, and serve it with `SkillProvider`.
- [x] 4.2 Test `mcp_skill_copy_matches_repository`: compare each file under `mcp/src/c10r_mcp/skill/` with `skills/c10r/` byte for byte.
- [x] 4.3 Test `served_skill_matches_binary`: for each protocol era, read every served skill file and compare it with the file `c10r skill install` writes from the same commit.
- [x] 4.4 Test `skill_served_without_binary`: start with no binary; assert the skill resources are listed and readable.
- [x] 4.5 Rename `hooks_install` to `install_hooks` in `server.py`, its tests, and the instructions.
- [x] 4.6 Add `install_skill` with `claude` and `global` parameters, through `gated()`.
- [x] 4.7 Test `install_skill_matches_command`: in two copies of a Git repository, confirm `install_skill` in one and run `c10r skill install` with the same flags in the other; assert the same files, links, and reported outcomes.
- [x] 4.8 Test `unacknowledged_skill_install`: invoke `install_skill` without acknowledgment; assert no file is written and the refusal states what would be written and how to proceed.
- [x] 4.9 Add the skill pointer and the binary recovery line to `INSTRUCTIONS`, and test `instructions_name_binary_recovery_and_skill`.

## 5. scip-python package list

- [x] 5.1 Write the environment file: for each `*.dist-info` in the resolved site-packages, take `Name` and `Version` from `METADATA` and the `.py` and `.pyi` paths from `RECORD` (dropping `..` and `__pycache__` paths), skip a folder without readable `METADATA`, and write the JSON array to a temporary file.
- [x] 5.2 Pass `--environment <file>` to `scip-python index`.
- [x] 5.3 Unit test `environment_file_entries`: a fixture site-packages with two distributions, one with a `__pycache__` and a `..` path in `RECORD`, and one without `METADATA`; assert the entries, the filtered files, and the skipped folder.
- [x] 5.3a Property test `record_paths_round_trip`: for generated `RECORD` files whose paths hold commas, quotes, spaces, non-ASCII letters, `..` and `__pycache__` segments, and `.py`, `.pyi`, `.pyc`, `.so`, or no extension, assert the entry's files equal the generated paths that pass the filter.
- [x] 5.4 Integration test `build_without_pip` for each indexer: a `.venv` created with `--without-pip` and one installed package that the workspace imports; assert the build succeeds and the index records the workspace's call into the package.
- [x] 5.5 Differential test `build_ignores_path_pip` for each indexer: build once with failing `pip3` and `pip` stubs first on `PATH` and once with no pip on `PATH`; assert both succeed and the indexes are equal.
- [x] 5.6 For scip-python, write a `python3` launcher that runs the environment's `bin/python` in the temporary folder that holds the package list, and put that folder first on the child's `PATH`.
- [x] 5.6a Integration test `build_uses_the_environment_interpreter`: a `.venv` without `bin/python3` holding `onlya`, and another environment holding `onlyb` whose `bin` is on `PATH`; assert the index resolves the call into `onlya` and not into `onlyb`.
- [x] 5.7 Read scip-python's configuration files in scip-python's own order (`scip-pyrightconfig.json`, then `pyrightconfig.json`, per directory walking up; then `[tool.scip]`, then `[tool.pyright]`, of the nearest `pyproject.toml`), and test that the recorded environment is the one the first such file declares.

## 6. Documentation and release notes

- [x] 6.1 Change the README MCP configuration to launch the installed `silent-cartographer-mcp` and name `install_hooks`, `install_skill`, and `install_c10r`.
- [x] 6.2 Add `c10r skill` and `c10r skill install` to the user guide's command reference and the agent tutorial.
- [x] 6.3 Draft `[Unreleased]` entries in `CHANGELOG.md` (skill commands, pip-free scip-python builds) and `mcp/CHANGELOG.md` (startup without a binary, `install_c10r`, `install_skill`, the `install_hooks` rename, the served skill) with the `changelog` skill.

## 7. CI coverage for the Python indexers

- [x] 7.1 Add a shared test helper that reports whether an indexer or tool the test needs is present; when it is absent, the helper skips with a printed message, or fails the test when `C10R_REQUIRE_INDEXERS` is set; route every skip site for a missing indexer, `uv`, or environment through it.
- [x] 7.2 Test the helper: with the setting, a missing tool fails; without it, the test is skipped.
- [x] 7.3 In the Rust CI job, install Node, scip-python 0.6.6, uv, and ty-scip 0.1.0 with pinned actions, and set `C10R_REQUIRE_INDEXERS` for the test step.

## 8. Verify coverage

- [x] 8.1 Check that both skill-install conflict errors state that the path would hide the installed skill.
- [x] 8.2 Test that a failure while creating the Claude Code link names the link path and lists the skill files already written.
- [x] 8.3 Test that the skill maps each of the five questions to its command, states when to prefer c10r, and explains `--environment` and the changed-environment staleness reason.
- [x] 8.4 Test the `install_c10r` reports for a failed `uv tool install` and for an install that places no binary.
- [x] 8.5 Test that a broken pip configuration for an environment that has its own pip leaves the build and its index unchanged, for each Python indexer; the test fails when the package list is not passed.
- [x] 8.6 Test that the workspace environment, not an activated environment it did not choose, supplies the packages a scip-python build resolves.
- [x] 8.7 Test that `install_c10r` reports a typed error, now and on later calls, when the binary it installed fails its version check.
