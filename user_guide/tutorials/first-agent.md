---
title: Connect an AI agent
---

Objective: connect your AI app to c10r, so your agent can query the project you indexed in [Getting started](first-project.qmd).
You need [uv](https://docs.astral.sh/uv/getting-started/installation/) and an MCP app such as Claude Code or pi.
MCP (Model Context Protocol) lets the app call c10r as named tools.
The question below uses Flask (Python); run the steps in your own indexed project.

## 1. Install the server

Install the MCP server from PyPI:

```sh
uv tool install silent-cartographer-mcp
```

The server runs the `c10r` you installed in [Installation](../how-to/install.md).
Each server release works with one `c10r` release.
If `c10r` is missing, or is a release with different commands, every tool answers with an error that names `install_c10r`.
Your agent can then call `install_c10r`, which installs the matching `c10r` release with `uv tool install`, after you approve it.

To upgrade, upgrade the server first, then ask your agent to call `install_c10r`:

```sh
uv tool upgrade silent-cartographer-mcp
```

If you installed `c10r` another way, `install_c10r` refuses, so that you do not end up with two copies of `c10r`.
Upgrade `c10r` the way you installed it.

Check the server with `c10r-mcp --help`.
If it prints help, the server is installed.

## 2. Add the server to your app

The server finds `c10r` on your `PATH`, and `--workspace` points it to your Rust or Python project.
If your app does not start servers with your shell's `PATH`, use the absolute path that `command -v c10r-mcp` prints as the command, and set `C10R_BINARY` to the absolute path that `command -v c10r` prints.

For apps that accept `mcpServers` JSON, add this entry without removing your other servers, and replace the project path:

```json
{
  "mcpServers": {
    "c10r": {
      "command": "c10r-mcp",
      "args": [
        "--workspace",
        "/path/to/your-project"
      ]
    }
  }
}
```

### Claude Code

From your project directory, add a project-scoped server:

```sh
claude mcp add --transport stdio --scope project c10r -- c10r-mcp --workspace "${PWD}"
```

This writes `.mcp.json`.
Open Claude Code and use `/mcp` to approve and inspect the connection.
See [Claude Code's MCP docs](https://code.claude.com/docs/en/mcp) for other scopes.

### pi

From your project directory:

```sh
pi mcp add c10r --local -- c10r-mcp --workspace "${PWD}"
```

pi reads `.pi/mcp.json` after you grant project trust.
User-level settings live in `~/.pi/agent/mcp.json`.
Use `/mcp` to inspect the connection, or `/reload` if pi was already running.

## 3. Install the skill

The c10r skill tells your agent when to use c10r instead of text search, and which tool answers which question.
From your project directory, install it:

```sh
c10r skill install
```

This writes `.agents/skills/c10r/` at the root of your repository.
Claude Code reads skills only from `.claude/skills/`, so the command asks whether to link the skill there.
Answer `y` if you use Claude Code.
Your agent can also install the skill with the `install_skill` tool.
See [`c10r skill`](../../docs/commands/skill.md) for the options.

## 4. Ask a question

Ask your agent to find a function by name and read its body.
For example, in Flask:

> Use c10r's find tool to find url_for, then its get tool to read flask.helpers.url_for.

Your app shows each tool call.
Check that the agent called c10r's `find` and `get` tools, and that `get` returned a file and line in your project.
If the server does not connect, see [Troubleshooting](../how-to/troubleshooting.md#mcp-startup-failures).

Your agent can also build the index, install the hooks, install the skill, and install `c10r`.
These tools change files, so your app asks you to approve each call first.
See [Tools that change files](../reference/mcp.md#tools-that-change-files).
