---
title: Check what a change affects
---

Before changing a function, check its users and tests to find what could break.
Prerequisite: [an indexed project](../tutorials/first-project.md); Git is needed for diff checks.
Examples use ripgrep (Rust); run the commands in your own project.

## Check a function's dependents

When you change what a function accepts, returns, or does, the code that uses it can break.
That code is the function's dependents.
Some dependents call the function directly; others call code that calls it, so a change can spread further than the callers you can see.
Check the dependents before you change a function, so you know which code to update and to test.

Use `c10r trace SYMBOL --relation dependents`.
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

Each dependent shows its distance from your function.
Distance 1 calls or imports your function directly, so check each one against your change.
Distance 2 uses a distance-1 dependent, and so on.
The `beyond bound` group counts the farther dependents, which shows how far a change can spread.
Here, `SearchWorker::search_path` calls `search_path` directly, and 2 more functions depend on it through `SearchWorker::search_path`.

To list the farther dependents, add `--depth N`, for example `--depth 2`.
The list holds only the uses c10r confirmed; see [Understanding results](../explanation/read-answers.md#does-an-answer-list-every-use) for uses it cannot confirm.

## Find the tests for a function

After you change a function, run the tests that exercise it, to find out quickly whether you broke it.
If no test calls the function, add a test before you change it, so you can tell whether the change keeps its behavior.

Use `c10r trace SYMBOL --relation tests` to list the places in test code that call or refer to the function.
For example, in ripgrep:

```sh
c10r trace 'ripgrep::grep-searcher::searcher::impl::BinaryDetection::quit' --relation tests
```

```text
...
6 results
  ripgrep::grep-searcher::searcher::impl::BinaryDetection::quit  quit  at crates/printer/src/json.rs:937:48 in ripgrep::grep-printer::json::tests::binary_detection
...
```

Each result names the test that refers to the function, after `in`.
Here, the test `binary_detection` in `crates/printer/src/json.rs` uses `BinaryDetection::quit`, so run it after you change `quit`.

c10r recognizes test code by its location and name: files and directories such as `tests/` and `test_*.py` in Python, and `#[test]` functions and `#[cfg(test)]` modules in Rust.
The list holds direct references only.
A test that reaches your function through other code appears in the function's dependents, at distance 2 or more.

## Check a Git change

For your uncommitted change, run:

```sh
c10r impact
```

To compare against a revision, use `c10r impact REVISION`.
For example, in ripgrep:

```sh
c10r impact HEAD~5
```

```text
...
impact: mode=range base=79a23e0841ae84ef9b99c446052c8e6063a198bd exactness=approximate
...
18 seeds
...
dependents: depth_bound=1 horizon=20 reach=extends beyond bound
25 detailed
...
```

If the answer says `approximate`, follow its [recovery recipe](../../docs/commands/impact.md#the-answer) to rebuild at the change's base revision.
