---
title: Getting started
---

Objective: index your Rust or Python project, then use the index to find a function, read its source, check what depends on it, and find code by describing what it does.

You need [c10r and your language indexer installed](../how-to/install.md).
Examples use Flask (Python) and ripgrep (Rust); run the commands in your own project.

## 1. Build an index

Open your project directory and run `c10r doctor`:

```text
rust-analyzer  present      rust-analyzer 1.95.0 (59807616 2026-04-14)
scip-python    present      0.6.6
ty-scip        present      (optional) ty-scip 0.1.0
hooks:
  post-commit  not installed  fix: c10r hooks install
  post-rewrite  not installed  fix: c10r hooks install
  post-checkout  not installed  fix: c10r hooks install
  post-merge  not installed  fix: c10r hooks install
```

Check that `rust-analyzer` says `present` for Rust, or `scip-python` for Python.
You can ignore the other language's row.
If the other language's indexer is missing, `doctor` exits with code 5, but your build still works.
The [hooks](../how-to/keep-current.md) are optional.

Build with `c10r build --language LANGUAGE`.
Use `rust` for Rust or `python` for Python.

For example, in ripgrep:

```sh
c10r build --language rust
```

For Python, c10r reads your imports through your project's Python environment, so it can tell your own code apart from installed packages.
It uses the environment in `$VIRTUAL_ENV`, or else a `.venv` or `venv` directory in your project.
Before you build, deactivate any other project's environment, and activate your project's:

```sh
source .venv/bin/activate
c10r build --language python
```

If another project's environment is active, answers can miss uses of your own code.
To name the environment instead of activating it, add `--environment PATH`, for example `--environment .venv`.

A successful build ends with a `built:` line.

The build writes the index to `.c10r/index.db` in your project.
c10r can rebuild the index from your code at any time, so add `.c10r/` to your project's `.gitignore`.

## 2. Check the index

Run `c10r status`.
For example, in Flask:

```sh
c10r status
```

```text
workspace: flask
analyzer: scip-python 0.6.6
freshness: fresh
...
```

`freshness: fresh` means the index matches your code.
If it says `stale`, your code, your indexer, or your active Python environment changed after the build: run the build again.
If the build failed, see [Troubleshooting](../how-to/troubleshooting.md).

## 3. Find a function

Choose a function in your project and search for part of its name: `c10r find FRAGMENT`.
A symbol is a named code element, such as a function, class, or variable.
For example, in Flask:

```sh
c10r find url_for
```

```text
scip-python 0.6.6 · fresh
8 results
  flask::flask::flask::app::Flask::url_for  url_for  at src/flask/app.py:1003:9
  flask::flask::flask::helpers::url_for  url_for  at src/flask/helpers.py:195:5
...
```

An identity is the full name c10r gives a symbol to distinguish it from other symbols.
Copy the identity from the row you want.
A short name, a dotted Python name, or the full identity all work; use the full identity when a name matches several symbols.

## 4. Read its source

Use `c10r get SYMBOL --detail body`.
In Flask, the dotted name `flask.helpers.url_for` selects the identity shown above:

```sh
c10r get flask.helpers.url_for --detail body
```

```text
scip-python 0.6.6 · fresh
flask::flask::flask::helpers::url_for  url_for  [function]
def url_for(
    endpoint: str,
    *,
    _anchor: str | None = None,
    _method: str | None = None,
    _scheme: str | None = None,
    _external: bool | None = None,
    **values: t.Any,
) -> str:
    """Generate a URL to the given endpoint with the given values.

    This requires an active request or application context, and calls
    :meth:`current_app.url_for() <flask.Flask.url_for>`. See that method
    for full documentation.

    :param endpoint: The endpoint name associated with the URL to
        generate. If this starts with a ``.``, the current blueprint
        name (if any) will be used.
    :param _anchor: If given, append this as ``#anchor`` to the URL.
    :param _method: If given, generate the URL associated with this
        method for the endpoint.
    :param _scheme: If given, the URL will have this scheme if it is
        external.
    :param _external: If given, prefer the URL to be internal (False) or
        require it to be external (True). External URLs include the
        scheme and domain. When not in an active request, URLs are
        external by default.
    :param values: Values to use for the variable parts of the URL rule.
        Unknown keys are appended as query string arguments, like
        ``?a=b&c=d``.

    .. versionchanged:: 2.2
        Calls ``current_app.url_for``, allowing an app to override the
        behavior.

    .. versionchanged:: 0.10
       The ``_scheme`` parameter was added.

    .. versionchanged:: 0.9
       The ``_anchor`` and ``_method`` parameters were added.

    .. versionchanged:: 0.9
       Calls ``app.handle_url_build_error`` on build errors.
    """
    return current_app.url_for(
        endpoint,
        _anchor=_anchor,
        _method=_method,
        _scheme=_scheme,
        _external=_external,
        **values,
    )
```

The answer has three parts:

- The first line names the indexer that built the index and says whether the index matches your code (`fresh`).
- The second line gives the symbol's identity, its short name, and its kind (`[function]`).
- The rest is the symbol's source code, from its definition to its last line.

`get` shows up to 100 lines of source.
For a longer symbol, the answer says that it cut the source, and `--max-lines 0` shows all of it.

## 5. Check what depends on it

Use `c10r trace SYMBOL --relation dependents`.
Dependents are code elements that use the selected symbol, directly or through other code.
For example, in ripgrep:

```sh
c10r trace 'ripgrep::ripgrep+bin.rg::search::search_path' --relation dependents
```

```text
...
dependents: depth_bound=1 horizon=20 reach=extends beyond bound
1 detailed
  ripgrep::ripgrep+bin.rg::search::impl::SearchWorker<W>::search_path  search_path  crates/core/search.rs:342:8 at distance 1 via uses
beyond bound
  2 at distance 2 via uses
...
```

The `detailed` list gives individual dependents within the requested depth.
The `beyond bound` group counts dependents farther away, without listing them individually.
Use `c10r trace SYMBOL --relation dependents --depth N` to list dependents up to N relationships away.
In ripgrep, that is `c10r trace 'ripgrep::ripgrep+bin.rg::search::search_path' --relation dependents --depth 2`.
The list holds the uses c10r confirmed from your code.
Before you delete or rename a symbol, also check for uses that only happen while the program runs; see [Understanding results](../explanation/read-answers.md#does-an-answer-list-every-use).

## 6. Search by description

Use `c10r search 'DESCRIPTION'` when you do not know a name.
For example, in Flask:

```sh
c10r search 'load configuration from a file'
```

```text
...
25 results
  flask::flask::flask::config::Config::from_file  from_file  [method] at src/flask/config.py:256:9
...
```

Read a candidate's source to decide whether it fits your task.
Next, [connect an AI agent](first-agent.md) or [keep the index current](../how-to/keep-current.md).
