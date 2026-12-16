# c10r build

Build or refresh the index for a workspace.

```sh
c10r build              # index the current directory
c10r build ../other     # index another workspace root
c10r build --force      # replace the stored index with a new one, after confirmation
c10r build --force --yes  # the same, without the question
```

## Arguments

| Argument | Default | Meaning                     |
| -------- | ------- | --------------------------- |
| `ROOT`   | `.`     | The workspace root to index |

## Options

| Flag                                      | Default                                       | Meaning                                                                                                   |
| ----------------------------------------- | --------------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| `--language <rust\|python>`               | from the project manifest                     | Which backend to build with                                                                               |
| `--rust-analyzer <PATH>`                  | `rust-analyzer`                               | Path to the `rust-analyzer` executable                                                                    |
| `--python-indexer <ty-scip\|scip-python>` | none                                          | Which Python indexer to build with; see [Python indexer](#python-indexer)                                 |
| `--environment <PATH>`                    | see [Python environment](#python-environment) | An explicit interpreter environment; meaningful for the Python backend                                    |
| `--force`                                 | off                                           | Build even when the stored index already describes the workspace; see [Forcing a build](#forcing-a-build) |
| `--yes`                                   | off                                           | Answer yes to the question `--force` asks; accepted only with `--force`                                   |
| `--chunk-size <TOKENS>`                   | `512`                                         | Bound on the whole text embedded per chunk, the passage header included                                   |
| `--chunk-overlap <TOKENS>`                | `64`                                          | Overlap between adjacent chunks of one passage; must be smaller than the chunk size                       |

With no `--language`, the workspace's manifest decides: `Cargo.toml` selects rust, `pyproject.toml` selects python.
If both are present, `--language` is required.

See [common flags](common.md#shared-flags) for `--db`, `--workspace`, `--json`, and `--color`.

## Python indexer

`--python-indexer` has no default value.
Without it, a build uses the indexer recorded in the existing store at `--db`, and scip-python when no store exists.
A store built with ty-scip keeps using ty-scip on later builds without the option, including builds run by refresh hooks and by the MCP server.
To switch indexers, pass the option again.
The build then rebuilds the store with the other indexer.
On a Rust workspace, the option is a usage error.

A build never falls back to the other indexer.
If the selected indexer is missing, or does not answer its version probe within the probe bound, the build refuses with the indexer/setup exit code.
The refusal names the indexer and gives its install command.
The existing store is not changed.

c10r reads both position encodings the SCIP schema defines, `typed_range` and `range`.
An occurrence whose position cannot be read in either encoding counts as `unreadable_position` in the build's accounting.
If the index holds occurrences and none has a readable position, the build fails, names the indexer, and leaves the existing store unchanged.

| Indexer       | Install command                           |
| ------------- | ----------------------------------------- |
| `ty-scip`     | `uv tool install ty-scip`                 |
| `scip-python` | `npm install -g @sourcegraph/scip-python` |

ty-scip refuses a workspace when a project file has no importable module name.
The build then fails, names the file, and gives the remedy.
No partial index is stored, and c10r never excludes files on your behalf.

- For a file that starts with PEP 723 inline script metadata (`# /// script`), set `exclude-scripts = true` under `[src]` in `ty.toml`, or under `[tool.ty.src]` in `pyproject.toml`.
- For any other such file, for example one under a directory whose name is not a Python identifier such as `test-examples/`, add its path, relative to the project root, to `exclude` in the same section.
  The refusal prints that relative path.

ty-scip records no references into third-party packages.
Answers built with ty-scip contain no edges to third-party targets.
The scip-python indexer records them.

## Python environment

A Python index resolves the workspace's imports against one interpreter environment.
The build takes the first of these sources that names one:

1. The environment the selected indexer's project configuration declares.
   For scip-python, that is `venvPath` and `venv` together, as scip-python reads its own configuration.
   Walking up from the workspace root, the first directory that has a `scip-pyrightconfig.json` or a `pyrightconfig.json` supplies the file, and `scip-pyrightconfig.json` comes first in a directory.
   Only when no directory has either file is the nearest `pyproject.toml` read, through its `[tool.scip]` table when it has one, and otherwise through its `[tool.pyright]` table.
   For ty-scip, that is `python` in `[environment]` of a `ty.toml`, or in `[tool.ty.environment]` of a `pyproject.toml` that has a `[tool.ty]` table, in the nearest directory at or above the workspace root that has either file.
   When that directory has both files, only `ty.toml` is read.
   For either indexer, a leading `~` in the declared path is the home directory, and `$NAME` or `${NAME}` is the value of that environment variable, as ty reads `environment.python`.
   A declaration that names a variable that is not set is refused, so the variable must also be set where git hooks and the MCP server run c10r.
2. The `--environment` option.
3. A `.venv` directory in the workspace root, then a `venv` directory.
4. The environment the existing index was built against, while that path is still a directory.
5. The activated environment named by `$VIRTUAL_ENV`.

The indexer itself obeys a declaration, whatever environment c10r passes it, so the declaration comes first.
An `--environment` that names a different environment than the declaration is refused, as is a declared path, an `--environment` path, or a `$VIRTUAL_ENV` path that is not a directory.
A configuration file that does not parse is also refused.
When no source names an environment, the build refuses and lists the remedies.

An activated environment is the last source, because activation does not say which workspace it belongs to.
A build from a shell with another project's environment activated therefore still uses the workspace's own `.venv`.
An environment chosen once with `--environment`, in a workspace without its own, is kept by later builds without the option, including builds run by refresh hooks and by the MCP server.

Queries and [`status`](status.md) resolve the environment by the same rule, without the option, to judge whether it changed since the build.

The build's answer names the environment and the source that chose it.
The human answer prints one line:

```text
environment: /work/my-repo/.venv (workspace directory)
```

Under `--json`, the answer carries `"environment_inputs"`, a list with one entry for a Python build and an empty list for a Rust build:

```json
{
  "environment_inputs": [
    {
      "name": "interpreter_environment",
      "value": "/work/my-repo/.venv",
      "source": "workspace_directory"
    }
  ]
}
```

`source` is one of `project_declaration`, `option`, `workspace_directory`, `previous_build`, and `activated_environment`.
A build that finds the index already current names the environment too.

## Rebuilding is lazy

`build` compares the stored index against the workspace's sources, analyzer, declared environment, and chunk parameters.
For Python, the analyzer is the indexer the build selects, and the index is current only while that indexer is the recorded one at the recorded version.
If all match, it skips the code analysis, leaves the store untouched, and reports the index already current.
A commit that changed no indexed source returns in a fraction of a second.

Under `--json`, the answer carries `"rebuilt"`: `true` if the workspace was analyzed, `false` if the index was already current.

For Rust, the check also covers the Cargo manifests.
A change to a `Cargo.toml`, for example a renamed target, makes the next build rebuild.
A store built while the list of targets was unavailable is rebuilt by the next build.

Anything the check cannot confirm causes a build rather than a skip — an absent index, an older schema version, a store recorded for a different workspace, or unreadable metadata.
Use `--force` when you distrust the check itself.

## Forcing a build

`--force` skips the currency check and builds the index from scratch.
It replaces the stored index, so it asks for confirmation first.

- At a terminal, `build` asks `--force replaces the stored index at <path> with a new one built from scratch. Continue? [y/N]` on standard error and reads one line from standard input.
  The question is asked only when standard input and standard error are both terminals.
  `y` or `yes`, in any case, continues.
  An empty answer, any other answer, or end of input is no.
- `--yes` answers the question in advance.
  `--yes` without `--force` is a usage error.
- Without a terminal and without `--yes`, the build exits with the usage-error code and the message names `--yes`.
- A refresh hook never asks.

A forced build writes the new index to a temporary store beside the old one, `<store>.c10r-tmp-<pid>`, and renames it into place only when the build succeeds.
A build that fails or is interrupted leaves the old index in place.

Before it analyzes anything, a forced build over an existing index checks that the file system has free space for the second store: at least the size of the existing index plus 10%.
If there is less, the build exits with the general failure code.
The message names the bytes needed, the bytes available, and the store path, and suggests removing the index with [`cache clear`](cache.md) and building again.
No check runs when there is no index to replace.

When the store path is a symbolic link, `--force` keeps the link and replaces the index the link names.

Every build that goes ahead, forced or not, first removes leftover temporary stores in the store's directory.
A temporary store is removed only when the process named in its file name has exited and the file is recognized as a c10r index store; see [the index store](common.md#the-index-store).

Under `--json`, the answer carries `"replaced_store"`, the path of the replaced index, only when a forced build replaced one.
It carries `"removed_temporary_stores"`, a list of paths, only when a leftover was removed.
The human answer prints one line for each:

```text
replaced the index at .c10r/index.db
removed a leftover temporary store: .c10r/index.db.c10r-tmp-4242
```

## Files that change during a build

Analysis can take long enough for the workspace to change under it.
After writing the store, `build` discovers the sources a second time and compares them with the files it indexed.
A file edited, created, or deleted in between is reported, and the build still exits with success: the store describes the text that was indexed, and [`status`](status.md) reports it stale for those files.

Under `--json`, the answer always carries `"changed_during_build"`, a list of `{"document_path", "change"}` objects sorted by path, where `change` is `changed`, `added`, or `removed`.
The list is empty when nothing moved, and when the index was already current and nothing was analyzed.

```json
{
  "changed_during_build": [
    {
      "change": "changed",
      "document_path": "src/b.rs"
    },
    {
      "change": "added",
      "document_path": "src/f.rs"
    }
  ]
}
```

The human answer prints one line per file after the accounting line:

```text
built: aligned=0 (...) text_mismatch=0 semantic_only=0 duplicate_ambiguous=0 unreadable_position=0 syntax_only=0
changed during build: src/b.rs
added during build: src/f.rs
```

The list is not paged.
An edit that is reverted before the second pass is not reported, and the index then matches the files again.

## Undetermined units

A Rust identity names the package unit that a declaration belongs to; see [the canonical identity](common.md#the-canonical-identity).
When `build` cannot determine a unit, it labels the code as library code and reports why.
Under `--json`, the answer always carries `"undetermined_units"`, an object with two lists.
Both lists are empty when every unit was determined.
A build that finds the index already current repeats the lists of the build that wrote it, and the human answer repeats its warnings.

```json
{
  "undetermined_units": {
    "packages": [
      {
        "package": "libbin",
        "reason": "metadata_timeout"
      }
    ],
    "documents": [
      {
        "document_path": "src/old.rs",
        "reason": "no_target_loads_it"
      }
    ]
  }
}
```

A `packages` entry means the list of Cargo targets was unavailable for that package.
Its `reason` is one of:

| Reason             | Cause                                                                          |
| ------------------ | ------------------------------------------------------------------------------ |
| `metadata_timeout` | `cargo metadata` did not finish within the probe bound                         |
| `no_manifest`      | The workspace has no `Cargo.toml`; the build was forced with `--language rust` |
| `metadata_failed`  | `cargo metadata` failed; `detail` holds the first line of Cargo's error output |

A `documents` entry means no `mod` declaration in any Cargo target loads the file.
Its `reason` is always `no_target_loads_it`.

In both cases, the affected code is labeled as library code.
A reference between same-named items in different targets may point to the wrong one.
Run the build again, or fix the cause, to label each target's code.

The human answer prints one warning per entry after the accounting line:

```text
warning: could not determine the Cargo targets of package libbin, because `cargo metadata` did not finish within 10 s.
  Code in its binaries, tests, and examples is labeled as library code, so a reference between same-named items in different targets may point to the wrong one.
  Run `c10r build` again; if this repeats, run `cargo metadata --no-deps` in the workspace to see what is slow.
```

## Chunk parameters

The values a build ran with are stored with the index and reported by [`status`](status.md), and the currency check compares them.
Changing either re-derives every vector on the next build.

## See also

- [`hooks`](hooks.md) — refresh the index automatically when git changes the checked-out commit
- [`doctor`](doctor.md) — check that the language indexers are installed before building
