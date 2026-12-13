---
title: Installation
---

Install c10r and the language indexer for your project.
c10r runs on macOS and Linux; it does not support Windows.

Prerequisites:

- [rustup](https://rustup.rs) for Rust indexing or source builds.
- [Node.js and npm](https://nodejs.org/) for the default Python indexer.
- [uv](https://docs.astral.sh/uv/getting-started/installation/) for the PyPI install and the MCP server.

## Install c10r

Install c10r with uv:

```sh
uv tool install silent-cartographer
```

This installs the `c10r` command.
It also installs `silent-cartographer` as a second name for it, so `uvx silent-cartographer` runs c10r without installing it.

Ready-built c10r is available for Macs with Apple silicon and for Linux on Intel, AMD, or ARM processors.
On an Intel Mac, or on Linux with another processor, uv reports that it found no matching package.
Build c10r from source with Cargo instead, replacing `RELEASE_TAG` with a c10r release tag:

```sh
cargo install --git https://github.com/ahgraber/silent-cartographer --tag RELEASE_TAG --locked
```

If you do not use uv, download c10r from the [releases page](https://github.com/ahgraber/silent-cartographer/releases), extract it, and put `c10r` on your `PATH`.

To build from a clone of the repository:

```sh
cargo build --release
cargo install --path . --locked
```

Source builds download the search model and include it in the binary.
To check the install, run `c10r --version`.

## Install your language indexer

For Rust:

```sh
rustup component add rust-analyzer
```

For Python:

```sh
npm install -g @sourcegraph/scip-python
```

The Python indexer reads your imports through your project's environment, such as a `.venv` directory, so install your project's dependencies there before you build.

::: {.callout-note}
For the optional ty-scip indexer, see [indexer selection and limits](../../docs/commands/build.md#python-indexer).
:::

Continue with [Getting started](../tutorials/first-project.qmd) or [Connect an AI agent](../tutorials/first-agent.md).

## Upgrade or remove

For a uv install, upgrade with `uv tool upgrade silent-cartographer` and remove with `uv tool uninstall silent-cartographer`.
For a Cargo install, repeat the install command with the new tag to upgrade, and remove with `cargo uninstall silent-cartographer`.
For a downloaded binary, replace or remove the executable.
If you use the MCP server, upgrade it at the same time; see [Connect an AI agent](../tutorials/first-agent.md).

For setup or upgrade errors, see [Troubleshooting](troubleshooting.md).
