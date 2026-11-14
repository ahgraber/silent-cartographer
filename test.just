# `just test …` subcommands, wired up by the `mod test` line in the justfile.
# just runs a module from its own directory, the repository root, so the paths below resolve.
# Extra arguments pass through to the test runner, e.g. `just test c10r --test hooks`.

# How many tests run at once, and how many compile jobs run at once. The default stays well below the
# core count: many tests start `rust-analyzer` or a Python indexer, and running one per core stalls the
# machine. Override with `TEST_WORKERS=2 just test`.
workers := env("TEST_WORKERS", "4")

# Run all three suites.
default: c10r mcp evals

# Run the Rust suite of the `c10r` crate.
[positional-arguments]
c10r *args:
    RUST_TEST_THREADS={{ workers }} cargo test --jobs {{ workers }} "$@"

# Without `C10R_BINARY`, the suite falls back to any `c10r` under `target/` or on `PATH`,
# which can be stale or the installed release.
[doc("Run the MCP server's suite against a fresh build of the working tree.")]
[positional-arguments]
mcp *args:
    cargo build --jobs {{ workers }}
    cd mcp && C10R_BINARY="{{ justfile_directory() }}/target/debug/c10r" \
        uv run --frozen pytest --numprocesses {{ workers }} --dist load "$@"

# Run the eval harness's suite.
[positional-arguments]
evals *args:
    cd evals && uv run --frozen pytest --numprocesses {{ workers }} --dist load "$@"
