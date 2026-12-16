"""The console entry point: check, then serve over stdio.

The launch-time workspace root must resolve before a single tool is advertised,
because a wrong root makes every answer wrong rather than one answer wrong. The
binary is checked too, but a failed check does not stop the server: it serves
every tool and the skill, and every tool other than `install_c10r` reports the
failure until an install succeeds.
"""

from __future__ import annotations

import argparse
import asyncio
from pathlib import Path
import sys

from setproctitle import setproctitle

from c10r_mcp import binary, surface, workspace
from c10r_mcp.server import create_server

PROCESS_TITLE = "c10r-mcp"


def _parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="c10r-mcp",
        description="Serve the c10r code-graph CLI as MCP tools over stdio.",
    )
    parser.add_argument(
        "--workspace",
        metavar="PATH",
        default=None,
        help=(
            "The workspace root to answer about when a call names none. Defaults to "
            f"${workspace.WORKSPACE_ENV_VAR}, then to the server's own working "
            "directory. A path that is not an existing directory is refused rather "
            "than replaced by a fallback."
        ),
    )
    return parser.parse_args(argv)


async def _prepare(configured: str | None) -> tuple[binary.BinaryState, Path]:
    """Resolve the launch root and check the binary, or raise when the root does not resolve."""
    launch_default = workspace.resolve_launch_default(configured)
    return binary.BinaryState(await surface.assess(launch_default)), launch_default


def main(argv: list[str] | None = None) -> int:
    """Run the stdio server, or report why it will not start."""
    setproctitle(PROCESS_TITLE)
    args = _parse_args(argv)

    try:
        state, launch_default = asyncio.run(_prepare(args.workspace))
    except workspace.WorkspaceRefusedError as refusal:
        print(f"c10r-mcp: refusing to serve: {refusal}", file=sys.stderr)
        return 1

    # No banner: on stdio the server's only job is the protocol, and a startup
    # banner is noise in whatever log the host points standard error at.
    create_server(state, launch_default).run(transport="stdio", show_banner=False)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
