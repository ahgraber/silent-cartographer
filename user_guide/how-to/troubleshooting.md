---
title: Troubleshooting
---

Find the message or problem you see, then follow its fix.
Examples use Flask (Python); run the commands in your own project.

## Build and query problems

| Message or exit code                 | What to do                                                                                                          |
| ------------------------------------ | ------------------------------------------------------------------------------------------------------------------- |
| Command not found                    | Check that the c10r executable is on your `PATH`.                                                                   |
| Indexer/setup failure (exit 5)       | Run `c10r doctor` and check your language's row; follow its install hint.                                           |
| `no index found at`                  | Run from your project directory, check `--db`, or [build an index](../tutorials/first-project.qmd#build-an-index).  |
| Incompatible index (exit 4)          | Your c10r version cannot read this index. [Build it again](keep-current.md#rebuild-by-hand); the build replaces it. |
| `stale (content changed)`            | Run the answer's `refresh` command.                                                                                 |
| `is not a c10r index store` (exit 6) | Check `--db`; do not overwrite an unrelated file.                                                                   |

::: {.callout-note}
`doctor` exits 5 when either rust-analyzer or scip-python is missing.
A missing indexer for another language does not prevent your build.
:::

## Your own code has too few uses (Python)

You may see one of these:

- `references` or `tests` lists few or no uses of a function that your code clearly calls.
- A name from your own package matches two symbols, and one of them is marked `(external)`.

c10r reads your imports through a Python environment.
It uses your project's `.venv` or `venv` directory, and uses the activated environment in `$VIRTUAL_ENV` only when your project has neither.
So if your project has no environment of its own, and another project's environment was active at the first build, c10r uses that environment, and later builds keep it.
If that environment has your package installed, c10r links your imports to the installed copy.
Uses of your own code are then recorded against that copy, marked `(external)`, and are missing from answers about your code.

To fix it, build again and name your project's environment; later builds keep the one you name:

```sh
c10r build --language python --environment PATH
```

## A name matches more than one symbol

When the answer says `ambiguous`, the name you gave belongs to more than one symbol, and c10r does not guess which one you mean.
It lists each match with its full identity.
For example, in Flask, `url_for` is both a function in `flask.helpers` and a method of the `Flask` class:

```sh
c10r get url_for
```

```text
scip-python 0.6.6 · fresh
ambiguous: 2 candidates
  flask::flask::flask::app::Flask::url_for  url_for  [method]
  flask::flask::flask::helpers::url_for  url_for  [function]
```

Choose the symbol you mean, and run the command again with its identity, or with a longer name that matches only that symbol:

```sh
c10r get flask.helpers.url_for
```

## MCP startup failures

| Message or problem                           | What to do                                                                                                                        |
| -------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------- |
| `binary_missing` on every tool call          | Call `install_c10r`, or set `C10R_BINARY` to the installed executable's absolute path.                                            |
| `surface_mismatch` on every tool call        | The binary and server expect different commands or options. Call `install_c10r`. Rebuilding the index will not fix this.          |
| `install_c10r` refuses and names a binary    | That `c10r` was not installed by `uv tool install`, or `C10R_BINARY` names it. Upgrade it the way you installed it, or remove it. |
| `is not an existing directory`               | Point the server's `--workspace` to your project directory.                                                                       |
| `Refusing:` on a build or hook call          | Approve the operation when your app asks, or run the command in a terminal.                                                       |
| Build times out (message depends on the app) | Build in a terminal, then retry the query.                                                                                        |

Each server release works with one `c10r` release, and `install_c10r` installs that release.
See [agent setup](../tutorials/first-agent.md#install-the-server).

## Exit codes

| Code | Meaning                                                                                    |
| ---- | ------------------------------------------------------------------------------------------ |
| 0    | Success, including a successful query with no results.                                     |
| 1    | Operational failure.                                                                       |
| 2    | Invalid arguments or options.                                                              |
| 3    | Index missing at the specified (or default) path.                                          |
| 4    | Incompatible index schema; schema version is not supported by your installed c10r version. |
| 5    | Language indexer is missing or unresponsive or other setup failure.                        |
| 6    | Target is not recognized as c10r's store.                                                  |
