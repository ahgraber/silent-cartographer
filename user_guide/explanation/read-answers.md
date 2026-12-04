---
title: Understanding results
---

A c10r answer is only useful when it accurately answers your query.
This means it must be correct, and it must represent the current state of your codebase.
Acting on a wrong or outdated answer can mean editing the wrong line, deleting a function that is still in use, or giving up on code that exists.
Each answer tells you how current and how complete it is, so you can judge how far to trust it.

## Is the answer current?

The first line of every answer names the indexer and says whether the index still matches your code:

```text
scip-python 0.6.6 · fresh
```

`fresh` means nothing has changed since the build.
`stale` means the code, the indexer, or the Python environment changed after the build.
A stale answer describes the code as it was, so its line numbers can point at the wrong place in the current file.

For Python, c10r compares the index against the environment that is active when you run the query.
Build and query with your project's environment active.
If you build with another project's environment, answers can say `fresh` and still miss uses of your own code; see [Troubleshooting](../how-to/troubleshooting.md#your-own-code-has-too-few-uses-python).

A stale answer also gives the exact command that rebuilds its index:

```text
scip-python 0.6.6 · stale (content changed)
refresh: c10r build '/path/to/project' --db='/path/to/project/.c10r/index.db' --workspace='project' --language=python
```

Run the `c10r build` command, then ask again.
To keep the index current without doing this by hand, see [Keep the index current](../how-to/keep-current.md).

## Does an answer list every use?

It depends on the question.

If `find` returns nothing, no symbol in the index has that name.
That answer is definite.

`references`, `dependents`, and `tests` list the uses that c10r confirmed.
c10r builds its knowledge graph by analyzing the text of your code, without running it.
A use that is only decided while the program runs is not confirmed, such as:

- a call on a value whose type is only known at runtime, such as a test fixture or an untyped function parameter
- a function that a framework calls for you, such as a route handler
- a name looked up from a string, as in `getattr(obj, "save")`

An unconfirmed use still breaks if you delete or rename the symbol.
So before you delete or rename a symbol, check for unconfirmed uses, even when the answer is empty:

1. Run `c10r trace SYMBOL --relation references` and read its `unresolved` list.
   It lists the calls with the same name that c10r could not link to a definition.
2. Search for the name as text, for example with `grep -rn NAME .`, to find it in strings, templates, and configuration files, which c10r does not index.
3. If neither step finds a use, the symbol is likely unused.
   Run your tests after you remove it.

For example, in Flask, `c10r trace flask.app.Flask.test_client --relation references` confirms 34 calls of `Flask.test_client`, and its `unresolved` list shows 19 more calls, such as `app.test_client()`:

```text
...
unresolved: 5 of 19 calls named test_client have no resolved target (each may or may not call this symbol)
  app.test_client  at examples/javascript/tests/conftest.py:15:16 in flask::flask::examples::javascript::tests::conftest::client
  app.test_client  at examples/tutorial/tests/conftest.py:38:16 in flask::flask::examples::tutorial::tests::conftest::client
  app.test_client  at tests/conftest.py:68:16 in flask::flask::tests::conftest::client
  ...
```

pytest passes `app` into each test when the tests run, so c10r cannot tell that `app` is a `Flask`.
These are real uses, and deleting `test_client` would break every one of those tests.

## How much should I trust a ranked result?

`search` and `similar` rank candidates by estimated similarity in meaning.
The top result is the closest match the model found, which may or may not be the code you need.
Read the top few candidates.
If none fits, describe the code differently and search again; the code you want may use other words than yours.

`clones` is different.
Its results are facts: the listed code has the same sequence of tokens.
Same tokens do not always mean same behavior, because a decorator or attribute can change what the code does.
Compare the copies before you merge them.

## Is this the whole answer?

Answers are kept short so they fit in an agent's context.
Most commands return up to 25 results, and source code is cut after a set number of lines.
To get more:

- `--limit N` returns more results.
- `--cursor TOKEN` returns the next page, using the token from the previous answer.
- `--max-lines N` shows more source lines.
- `--depth N` lists dependents further away, which a `dependents` answer counts in its `beyond bound` group.

See [common flags](../../docs/commands/common.md) for the details.
