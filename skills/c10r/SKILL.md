---
name: c10r
description: Answer code-navigation questions about a Rust or Python repository from a prebuilt symbol graph instead of text search. Use when you need where a symbol is defined or used, what depends on a symbol before you change it, what a Git diff could affect, how a type or module is structured, or where code that does a described thing lives.
---

# c10r

c10r answers questions about a Rust or Python repository from an index it builds with each language's compiler-grade indexer.
The index holds the definitions, the resolved references between symbols, the containment of symbols in modules and types, and a semantic search index over the code.

## When to use c10r instead of text search

Use c10r when the answer depends on what a name resolves to.
Text search finds every string that matches; c10r finds the symbol and the code that refers to that symbol, and leaves out other symbols with the same name.

Use text search for strings that are not symbols: log messages, configuration keys, comments, and files c10r does not index.
c10r does not see calls by a framework, calls through a string lookup, or code generated at run time.
An empty answer from c10r means that no resolved reference was recorded, not that none exists.

## Before you ask

Build the index once from the repository root:

```sh
c10r build
```

Later queries refresh nothing.
If `c10r status` reports the index as stale, run `c10r build` again.
For a Python repository, read [references/environments.md](references/environments.md) before you reason about which installed packages the index resolves against.

## Which command answers which question

| Question                                            | Command                                                                            |
| --------------------------------------------------- | ---------------------------------------------------------------------------------- |
| Where is this symbol defined?                       | `c10r get <name>`                                                                  |
| Where is this symbol used?                          | `c10r trace <name> --relation references`                                          |
| What depends on this symbol before I change it?     | `c10r trace <name> --relation dependents`                                          |
| What could this Git diff affect?                    | `c10r impact` (working tree), `c10r impact --staged`, or `c10r impact A..B`        |
| How is this code structured?                        | `c10r trace <name> --relation contains`, then `c10r get <name> --detail interface` |
| Where is code that does a described thing?          | `c10r search "<description>"`                                                      |
| Which symbols have a name that contains a fragment? | `c10r find <fragment>`                                                             |

`<name>` can be a short name, a qualified name, or a position with `c10r get --at path:line`.
When a short name matches several symbols, the answer lists them; repeat the command with the qualified name.
Add `--json` to any query for a structured answer.

## Installing this skill

`c10r skill` prints this file.
`c10r skill install` writes this skill, with its reference files, to `.agents/skills/c10r/` at the repository root, and can link it into `.claude/skills/` for Claude Code.
