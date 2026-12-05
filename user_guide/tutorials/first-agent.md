---
title: Connect an AI agent
---

Objective: connect your AI app to c10r, so your agent can query the project you indexed in [Getting started](first-project.qmd).
You need [Git](https://git-scm.com/), [rustup](https://rustup.rs), [uv](https://docs.astral.sh/uv/getting-started/installation/), and an MCP app such as Claude Code or pi.
MCP (Model Context Protocol) lets the app call c10r as named tools.
The question below uses Flask (Python); run the steps in your own indexed project.

## 1. Install the server

The MCP server is not published as a package yet, so install it from a clone.
In a directory where you keep tools, clone the repository and install the binary and server:

```sh
git clone https://github.com/ahgraber/silent-cartographer.git
cd silent-cartographer || exit 1
cargo build --release
cargo install --path . --locked
uv sync --project mcp
```

Check the server with `uv run --project mcp c10r-mcp --help`.
If it prints help, the server is installed.

## 2. Add the server to your app

Replace the paths below.
`--project` points to the server checkout; `--workspace` points to your Rust or Python project.
`C10R_BINARY` points to the executable you installed, normally under `~/.cargo/bin`.
The app commands below use your home directory for the binary and your current directory for the project.

For apps that accept `mcpServers` JSON, add this entry without removing your other servers:

```json
{
  "mcpServers": {
    "c10r": {
      "command": "uv",
      "args": [
        "run",
        "--project",
        "/path/to/silent-cartographer/mcp",
        "c10r-mcp",
        "--workspace",
        "/path/to/your-project"
      ],
      "env": {
        "C10R_BINARY": "/path/to/your-home/.cargo/bin/c10r"
      }
    }
  }
}
```

### Claude Code

From your project directory, add a project-scoped server:

```sh
claude mcp add --env "C10R_BINARY=${HOME}/.cargo/bin/c10r" --transport stdio --scope project c10r -- uv run --project '/path/to/silent-cartographer/mcp' c10r-mcp --workspace "${PWD}"
```

This writes `.mcp.json`.
Open Claude Code and use `/mcp` to approve and inspect the connection.
See [Claude Code's MCP docs](https://code.claude.com/docs/en/mcp) for other scopes.

### pi

From your project directory:

```sh
pi mcp add c10r --local --env "C10R_BINARY=${HOME}/.cargo/bin/c10r" -- uv run --project '/path/to/silent-cartographer/mcp' c10r-mcp --workspace "${PWD}"
```

pi reads `.pi/mcp.json` after you grant project trust.
User-level settings live in `~/.pi/agent/mcp.json`.
Use `/mcp` to inspect the connection, or `/reload` if pi was already running.

## 3. Ask a question

Ask your agent to find a function by name and read its body.
For example, in Flask:

> Use c10r's find tool to find url_for, then its get tool to read flask.helpers.url_for.

Your app shows each tool call.
Check that the agent called c10r's `find` and `get` tools, and that `get` returned a file and line in your project.
If the server does not connect, see [Troubleshooting](../how-to/troubleshooting.md#mcp-startup-failures).

Your agent can also build the index and install the hooks.
These tools change files in your project, so your app asks you to approve each call first.
See [Tools that change files](../reference/mcp.md#tools-that-change-files).
