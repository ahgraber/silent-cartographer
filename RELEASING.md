# Releasing

This page describes how a maintainer releases the two artifacts in this repository.
Each artifact has its own version and its own tag series:

| Artifact                                     | Version in           | Tags          |
| -------------------------------------------- | -------------------- | ------------- |
| the `silent-cartographer` binaries (`c10r`)  | `Cargo.toml`         | `v*`          |
| the `silent-cartographer-mcp` Python package | `mcp/pyproject.toml` | `c10r-mcp-v*` |

Changelog entries are written by hand under `## [Unreleased]` as changes land.
A release then takes up to three commands, in this order:

1. `just changelog` lists the commits since the last release, so you can check that `[Unreleased]` covers them.
2. `just docs examples` refreshes the user guide's example output.
   Only a `c10r` release can need it, and only when the release dry run reports that the output is older than the committed sources or pages.
3. `just release` turns `[Unreleased]` into the new version's section, bumps the version, commits, tags, and pushes.

The tag starts the artifact's release workflow.
It runs the tests and builds every artifact, then publishes the package to PyPI, and only then creates the GitHub release with the built files attached.
For a `c10r` tag, the workflow then calls `docs.yaml`, which publishes the documentation site.

The artifact tags/versions are independent.
What ties the artifacts together is `SURFACE_VERSION`, the version of the `c10r` command surface, which is set in `src/manifest.rs` and pinned in `mcp/src/c10r_mcp/surface.py`.
A change to the command surface raises both, and then both artifacts need a release.

The harness in `evals/` is not released.

## Before you start

| Tool            | Needed for                                                            | Install                                                   |
| --------------- | --------------------------------------------------------------------- | --------------------------------------------------------- |
| `git`           | everything                                                            | your package manager                                      |
| `rustup`        | building the crate; installs the toolchain `rust-toolchain.toml` pins | <https://rustup.rs>                                       |
| `just`          | every command below                                                   | `cargo install just --locked`, or your package manager    |
| `uv`            | the MCP version bump, distributions, and the documentation examples   | <https://docs.astral.sh/uv/getting-started/installation/> |
| `rust-analyzer` | the documentation examples                                            | `rustup component add rust-analyzer`                      |
| `scip-python`   | the documentation examples                                            | `npm install -g @sourcegraph/scip-python`                 |

`cargo install` puts these in `~/.cargo/bin`, which has to be on `PATH`.
You also need push access to `main`, because `just release` pushes the release commit and its tag there.

## Cut a release

`just release` commits the version bump to `main` and pushes it, so start from an up-to-date `main`.
The steps use `c10r` and `minor`.
For the MCP package, use `mcp`, edit `mcp/CHANGELOG.md`, and skip step 5.
`<bump>` can be `patch`, `minor`, `major`, or a version such as `1.2.0`.

1. Update `main`:

   ```sh
   git switch main
   git pull --ff-only
   ```

2. List the commits the release covers:

   ```sh
   just changelog c10r
   ```

   For the crate, it lists every commit that touches something outside `mcp/`, `evals/`, and `.specs/`; for the package, every commit that touches `mcp/`.

3. Check that the `[Unreleased]` section of `CHANGELOG.md` has an entry for each change a user would notice, and add the missing ones.
   You do not have to commit the file; `just release` commits it.

4. Check what the release will do:

   ```sh
   just release c10r minor --dry-run
   ```

   The dry run prints the version change and the commit it will tag, and changes nothing.
   It refuses when `[Unreleased]` has no entries, and for `c10r`, when the user guide's example output is older than the committed sources or pages.

5. If the dry run refused because of the example output, refresh the output, commit it, and repeat step 4:

   ```sh
   just docs examples
   git add _freeze/ user_guide/_examples-stamp
   git commit -m "docs: update the user guide's example output"
   ```

   `just docs update` is the same command.
   It builds the release binary and indexes Flask and ripgrep before it runs the example cells.

6. Cut the release:

   ```sh
   just release c10r minor
   ```

   If the push fails, try again in case it was a transient failure by repushing the commit and tag it already made: `git push origin main <tag>`.

7. Watch the `cd-c10r.yaml` run in the repository's Actions tab.
   When it finishes, PyPI lists the new version of `silent-cartographer`, the GitHub release has the two archives attached, and the docs site describes the new version.

