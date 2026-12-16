# silent-cartographer

silent-cartographer gives coding agents, and the people who work with them, a map of a codebase.
Its command is `c10r`, short for "cartographer" in the same manner as "kubernetes" becomes "k8s" or "internationalization" becomes "i18n".

## Why c10r

Coding agents, limited by their context windows, cannot maintain a comprehensive mental map of a codebase.
This limitation leads to obvious failure modes: task myopia and search inefficiency.

Since an agent is only familiar with the files it is working on, it may duplicate functionality or add sprawl, make unintentionally breaking changes, or make conflicting architectural decisions.
Since the agent does not innately know what else depends on the code it changes, it fails to assess the blast radius and implications of its decisions and changes.

When navigating the codebase, the agent searches with grep (or ripgrep), which return every line that matches, in arbitrary, unsorted order.
On a large codebase, one search can fill a substantial portion of the available context window with irrelevant or distracting mentions, leading to high token utilization, premature compaction, and off-target focus.

## Mapping the codebase

c10r indexes a Rust or Python project once, creating a persistent codebase knowledge graph.
It uses the language's own analysis tools, to parse and trace object definitions and utilization.
Then you and your agent can ask:

- Where is this function defined, and where is it used?
  `c10r` provides the exact definition and its real references, not every line that contains the name.
- What could break if I change it?
  `c10r` provides the code that depends on it, the tests that reference it, and the code a Git diff could affect.
- How does this code fit together?
  `c10r` provides what contains it and what imports it.
- Where is the code that does X?
  `c10r` provides ranked candidates when you do not know the name.

For example, before you rename a function, `c10r trace NAME --relation dependents` lists the code that uses it.

Answers come back in milliseconds and are small enough to hand to an agent.
Each answer says where it came from and whether the index is current, so you know how far to trust it.
c10r runs on your machine and needs no network.

The goal: an agent trusts c10r enough to stop grepping.

## Install

c10r runs on macOS and Linux; it does not support Windows.
Install it with [uv](https://docs.astral.sh/uv/getting-started/installation/):

```sh
uv tool install silent-cartographer
```

See [Installation](https://ahgraber.github.io/silent-cartographer/user-guide/how-to/install.html) for other platforms, source installs, and language indexers.

## Quick start

Run these in your project directory:

```sh
c10r doctor                                 # your language's indexer must say "present"
c10r build --language rust                  # or --language python
c10r find NAME                              # find symbols whose name contains NAME
c10r get SYMBOL --detail body               # read a symbol's source
c10r trace SYMBOL --relation dependents     # list the code that uses it
```

A successful build ends with a `built:` line.
For example, `c10r find url_for` in Flask prints:

```text
scip-python 0.6.6 · fresh
8 results
  flask::flask::flask::app::Flask::url_for  url_for  at src/flask/app.py:1003:9
  flask::flask::flask::helpers::url_for  url_for  at src/flask/helpers.py:195:5
  flask::flask::tests::test_basic::test_url_for_passes_special_values_to_build_error_handler  test_url_for_passes_special_values_to_build_error_handler  at tests/test_basic.py:1409:5
  flask::flask::tests::test_helpers::TestUrlFor::test_url_for_with_alternating_schemes  test_url_for_with_alternating_schemes  at tests/test_helpers.py:131:9
  flask::flask::tests::test_helpers::TestUrlFor::test_url_for_with_anchor  test_url_for_with_anchor  at tests/test_helpers.py:103:9
  flask::flask::tests::test_helpers::TestUrlFor::test_url_for_with_scheme  test_url_for_with_scheme  at tests/test_helpers.py:110:9
  flask::flask::tests::test_helpers::TestUrlFor::test_url_for_with_scheme_not_external  test_url_for_with_scheme_not_external  at tests/test_helpers.py:120:9
  flask::flask::tests::test_helpers::TestUrlFor::test_url_for_with_self  test_url_for_with_self  at tests/test_helpers.py:164:9
```

[Getting started](https://ahgraber.github.io/silent-cartographer/user-guide/tutorials/first-project.html) walks through each step.

## Commands

See the [command reference](https://ahgraber.github.io/silent-cartographer/docs/commands/).

## Exit codes

See [Troubleshooting](https://ahgraber.github.io/silent-cartographer/user-guide/how-to/troubleshooting.html#exit-codes).

## MCP server

The separate `silent-cartographer-mcp` package, whose command is `c10r-mcp`, lets AI agents call c10r as tools.
[Connect an AI agent](https://ahgraber.github.io/silent-cartographer/user-guide/tutorials/first-agent.html) using Claude Code, pi, or another MCP app.

Install it with `uv tool install silent-cartographer-mcp`.
When `c10r` is missing or is a release with different commands, the agent can install the matching release with the `install_c10r` tool.
The `install_hooks` and `install_skill` tools install the refresh hooks and the c10r agent skill.

`c10r skill install` writes the agent skill, which tells an agent when to use c10r, to `.agents/skills/c10r/` in your repository.

The server runs every `c10r` command without `VIRTUAL_ENV`.
A server shared by several projects cannot tell which project an inherited environment belongs to.
`c10r` then chooses each Python workspace's environment from the project's own configuration, a `.venv` or `venv` directory, or the environment its index was last built against; see [Python environment](https://github.com/ahgraber/silent-cartographer/blob/main/docs/commands/build.md#python-environment).
A workspace with none of these needs one `c10r build --environment <PATH>` from a terminal.

### Server failures

See [MCP startup failures](https://ahgraber.github.io/silent-cartographer/user-guide/how-to/troubleshooting.html#mcp-startup-failures).

## Releasing

Maintainers: see [RELEASING.md](https://github.com/ahgraber/silent-cartographer/blob/main/RELEASING.md) for how to cut and publish a release.

## Embedded model credit

Semantic search uses [`potion-code-16M-v2`](https://huggingface.co/minishlab/potion-code-16M-v2), a static code-embedding model by [The Minish Lab](https://minish.ai/), redistributed under the MIT License (see `models/potion-code-16M-v2.LICENSE`).
Inference runs through [`model2vec-rs`](https://github.com/MinishLab/model2vec-rs); vectors are stored with [`sqlite-vec`](https://github.com/asg017/sqlite-vec).

## AI disclosure

This project uses spec-driven development so that AI coding assistance works from [written specifications](https://github.com/ahgraber/silent-cartographer/tree/main/.specs).
For more information, see the `sdd-*` family of [ahgraber/skills](https://github.com/ahgraber/skills).
