# `just docs …` subcommands, wired up by the `mod docs` line in the justfile.
# just runs a module from its own directory, the repository root, so the paths below resolve.

# The user guide pages whose examples run c10r, and every file that decides their output.
example_pages := "user_guide/tutorials/first-project.qmd user_guide/how-to/find-related-code.qmd user_guide/how-to/investigate-change.qmd user_guide/explanation/read-answers.qmd"
example_sources := "src build.rs scripts/docs_examples.py " + example_pages
example_inputs := "Cargo.lock " + example_sources
examples_stamp := "user_guide/_examples-stamp"

alias preview := build

# Build the documentation site into great-docs/_site/, as the docs workflow does.
build:
    uv run --locked --only-group docs great-docs build

alias update := examples

# Commit the result: `just release c10r` refuses while the saved output is older than its inputs.
# Run the user guide's examples against Flask and ripgrep, and save their output for the site.
examples:
    #!/usr/bin/env bash
    set -euo pipefail
    inputs=({{ example_inputs }})
    if [[ -n "$(git status --porcelain -- "${inputs[@]}")" ]]; then
        echo "commit these first; the saved output has to match committed files:" >&2
        git status --short -- "${inputs[@]}" >&2
        exit 1
    fi

    # The examples need only their symbols to exist, so each project is cloned once and reused.
    projects="${XDG_CACHE_HOME:-${HOME}/.cache}/silent-cartographer/docs-examples"
    mkdir -p "${projects}"
    [[ -d "${projects}/flask" ]] || git clone --depth 50 https://github.com/pallets/flask "${projects}/flask"
    [[ -d "${projects}/ripgrep" ]] || git clone --depth 50 https://github.com/BurntSushi/ripgrep "${projects}/ripgrep"
    [[ -d "${projects}/flask/.venv" ]] || uv venv --quiet "${projects}/flask/.venv"
    # Every run, so an environment left half-built by an interrupted run is completed.
    # pip too: scip-python lists packages with the first pip on PATH, and without one in the
    # environment it runs another interpreter's pip.
    uv pip install --quiet --python "${projects}/flask/.venv" -e "${projects}/flask" pip

    cargo build --release --locked
    binary="${PWD}/target/release/c10r"
    # --force: a store left by an older c10r can have a schema this build refuses to open.
    (cd "${projects}/flask" && env -u VIRTUAL_ENV "${binary}" build --language python --environment .venv --force --yes)
    (cd "${projects}/ripgrep" && env -u VIRTUAL_ENV "${binary}" build --language rust --force --yes)

    # --clean: each page's render first restores the saved _freeze/ over the build's copy, which
    # deletes the pages rendered before it, so only the last page would be saved.
    C10R_DOCS_BIN="${binary}" C10R_DOCS_PROJECTS="${projects}" PYTHONPATH="${PWD}/scripts" \
        uv run --locked --only-group docs great-docs freeze --clean {{ example_pages }}
    {
        echo "# Written by \`just docs examples\`; \`just release c10r\` refuses when it does not match HEAD."
        {{ just_executable() }} docs examples-hash
    } > {{ examples_stamp }}
    echo
    echo "commit _freeze/ and {{ examples_stamp }}"

# A hash of the example inputs as committed at HEAD.
[private]
examples-hash:
    #!/usr/bin/env bash
    set -euo pipefail
    {
        git ls-tree -r HEAD -- {{ example_sources }}
        # Without the crate's own version: every release commit changes it, and the examples never show it.
        git show HEAD:Cargo.lock \
            | awk 'previous == "name = \"silent-cartographer\"" && /^version = / { previous = ""; next } { previous = $0; print }'
    } | git hash-object --stdin

# Fails, naming the remedy, when the committed stamp does not match the committed inputs.
[private]
examples-current:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "$(git show "HEAD:{{ examples_stamp }}" 2>/dev/null | tail -1)" != "$({{ just_executable() }} docs examples-hash)" ]]; then
        echo "the user guide's example output is older than the committed sources or pages" >&2
        echo "run: just docs examples, then commit _freeze/ and {{ examples_stamp }}" >&2
        exit 1
    fi
