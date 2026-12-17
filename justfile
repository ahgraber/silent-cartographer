# Release runbook. Every recipe runs from the repository root; `just` lists them by group.
#
# Changelog entries are written by hand under `## [Unreleased]` as changes land.
#
#   just changelog <package>          lists the package's commits since its last tag
#   just docs examples                refreshes the user guide's example output (c10r only)
#   just release   <package> <bump>   turns [Unreleased] into the version's section,
#                                     bumps, commits, tags, pushes
#
# `release` refuses if [Unreleased] has no entries, and for c10r, if the example output
# is older than the committed sources.
# A release candidate leaves [Unreleased] in place
# and skips the example check, because its tag does not publish the docs site.
#
# Commits name their paths explicitly, so unrelated work in progress elsewhere in the tree
# neither blocks a release nor rides along in one. See RELEASING.md.
#
# `package` is `c10r` or `mcp`. `bump` is `patch`, `minor`, `major`, or an explicit
# version such as `1.2.0`. For a release candidate, follow `patch`, `minor`, or `major`
# with `rc` to start one; pass `rc` for the next candidate, and `stable` to release it.

# List the available recipes.
default:
    @just --list --list-submodules

# --- release -----------------------------------------------------------------

# The version `bump` resolves to, without applying it. `pre` is empty or `rc`.
[private]
next-version package bump pre="":
    #!/usr/bin/env bash
    set -euo pipefail
    # An explicit version is accepted only in the package's own spelling, so the tag, the
    # manifest, and the candidate rule all read it the same way.
    if [[ "{{ bump }}" =~ ^[0-9] ]]; then
        case "{{ package }}" in
            c10r) spelling='^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$'; example='1.2.0 or 1.2.0-rc.1' ;;
            mcp) spelling='^[0-9]+\.[0-9]+\.[0-9]+(rc[0-9]+)?$'; example='1.2.0 or 1.2.0rc1' ;;
            *)
                echo "unknown package: {{ package }} (expected c10r or mcp)" >&2
                exit 2
                ;;
        esac
        if [[ ! "{{ bump }}" =~ ${spelling} ]]; then
            echo "invalid {{ package }} version: {{ bump }} (expected ${example})" >&2
            exit 2
        fi
        if [[ -n "{{ pre }}" ]]; then
            echo "an explicit version takes no rc; spell the candidate in the version, as in ${example}" >&2
            exit 2
        fi
        echo "{{ bump }}"
        exit 0
    fi
    case "{{ package }}" in
        c10r) current="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)" ;;
        mcp) current="$(uv version --directory mcp --short)" ;;
        *)
            echo "unknown package: {{ package }} (expected c10r or mcp)" >&2
            exit 2
            ;;
    esac

    # From a candidate, `major`, `minor`, and `patch` could mean releasing it or skipping
    # past it, so only `rc` and `stable` are accepted there.
    on_candidate=false
    [[ "${current}" == *rc* ]] && on_candidate=true
    case "{{ bump }} {{ pre }}" in
        "patch " | "minor " | "major " | "patch rc" | "minor rc" | "major rc")
            if [[ "${on_candidate}" == true ]]; then
                echo "{{ package }} is at release candidate ${current}; pass rc for the next candidate or stable to release it" >&2
                exit 2
            fi
            ;;
        "rc " | "stable ")
            if [[ "${on_candidate}" == false ]]; then
                echo "{{ package }} is at ${current}, not a release candidate; start one with: <patch|minor|major> rc" >&2
                exit 2
            fi
            ;;
        *)
            echo "unknown bump: {{ bump }} {{ pre }} (expected patch, minor, or major, optionally followed by rc; rc; stable; or a version)" >&2
            exit 2
            ;;
    esac

    case "{{ package }}" in
        # Cargo spells a candidate in SemVer, 1.2.0-rc.1; the wheel build turns it into 1.2.0rc1.
        c10r)
            release="${current%%-*}"
            IFS=. read -r major minor patch <<<"${release}"
            case "{{ bump }}" in
                major) next="$((major + 1)).0.0" ;;
                minor) next="${major}.$((minor + 1)).0" ;;
                patch) next="${major}.${minor}.$((patch + 1))" ;;
                rc) echo "${release}-rc.$((${current##*-rc.} + 1))"; exit 0 ;;
                stable) echo "${release}"; exit 0 ;;
            esac
            if [[ "{{ pre }}" == rc ]]; then
                echo "${next}-rc.1"
            else
                echo "${next}"
            fi
            ;;
        # PEP 440 spells a candidate 1.2.0rc1, and `uv version --bump` computes it.
        mcp)
            bumps=(--bump "{{ bump }}")
            [[ "{{ pre }}" == rc ]] && bumps+=(--bump rc)
            uv version --directory mcp --short --dry-run "${bumps[@]}"
            ;;
    esac

