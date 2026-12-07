"""A server that inherits an activated environment still resolves each workspace's own.

The index is built from a terminal with no activated environment, then queried
and rebuilt through the server while its process carries one.
"""

from __future__ import annotations

import asyncio
import os
from pathlib import Path
from typing import TYPE_CHECKING

from c10r_mcp.server import create_server
from conftest import accept_elicitation, call

if TYPE_CHECKING:
    import pytest

INDEXER_STUB = """\
#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "{version}"
  exit 0
fi
while [ $# -gt 0 ]; do
  if [ "$1" = "--output" ]; then
    : > "$2"
    exit 0
  fi
  shift
done
exit 1
"""


def write_stub(path: Path, version: str) -> None:
    """An executable that answers `--version` and writes an empty (valid) SCIP index."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(INDEXER_STUB.format(version=version))
    path.chmod(0o755)


def write_environment(root: Path) -> None:
    """A fake virtual environment: an interpreter that reports a version and one installed package."""
    write_stub(root / "bin" / "python", "Python 3.12.0")
    (root / "lib" / "python3.12" / "site-packages" / "foo-1.0.dist-info").mkdir(parents=True)


async def test_an_inherited_activated_environment_does_not_stale_a_terminal_built_index(
    c10r_binary: str, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The query reports no changed environment and the build finds the index current."""
    workspace = tmp_path / "workspace"
    workspace.mkdir()
    (workspace / "pyproject.toml").write_text("# fixture manifest\n")
    (workspace / "app.py").write_text("def hello():\n    return 1\n")
    write_environment(workspace / ".venv")
    write_environment(tmp_path / "activated")
    stubs = tmp_path / "stubs"
    write_stub(stubs / "scip-python", "0.6.0")
    monkeypatch.setenv("PATH", f"{stubs}{os.pathsep}{os.environ['PATH']}")

    terminal_env = {name: value for name, value in os.environ.items() if name != "VIRTUAL_ENV"}
    built = await asyncio.create_subprocess_exec(
        c10r_binary, "build", cwd=workspace, env=terminal_env, stderr=asyncio.subprocess.PIPE
    )
    _, built_stderr = await built.communicate()
    assert built.returncode == 0, built_stderr.decode(errors="replace")

    monkeypatch.setenv("VIRTUAL_ENV", str(tmp_path / "activated"))
    server = create_server(c10r_binary, workspace)

    queried = await call(server, "find", {"fragment": "hello"})
    assert not queried.is_error, queried.content
    assert queried.structured_content["freshness"] == "fresh", queried.structured_content

    rebuilt = await call(server, "build", {"acknowledge": True}, elicitation_handler=accept_elicitation)
    assert not rebuilt.is_error, rebuilt.content
    assert rebuilt.structured_content["rebuilt"] is False, rebuilt.structured_content
