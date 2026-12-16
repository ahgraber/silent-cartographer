# Changelog

All notable changes to `c10r-mcp` are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Breaking changes

- Rename the `hooks_install` tool to `install_hooks`, so every install tool starts with `install_`. Update any client setting that allows or denies the tool by name.

### Added

- Start without a `c10r` binary, or with one whose command surface differs, instead of refusing to start. Each tool then fails with a `binary_missing` or `surface_mismatch` error that names `install_c10r`.
- Add `install_c10r`, which installs the `c10r` release the server was built against with `uv tool install`, after acknowledgment and your approval. It refuses when an existing `c10r` was installed another way or is named by `C10R_BINARY`.
- Add `install_skill`, which runs `c10r skill install` after acknowledgment and your approval, with `claude` and `global` options.
- Serve the c10r agent skill as MCP resources, whether or not `c10r` is installed.
- Publish the server on PyPI as `silent-cartographer-mcp`. The package installs the `c10r-mcp` command and a second name for it, `silent-cartographer-mcp`, so `uvx silent-cartographer-mcp` starts the server.
- Accept `position` on `get`, `similar`, and `clones` to pass `at` as a byte offset

### Changed

- Require `fastmcp` 4.2.6

### Fixed

- Stop describing an empty `implements` or `implementers` answer of `trace` as a definite none; state that macro-generated implementations, such as Rust derives, are not recorded
- Run every `c10r` command without `VIRTUAL_ENV`, so a Python workspace is indexed against its own environment and not the server's or the client's
- Pass `reference`, `fragment`, and `query` after `--`, so a value starting with a dash is not read as a `c10r` option, and refuse an `impact` `revspec` that starts with a dash

## [0.1.0] - 2026-09-08

### Added

- Serve the CLI as MCP tools over stdio
- Skip a build whose index already describes the workspace
- Embed each passage as bounded chunks
