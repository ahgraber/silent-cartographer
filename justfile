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
#
# Commits name their paths explicitly, so unrelated work in progress elsewhere in the tree
# neither blocks a release nor rides along in one. See RELEASING.md.
#
# `package` is `c10r` or `mcp`. `bump` is `patch`, `minor`, `major`, or an explicit
# version such as `1.2.0`.

# List the available recipes.
default:
    @just --list --list-submodules

# --- release -----------------------------------------------------------------

# The version `bump` resolves to, without applying it.
[private]
next-version package bump:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "{{ bump }}" =~ ^[0-9]+\.[0-9]+\.[0-9]+ ]]; then
        echo "{{ bump }}"
        exit 0
    fi
    case "{{ package }}" in
        c10r)
            current="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
            IFS=. read -r major minor patch <<<"${current}"
            case "{{ bump }}" in
                major) echo "$((major + 1)).0.0" ;;
                minor) echo "${major}.$((minor + 1)).0" ;;
                patch) echo "${major}.${minor}.$((patch + 1))" ;;
                *) echo "unknown bump: {{ bump }} (expected patch, minor, major, or a version)" >&2; exit 2 ;;
            esac
            ;;
        mcp)
            uv version --directory mcp --short --dry-run --bump "{{ bump }}"
            ;;
        *)
            echo "unknown package: {{ package }} (expected c10r or mcp)" >&2
            exit 2
            ;;
    esac

# List the package's commits since its last release tag, to check [Unreleased] against.
[group('release')]
changelog package:
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{ package }}" in
        # The crate's changelog leaves out commits that touch only the package, the eval harness, or the specs.
        c10r) pattern='v*'; paths=(. ':(exclude)mcp' ':(exclude)evals' ':(exclude).specs') ;;
        mcp) pattern='c10r-mcp-v*'; paths=(mcp) ;;
        *)
            echo "unknown package: {{ package }} (expected c10r or mcp)" >&2
            exit 2
            ;;
    esac
    if last="$(git describe --tags --abbrev=0 --match "${pattern}" 2>/dev/null)"; then
        range="${last}..HEAD"
    else
        range=HEAD
    fi
    git log --format='%h %s' "${range}" -- "${paths[@]}"

# Pass --dry-run to report what would happen without changing anything.
# Cut a release: bump the version, commit, tag, push. Run `just changelog` first.
[group('release')]
release package bump *flags:
    #!/usr/bin/env bash
    set -euo pipefail

    dry_run=false
    for flag in {{ flags }}; do
        case "${flag}" in
            --dry-run) dry_run=true ;;
            *) echo "unknown flag: ${flag} (expected --dry-run)" >&2; exit 2 ;;
        esac
    done

    version="$({{ just_executable() }} next-version {{ package }} {{ bump }})"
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
        *)
            echo "unknown package: {{ package }} (expected c10r or mcp)" >&2
            exit 2
            ;;
    esac

    # Preflight, before anything is written.
    if [[ "$(git rev-parse --abbrev-ref HEAD)" != main ]]; then
        echo "releases are cut from main" >&2; exit 1
    fi
    if git rev-parse -q --verify "refs/tags/${tag}" >/dev/null; then
        echo "tag ${tag} already exists" >&2; exit 1
    fi
    # The release body comes from the section [Unreleased] becomes, so an empty one would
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
    # A c10r tag publishes the docs site, which shows the example output saved by `just docs examples`.
    if [[ "{{ package }}" == c10r ]] && ! {{ just_executable() }} docs examples-current; then
        exit 1
    fi

    if [[ "${dry_run}" == true ]]; then
        echo "{{ package }} ${previous} → ${version}, tagged ${tag} at $(git rev-parse --short HEAD)"
        echo "release body: the [Unreleased] entries of ${changelog}, as the ${version} section"
        exit 0
    fi

    # Kept so a failed commit can restore the entries, including edits not yet committed.
    backup="$(mktemp)"
    cp "${changelog}" "${backup}"
    # [Unreleased] becomes the version's section, under a new empty [Unreleased].
    awk -v heading="## [${version}] - $(date +%Y-%m-%d)" '
        /^## \[Unreleased\]$/ && !done { print; print ""; print heading; done = 1; next }
        { print }
    ' "${backup}" >"${changelog}"

    # Settle the formatters before anything is bumped. A hook that rewrites a file
    # during the commit aborts it, and the bump would already have been applied —
    # after which `next-version` reads the bumped manifest and resolves one version
    # too far on the retry.
    if command -v prek >/dev/null; then
        prek run --files "${changelog}" >/dev/null 2>&1 || true
    fi

    case "{{ package }}" in
        c10r)
            sed -i.tmp "0,/^version = \".*\"/s//version = \"${version}\"/" Cargo.toml
            rm -f Cargo.toml.tmp
            # Propagates the new version into Cargo.lock's own entry.
            cargo metadata --offline --format-version 1 >/dev/null
            manifests=(Cargo.toml Cargo.lock)
            ;;
        mcp)
            # `uv version` re-locks, so pyproject.toml and uv.lock move together.
            uv version --directory mcp "${version}" >/dev/null
            manifests=(mcp/pyproject.toml mcp/uv.lock)
            ;;
    esac

    # Naming the paths keeps unrelated work in progress out of the release commit.
    # `-m` has to precede `--`; everything after it is read as a pathspec.
    if ! git commit -m "bump({{ package }}): ${previous} → ${version}" \
        -- "${manifests[@]}" "${changelog}"; then
        # Undo the bump and the promotion so a retry starts from the same state.
        git checkout HEAD -- "${manifests[@]}"
        cp "${backup}" "${changelog}"
        echo "commit failed; rolled the version back to ${previous} and restored ${changelog}" >&2
        exit 1
    fi
    git tag -a "${tag}" -m "{{ package }} ${version}"
    # Push last: a failure here leaves a local tag to delete and retry.
    git push origin main "${tag}"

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

# --- docs --------------------------------------------------------------------

# Documentation site (see docs.just): `just docs build`, `just docs examples`.
mod docs 'docs.just'
