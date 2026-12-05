---
title: How c10r works
---

c10r answers questions about your code from an index, which it stores next to your code and updates when your code changes.
Reading the index takes milliseconds, so you and your agent can ask many questions without searching the whole project each time.

## The index

`c10r build` analyzes a Rust or Python project and writes a knowledge graph of its code to `.c10r/index.db` in the project directory.
The graph records each named code element, such as a function, class, or variable, with its location and source.
It also records how the elements connect: which code calls or refers to which, what imports what, and which types implement which.

The index describes your code as it was when c10r last processed it.
When your code changes, answers say `stale` until c10r processes it again, either when you run `c10r build` or through the Git hooks.
See [Keep the index current](../how-to/keep-current.md).

The index is a local file that c10r can rebuild from your code at any time, so it does not belong in version control.
Add `.c10r/` to your project's `.gitignore`.

## The language indexers

c10r uses each language's own analysis tool, an indexer, to find out which definition each name refers to.
Rust uses rust-analyzer.
Python uses scip-python, which reads imports through your project's Python environment.
The indexer is the reason c10r can tell two functions with the same name apart, and can list the real callers of a function instead of every line that contains its name.

The indexer analyzes your code without running it.
A use that is only decided while the program runs, such as a function looked up by a string, is not in the graph.
See [Understanding results](read-answers.qmd#does-an-answer-list-every-use).

## Search by meaning

`search` and `similar` use a small model to rank code by meaning, so you can find code when you do not know its name.
The model is built into c10r, so search runs on your machine with no network.
