# Changelog

All notable changes to `c10r-mcp` are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Accept `position` on `get`, `similar`, and `clones` to pass `at` as a byte offset

### Fixed

- Pass `reference`, `fragment`, and `query` after `--`, so a value starting with a dash is not read as a `c10r` option, and refuse an `impact` `revspec` that starts with a dash

## [0.1.0] - 2026-09-08

### Added

- Serve the CLI as MCP tools over stdio
- Skip a build whose index already describes the workspace
- Embed each passage as bounded chunks
