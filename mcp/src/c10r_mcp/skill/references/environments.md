# Language environments

Some languages resolve imports against an environment outside the repository.
The index of such a repository depends on which environment the build used.
Read the section for the repository's language before you reason about which installed packages the index resolves against.

## Python

A Python index resolves the repository's imports against one interpreter environment.
Do not assume that the environment activated in your shell is that environment.

### Read the environment in use

The answer of `c10r build` names the environment and the source that chose it, as in `environment: /work/my-repo/.venv (workspace directory)`.
`c10r status` names the environment the index was built against on its `environment:` line.
Under `--json`, both answers carry it in `environment_inputs`.
Read one of these answers before you reason about which packages the index sees.

### The order of sources

The build takes the first of these sources that names an environment:

1. The environment that the indexer's project configuration declares: `venvPath` and `venv` in `scip-pyrightconfig.json`, then `pyrightconfig.json`, in the nearest directory that has either, and otherwise in `[tool.scip]`, then `[tool.pyright]`, of the nearest `pyproject.toml`, for scip-python; and `python` in the `[environment]` table of `ty.toml` or `[tool.ty.environment]` for ty-scip.
2. The `--environment` option.
3. A `.venv` directory in the repository root, then a `venv` directory.
4. The environment that the existing index was built against, while that path is still a directory.
5. The activated environment named by `$VIRTUAL_ENV`.

The activated environment is the last source.
A shell with another project's environment activated does not change the build of a repository that has its own `.venv`.

### When to pass `--environment`

Pass `--environment <path>` only when the repository has no declaration and no `.venv` or `venv` directory, and the environment is somewhere else.
Pass it once: later builds, including builds run by Git hooks and by the MCP server, keep the environment the index was built against.
Do not pass it when a declaration names an environment: a different path is refused.

### A changed environment

When `c10r status` lists `stale_environment`, the environment that the rule resolves now differs from the one the index was built against.
That is a reason to run `c10r build` again, not a defect in the index.
The `environment:` line still names the environment the index was built against.