8. If `SURFACE_VERSION` in `src/manifest.rs` changed since the previous `v*` tag, release the MCP package in the same session, so that users can upgrade both together.
   To check, run `git diff "$(git describe --tags --match 'v*' --abbrev=0 HEAD~1)" HEAD -- src/manifest.rs`.

`just release` commits only the manifest, its lockfile, and the changelog, so other work in progress stays out of the release commit.
`just release` renames `[Unreleased]` to `[<version>] - <date>` and opens a new empty `[Unreleased]` above it.
If the release commit fails, it restores the version and the changelog to what they were before the release, uncommitted edits included.

## Documentation examples

Four user guide pages show real `c10r` output: `user_guide/tutorials/first-project.qmd`, `user_guide/how-to/find-related-code.qmd`, `user_guide/how-to/investigate-change.qmd`, and `user_guide/explanation/read-answers.qmd`.
Their code cells run `c10r` against clones of Flask and ripgrep.
`just docs examples` runs the cells and saves their output in `_freeze/`, and `docs.yaml` builds the site from that saved output without running the cells.
`just docs build` builds the site locally into `great-docs/_site/` the same way; a release does not need it.
The first run clones Flask and ripgrep into `~/.cache/silent-cartographer/docs-examples/`, and later runs reuse the clones.

The recipe also writes `user_guide/_examples-stamp`, a hash of the files that decide the output: `src/`, `build.rs`, `Cargo.lock`, `scripts/docs_examples.py`, and the four pages.
The hash leaves out the crate's own version in `Cargo.lock`, so the version bump of the previous release does not make the output count as stale; a dependency change does.
It hashes the committed versions of those files, so it refuses to run while any of them has uncommitted changes.
`just release c10r` refuses when the committed stamp does not match those files, so a wording edit on one of the four pages also needs a new run before the next release.

## Release configuration files

| File                               | Holds                                                                                                              |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------------------ |
| [`justfile`](justfile)             | the release steps themselves, for both artifacts                                                                   |
| [`docs.just`](docs.just)           | the `just docs` commands and the list of files the example output depends on                                       |
| [`pyproject.toml`](pyproject.toml) | the wheel that `uv tool install` builds; its version comes from `Cargo.toml`, so a release does not edit this file |

`just release` bumps each version with the tool that owns the manifest.
For the crate, it edits `Cargo.toml` in place and runs `cargo metadata`, which writes the new version into `Cargo.lock`.
For the package, it runs `uv version`, which bumps `mcp/pyproject.toml` and re-locks `mcp/uv.lock` together.

## Package registries

Both artifacts publish to PyPI from their release workflows: the binary as `silent-cartographer`, and the MCP server as `silent-cartographer-mcp`.
PyPI refuses the name `c10r` as too similar to an existing project.
Each package installs its command under two names, so `uvx` works with the package name and the short name stays available:

| PyPI project              | Commands                                             |
| ------------------------- | ---------------------------------------------------- |
| `silent-cartographer`     | `c10r`, and `silent-cartographer`, which runs `c10r` |
| `silent-cartographer-mcp` | `c10r-mcp` and `silent-cartographer-mcp`             |

`silent-cartographer` ships one wheel per release target, holding both binaries; the Linux wheels are built inside `manylinux_2_28` containers, so they install on glibc 2.28 and newer.
There is no sdist, because building from source downloads the embedding model.

The upload uses PyPI trusted publishing, so the repository holds no PyPI token.
Each project has a trusted publisher on pypi.org with these values; change them only if a project or a workflow is renamed:

| PyPI project              | Workflow       | Environment |
| ------------------------- | -------------- | ----------- |
| `silent-cartographer`     | `cd-c10r.yaml` | `pypi`      |
| `silent-cartographer-mcp` | `cd-mcp.yaml`  | `pypi`      |

The crate is not published to crates.io, because the embedded model is 32 MB and crates.io refuses a package over 10 MB.

## Continuous integration

[`ci-rust.yaml`](.github/workflows/ci-rust.yaml) runs `cargo fmt --check`, `cargo clippy -D warnings`, and `cargo test`.
[`ci-python.yaml`](.github/workflows/ci-python.yaml) runs pytest for `mcp/`, and ruff and pytest for `evals/`; it builds `c10r` first, for the MCP tests.

Both run on pull requests and on pushes to `main`.
The release workflows, `cd-c10r.yaml` and `cd-mcp.yaml`, also call them before they publish anything.
`just check-rust`, `just check-python`, and `just check-hooks` run the same checks locally.
