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
A version must use the package's own spelling, shown under [Release candidates](#release-candidates); `just release` refuses any other.
To publish a release candidate first, see [Release candidates](#release-candidates).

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
   It refuses when `[Unreleased]` has no entries, when `main` on GitHub has commits your `main` lacks, and for `c10r`, when the user guide's example output is older than the committed sources or pages.
   If GitHub's `main` moved, for example because Renovate merged an update, rebase onto it with `git pull --rebase` and repeat this step.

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

   The push moves `main` and the tag together, or neither.
   If it failed on a network error, push again: `git push --atomic origin main <tag>`.
   `just release` checks GitHub's `main` before it changes anything, so a rejected push means `main` moved during the release.
   Drop the local tag and release commit, rebase `main` onto GitHub's, and go back to step 2:

   ```sh
   git tag -d <tag>
   git reset --keep HEAD~1
   git pull --rebase
   ```

   The rebase also keeps any commits on your `main` that were not pushed yet.

7. Watch the `cd-c10r.yaml` run in the repository's Actions tab.
   When it finishes, PyPI lists the new version of `silent-cartographer`, the GitHub release has the three archives attached, and the docs site describes the new version.

8. If `SURFACE_VERSION` in `src/manifest.rs` changed since the previous `c10r` release, release the MCP package in the same session, so that users can upgrade both together.
   To check, run `git diff "$(git describe --tags --match 'v*' --exclude 'v*-rc.*' --abbrev=0 HEAD~1)" HEAD -- src/manifest.rs`.
   The command skips candidate tags, so after a candidate it still compares against the last release.

`just release` commits only the manifests, their lockfile, the changelog, and, for `c10r`, `mcp/src/c10r_mcp/surface.py`, so other work in progress stays out of the release commit.
`just release` renames `[Unreleased]` to `[<version>] - <date>` and opens a new empty `[Unreleased]` above it.
If the version bump or the release commit fails, it restores the version and the changelog to what they were before the release, uncommitted edits included.

### When a release fails

If a job in the release workflow fails, use **Re-run failed jobs** on the run.
The jobs that already succeeded keep their results, and both PyPI uploads skip files an earlier attempt already uploaded.

If `git tag` fails after the release commit is made, nothing has been pushed.
Drop the commit with `git reset --keep HEAD~1` and run `just release` again.
Without that step, the retry reads the bumped version and resolves one version too far.

If a tag was pushed but its workflow cannot succeed, for example because a test fails on the tagged commit, nothing was published, but the tag and the release commit are on `main`.
The tag's version cannot be cut again, because the tag exists and the changelog section was already moved out of `[Unreleased]`.
Fix the cause and release the next patch version, with a changelog entry for the fix.
A release candidate makes this less likely, because a failed candidate leaves the changelog alone and the next `rc` replaces it.

## Release candidates

A release candidate is a pre-release version that you can install and check before the release itself.
It publishes to TestPyPI and then to PyPI, and its GitHub release is marked as a pre-release.
When a package has a stable version, uv and pip skip pre-release versions unless a user asks for one, so users who upgrade do not get a candidate.
Before a package's first stable release, a candidate is its only version, and a plain install gets it.
A candidate does not publish the docs site.

Each artifact spells a candidate version in its own manifest's format, and the tag carries that spelling:

| Artifact                  | Version      | Tag                  | Version on PyPI |
| ------------------------- | ------------ | -------------------- | --------------- |
| `silent-cartographer`     | `0.2.0-rc.1` | `v0.2.0-rc.1`        | `0.2.0rc1`      |
| `silent-cartographer-mcp` | `0.2.0rc1`   | `c10r-mcp-v0.2.0rc1` | `0.2.0rc1`      |

The release workflows treat a tag as a candidate when its version contains a letter.
They also stop before building when the tag's version differs from the version in the artifact's manifest.

Pass `rc` to `just release` to cut candidates, then `stable` to release the last one:

| Command                      | Version      |
| ---------------------------- | ------------ |
| `just release c10r minor rc` | `0.2.0-rc.1` |
| `just release c10r rc`       | `0.2.0-rc.2` |
| `just release c10r stable`   | `0.2.0`      |

`just release` accepts `patch rc` and `major rc` in the same way, and `--dry-run` works with each.
While the version is a candidate, it accepts only `rc` and `stable`.

A candidate leaves the changelog unchanged.
Its entries stay under `[Unreleased]`, and its GitHub release takes its notes from them.
`just release <package> stable` turns them into the version's section, as any release does.
A `c10r` candidate also skips the example output check, because it does not publish the docs site; `stable` runs the check.

To check a candidate, install it from PyPI by its exact version.
Naming the version is how uv opts in to a pre-release.
If your uv configuration sets `exclude-newer`, turn it off for the package, because the candidate is newer than the cutoff:

```sh
uv tool install "silent-cartographer==0.2.0rc1" --exclude-newer-package silent-cartographer=false
uv tool install "silent-cartographer-mcp==0.2.0rc1" --exclude-newer-package silent-cartographer-mcp=false
```

Do not install from TestPyPI.
Anyone can upload to TestPyPI under any free name, including the names of the MCP server's dependencies, and uv pointed at TestPyPI installs a dependency from there when TestPyPI has a copy of it.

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
It also sets `C10R_RELEASE` in `mcp/src/c10r_mcp/surface.py` to the same version, spelled as PyPI spells it (`0.2.0rc1` for the candidate `0.2.0-rc.1`).
The MCP package's `install_c10r` tool installs the `c10r` release recorded there when the package was built, so that `c10r` release has to be on PyPI before, or together with, the MCP release that pins it.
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

Release candidates also upload to TestPyPI, where each project has a trusted publisher on test.pypi.org with the same workflow and any environment.

The crate is not published to crates.io, because the embedded model is 32 MB and crates.io refuses a package over 10 MB.

## Continuous integration

[`ci-rust.yaml`](.github/workflows/ci-rust.yaml) runs `cargo fmt --check`, `cargo clippy -D warnings`, and `cargo test`.
[`ci-python.yaml`](.github/workflows/ci-python.yaml) runs pytest for `mcp/`, and ruff and pytest for `evals/`; it builds `c10r` first, for the MCP tests.

Both run on pull requests and on pushes to `main`.
The release workflows, `cd-c10r.yaml` and `cd-mcp.yaml`, also call them before they publish anything.
`just check-rust`, `just check-python`, and `just check-hooks` run the same checks locally.
