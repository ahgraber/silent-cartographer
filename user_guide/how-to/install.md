---
title: Installation
---

Install c10r and the language indexer for your project.

Prerequisites:

- A Rust or Python project.
  For Python, c10r reads imports through the project's own environment, such as a `.venv` directory with the project's dependencies installed.
- [rustup](https://rustup.rs) for Rust indexing or source builds.
- [Node.js and npm](https://nodejs.org/) for the default Python indexer.
- [uv](https://docs.astral.sh/uv/getting-started/installation/) for uv installs and the MCP server.

## Install c10r

Use the prebuilt binary unless you need to build a specific source version.
Download the binary for your operating system from the [releases page](https://github.com/ahgraber/silent-cartographer/releases).
Extract it and put `c10r` on your `PATH`.

For a source install, replace `RELEASE_TAG` with a c10r release tag.
Choose uv:

```sh
uv tool install 'git+https://github.com/ahgraber/silent-cartographer@RELEASE_TAG'
```

Or Cargo:

```sh
cargo install --git https://github.com/ahgraber/silent-cartographer --tag RELEASE_TAG --locked
```

From an existing clone:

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

::: {.callout-note}
For the optional ty-scip indexer, see [indexer selection and limits](../../docs/commands/build.md#python-indexer).
:::

Continue with [Getting started](../tutorials/first-project.qmd) or [Connect an AI agent](../tutorials/first-agent.md).

## Upgrade or remove

For an archive install, replace or remove the executable.
For uv or Cargo, repeat the install command with the new tag to upgrade.
Remove with `uv tool uninstall silent-cartographer` or `cargo uninstall silent-cartographer`, matching your install route.

For setup or upgrade errors, see [Troubleshooting](troubleshooting.md).
