# Changelog

All notable changes to `c10r` are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0] - 2026-12-17

### Breaking changes

- Rebuild every index once after upgrading. The store format changed several times in this release; queries refuse an index written by 0.1.1, and `c10r build` replaces it.
- Identities are now built from each language's qualified name, as `workspace::package[+marker]::segments`, so every Python identity and every Rust identity outside the library changes; look up any identity you saved again. Rust items in binaries and other Cargo targets carry the target as a marker, such as `+bin.tool`, so same-named items in two targets are told apart without `#n` numbers.
- Locations are reported as line and column. Human output names a location as `path:line:column`, JSON locations add `start_line`, `start_column`, `end_line`, and `end_column` beside the byte offsets, and `--at path:N` reads `N` as a line number. Pass the global `--position byte` to keep byte offsets.
- Warning and error messages now state the cause, the effect, and the remedy. Exit codes and the values in `--json` answers are unchanged, but a script that matched on message text must match the new text.
- `doctor --json` answers an object with `indexers` and `hooks` keys instead of a bare array; read `.indexers` for the old list. `status` without `--json` prints labeled text; pass `--json` for the machine answer.
- The MCP server (the `silent-cartographer-mcp` package, whose command is `c10r-mcp`) pins the command-surface version, which changed in this release, so upgrade it together with `c10r`.

### Added

- A documentation site with a user guide, published at <https://ahgraber.github.io/silent-cartographer/> for each `c10r` release.
  It covers installation, indexing a first project, connecting an AI agent, and how to read c10r's answers.
- `c10r` is published on PyPI as `silent-cartographer`, with wheels for Linux on x86-64 and ARM64 (glibc 2.28 and newer) and macOS on Apple silicon, so `uv tool install silent-cartographer` installs it.
  The package installs `c10r` and a second command, `silent-cartographer`, which runs `c10r`, so `uvx silent-cartographer` also works.
- `c10r clones` finds copied code. With no symbol it lists the groups of copies across the project, largest first; with a symbol it lists that symbol's exact and variant copies and the runs of tokens it shares with part of another symbol. Python docstrings are ignored when code is compared, and the MCP server has a matching `clones` tool.
- `similar` labels each result that is connected to your symbol in the code graph (`used_by_subject`, `uses_subject`, `tests_subject`, `type_family`), and `--exclude LABEL` hides a label. `--subjects-from` answers many symbols in one run, and `--mutual` lists pairs of symbols that are each other's closest match. The MCP `similar` tool takes the same options as `subjects`, `mutual`, and `exclude`.
- `trace` follows method overrides: `dependents` and `impact` reach code through overrides, `implementers` of a method lists the methods that override it, and the new `implements` relation lists what a method overrides or the supertypes a type declares.
- A `references` answer lists, beside the resolved references, the calls with the same name that the indexer could not link to a definition, and the uses c10r refused, each with its reason, so you can check for uses the graph does not confirm.
- `c10r hooks install` also installs post-rewrite, post-checkout, and post-merge hooks, so the index follows rebases, branch switches, and merges as well as commits. Hooks a repository already has are kept and run first, and `doctor` reports whether each hook will run.
- `status` counts the files changed, added, and removed since the build, and `--detail files` names them. It lists every reason an index is stale, and a stale answer carries the `c10r build` command that refreshes the index.
- `build --python-indexer ty-scip` builds a Python index with ty-scip instead of scip-python. scip-python stays the default.
- `build --force` asks before it replaces an index, and `--yes` skips the question. The new index replaces the old one only when the build succeeds.
- `build` lists the source files that changed while it ran, and under `--json` it names the Python environment it used and why it chose it. `status` names the environment the index was built with.
- A symbol's location now covers its decorators or attributes, and Rust fields and enum variants and Python module-level and class-level variables are symbols of their own.
- `c10r skill` prints an agent skill that tells an AI agent when to use c10r and which command answers which question, and `c10r skill install` writes it to `.agents/skills/c10r/` at the repository root. `--claude` links it into `.claude/skills/` for Claude Code, and `--global` installs it in your home directory. The skill also explains how c10r chooses a Python environment; see [`c10r skill`](docs/commands/skill.md).

### Changed

- A Python build now prefers the workspace's own environment to an activated one. It takes the environment the indexer's project configuration declares, then `--environment`, then a `.venv` or `venv` directory in the project, then the environment of the previous build, and only then `$VIRTUAL_ENV`. Queries judge freshness by the same rule. A declared path may start with `~` or use `$NAME`, and an `--environment` that conflicts with the project's own declaration is refused; see [Python environment](docs/commands/build.md#python-environment).
- Empty `references`, `dependents`, `importers`, `tests`, `implements`, and `implementers` answers, and an `impact` answer with no dependents, now say that c10r recorded no resolved use and name what it cannot see, such as implementations generated by Rust macros, instead of claiming that none exists.
- Building c10r from source requires Rust 1.90 or later, the minimum a dependency needs; older compilers now stop with a clear version error instead of failing partway through the build.

### Fixed

- A source build failed when Hugging Face rate-limited the search model download. The build now retries the download for up to 5 minutes.
- `build --json` printed the indexer's progress lines before the JSON answer, which broke every JSON consumer, including the MCP server's `build` tool. The progress lines now go to standard error.
- Search passages could exceed the chunk size, and closure bodies were cut mid-statement. Run `build --force` once to re-chunk an existing index.
- `impact` missed some changed lines: a line inserted inside a macro call or a blank line inserted inside a body now seeds the enclosing declaration, and a syntax error on the next line no longer leaves the insertion unmapped.
- `find` matches a Python module by its module name, `find __init__` no longer lists every module, and free functions are stored with the kind `function`.
- Duplicate groups that differ only in symbol kind are reported separately, and `status` shows each duplicate definition's kind.
- `similar --mutual` refuses a cursor whose page cannot advance.
- A Python build with scip-python no longer depends on pip. Before, scip-python listed packages with the first `pip` on `PATH`, so a build in an environment without pip, such as one that uv creates, could fail or resolve against another interpreter's packages. c10r now gives scip-python the package list of the environment it chose.
- `hooks install` and `doctor` recognize the hook files that prek 0.6.1 writes. Before, `hooks install` kept prek 0.6.1's file as a hook of its own, so prek's hooks ran twice on every event, and `doctor` reported the refresh hooks as unverified.

## [0.1.1] - 2026-09-08

### Documentation

- Document how releases are cut and published

## [0.1.0] - 2026-09-08

### Added

- Add Rust structural spine (identity, join, graph, CLI)
- Harden calibration across identity, join, and store
- Add dependents query, contract dependency edges
- Split duplicate symbols and attribute refs by locality
- Add Python semantic backend via scip-python
- Align Python module refs and scope-resolve same-document twins
- Attribute alias, self-name, marker, and dotted module refs
- Attribute Rust range, tuple-field, and path-keyword refs
- Persist chunk tiers with get/trace detail
- Align command surface with bounding and new commands
- Add diff-seeded impact command and commit hook
- Add convention-classified tests relation
- Refuse to write to or delete unrecognized databases
- Order dependents by structural importance
- Find code by meaning and by similarity
- Skip a build whose index already describes the workspace
- Embed each passage as bounded chunks