# List the package's commits since its last release tag, to check [Unreleased] against.
[group('release')]
changelog package:
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{ package }}" in
        # The crate's changelog leaves out commits that touch only the package, the eval harness, or the specs.
        c10r) pattern='v*'; candidates='v*-rc.*'; paths=(. ':(exclude)mcp' ':(exclude)evals' ':(exclude).specs') ;;
        mcp) pattern='c10r-mcp-v*'; candidates='c10r-mcp-v*rc*'; paths=(mcp) ;;
        *)
            echo "unknown package: {{ package }} (expected c10r or mcp)" >&2
            exit 2
            ;;
    esac
    # [Unreleased] spans every candidate since the last release, so candidate tags are skipped.
    if last="$(git describe --tags --abbrev=0 --match "${pattern}" --exclude "${candidates}" 2>/dev/null)"; then
        range="${last}..HEAD"
    else
        range=HEAD
    fi
    git log --format='%h %s' "${range}" -- "${paths[@]}"

# Cut a release: bump the version, commit, tag, push. Run `just changelog` first; `--dry-run` reports without changing anything.
[group('release')]
release package bump *flags:
    #!/usr/bin/env bash
    set -euo pipefail

    dry_run=false
    pre=""
    for flag in {{ flags }}; do
        case "${flag}" in
            --dry-run) dry_run=true ;;
            rc) pre=rc ;;
            *) echo "unknown argument: ${flag} (expected rc or --dry-run)" >&2; exit 2 ;;
        esac
    done

    version="$({{ just_executable() }} next-version {{ package }} {{ bump }} ${pre})"
    candidate=false
    [[ "${version}" == *rc* ]] && candidate=true
    case "{{ package }}" in
        c10r)
            tag="v${version}"
            changelog=CHANGELOG.md
            previous="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
            sources=(src build.rs)
            ;;
        mcp)
            tag="c10r-mcp-v${version}"
            changelog=mcp/CHANGELOG.md
            previous="$(uv version --directory mcp --short)"
            sources=(mcp/src)
            ;;
    esac

    # Preflight, before anything is written.
    if [[ "$(git rev-parse --abbrev-ref HEAD)" != main ]]; then
        echo "releases are cut from main" >&2; exit 1
    fi
    # GitHub refuses the push when its main has commits this one lacks, such as merged
    # Renovate updates, and by then the version commit and tag already exist here.
    if ! git fetch --quiet origin main; then
        echo "could not fetch main from origin" >&2; exit 1
    fi
    if ! git merge-base --is-ancestor origin/main HEAD; then
        echo "origin/main has commits that main lacks; rebase main onto origin/main first" >&2; exit 1
    fi
    if git rev-parse -q --verify "refs/tags/${tag}" >/dev/null; then
        echo "tag ${tag} already exists" >&2; exit 1
    fi
    # The release body comes from the [Unreleased] entries, so an empty section would
    # publish generated notes instead.
    if ! awk '/^## \[Unreleased\]$/ { inside = 1; next } /^## / { inside = 0 } inside && /^- / { found = 1 } END { exit !found }' \
        "${changelog}"; then
        echo "${changelog} has no entries under [Unreleased]" >&2
        echo "list the commits to cover with: just changelog {{ package }}" >&2
        exit 1
    fi
    if [[ -n "$(git status --porcelain -- "${sources[@]}")" ]]; then
        echo "warning: uncommitted changes under ${sources[*]} will not be in ${tag}" >&2
    fi
    # A c10r release tag publishes the docs site, which shows the example output saved by
    # `just docs examples`. A candidate's tag does not publish it.
    if [[ "{{ package }}" == c10r && "${candidate}" == false ]] && ! {{ just_executable() }} docs examples-current; then
        exit 1
    fi

    if [[ "${dry_run}" == true ]]; then
        echo "{{ package }} ${previous} → ${version}, tagged ${tag} at $(git rev-parse --short HEAD)"
        if [[ "${candidate}" == true ]]; then
            echo "release body: the [Unreleased] entries of ${changelog}, which stay under [Unreleased]"
        else
            echo "release body: the [Unreleased] entries of ${changelog}, as the ${version} section"
        fi
        exit 0
    fi

    # Kept so a failed bump or commit can restore the entries, including edits not yet committed.
    backup="$(mktemp)"
    cp "${changelog}" "${backup}"
    # Undo the bump and the promotion so a retry starts from the same state.
    roll_back() {
        git checkout HEAD -- "${manifests[@]}"
        cp "${backup}" "${changelog}"
        echo "$1; rolled the version back to ${previous} and restored ${changelog}" >&2
        exit 1
    }
    # [Unreleased] becomes the version's section, under a new empty [Unreleased]. A
    # candidate leaves the entries in place for the release that follows it.
    if [[ "${candidate}" == false ]]; then
        awk -v heading="## [${version}] - $(date +%Y-%m-%d)" '
            /^## \[Unreleased\]$/ && !done { print; print ""; print heading; done = 1; next }
            { print }
        ' "${backup}" >"${changelog}"
    fi

    # Format the changelog before committing. A hook that rewrites a file aborts the
    # commit, and `roll_back` then discards the rewrite, so every retry would fail the
    # same way.
    if command -v prek >/dev/null; then
        prek run --files "${changelog}" >/dev/null 2>&1 || true
    fi

    case "{{ package }}" in
        c10r)
            manifests=(Cargo.toml Cargo.lock mcp/src/c10r_mcp/surface.py)
            # Only the first `version =` line is the package's own; dependency tables
            # further down can have their own.
            awk -v version="${version}" '
                !done && /^version = "/ { print "version = \"" version "\""; done = 1; next }
                { print }
            ' Cargo.toml >Cargo.toml.new && mv Cargo.toml.new Cargo.toml
            if [[ "$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)" != "${version}" ]]; then
                roll_back "Cargo.toml did not change to ${version}"
            fi
            # The MCP package installs the release it pins, so the pin moves with the crate.
            # Cargo spells a candidate 1.2.0-rc.1; the pin uses PEP 440's 1.2.0rc1, which
            # `uv tool install silent-cartographer==<pin>` accepts.
            pin="${version/-rc./rc}"
            pin_file=mcp/src/c10r_mcp/surface.py
            awk -v pin="${pin}" '
                /^C10R_RELEASE = "/ { print "C10R_RELEASE = \"" pin "\""; next }
                { print }
            ' "${pin_file}" >"${pin_file}.new" && mv "${pin_file}.new" "${pin_file}"
            if [[ "$(sed -n 's/^C10R_RELEASE = "\(.*\)"/\1/p' "${pin_file}")" != "${pin}" ]]; then
                roll_back "${pin_file} did not change to ${pin}"
            fi
            # Propagates the new version into Cargo.lock's own entry.
            cargo metadata --offline --format-version 1 >/dev/null || roll_back "cargo metadata failed"
            ;;
        mcp)
            manifests=(mcp/pyproject.toml mcp/uv.lock)
            # `uv version` re-locks, so pyproject.toml and uv.lock move together.
            uv version --directory mcp "${version}" >/dev/null || roll_back "uv version failed"
            ;;
    esac

    # Naming the paths keeps unrelated work in progress out of the release commit.
    # `-m` has to precede `--`; everything after it is read as a pathspec.
    if ! git commit -m "bump({{ package }}): ${previous} → ${version}" \
        -- "${manifests[@]}" "${changelog}"; then
        roll_back "commit failed"
    fi
    git tag -a "${tag}" -m "{{ package }} ${version}"
    # Push last. --atomic moves main and the tag together or not at all, so a rejected
    # main never leaves a published tag on a commit outside main.
    git push --atomic origin main "${tag}"

# --- checks ------------------------------------------------------------------

# Test suites (see test.just): `just test`, `just test c10r`, `just test mcp`, `just test evals`.
mod test 'test.just'

# Run what CI (Rust) runs.
[group('check')]
check-rust:
    cargo fmt --all --check
    cargo clippy --release --all-targets --all-features -- -D warnings
    cargo test --release

# Run what CI (Python) runs. Needs `cargo build --release` first for the MCP tests.
[group('check')]
check-python:
    cd mcp && uv run --frozen pytest
    cd evals && uv run --frozen ruff check .
    cd evals && uv run --frozen pytest

# Run every pre-commit hook over the whole tree.
[group('check')]
check-hooks:
    prek run --all-files

# Refresh the MCP package's copy of the agent skill from `skills/c10r/`.
[group('check')]
sync-skill:
    rm -rf mcp/src/c10r_mcp/skill
    cp -R skills/c10r mcp/src/c10r_mcp/skill

# --- docs --------------------------------------------------------------------

# Documentation site (see docs.just): `just docs build`, `just docs examples`.
mod docs 'docs.just'
