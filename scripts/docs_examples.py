"""Run a c10r example for a user guide page and print it as Markdown.

The example pages in `user_guide/` call `example()` from code cells that print their result as page text.
`just docs examples` sets the environment this module reads, renders those pages, and saves their output.
"""

import os
from pathlib import Path
import shlex
import subprocess


def example(project: str, command: str) -> None:
    """Print a `sh` block with `c10r COMMAND` and a `text` block with its output.

    `project` names a directory under `C10R_DOCS_PROJECTS`; the command runs there.
    A command that exits non-zero raises, so a broken example stops the render.
    """
    try:
        binary = os.environ["C10R_DOCS_BIN"]
        projects = Path(os.environ["C10R_DOCS_PROJECTS"])
    except KeyError as missing:
        raise RuntimeError(f"{missing} is not set; render the example pages with `just docs examples`") from None

    root = projects / project
    env = {key: value for key, value in os.environ.items() if key != "VIRTUAL_ENV"}
    env["NO_COLOR"] = "1"
    # Python projects resolve imports and freshness through their own environment.
    if (root / ".venv").is_dir():
        env["VIRTUAL_ENV"] = str(root / ".venv")

    # The binary and the commands come from the recipe and the pages in this repository.
    result = subprocess.run(  # noqa: S603
        [binary, *shlex.split(command)], cwd=root, env=env, capture_output=True, text=True, check=False
    )
    if result.returncode != 0:
        raise RuntimeError(f"`c10r {command}` in {root} exited {result.returncode}:\n{result.stdout}\n{result.stderr}")

    # Absolute paths in the output name the maintainer's cache directory; the site shows a placeholder.
    output = result.stdout.rstrip().replace(str(root), f"/path/to/{project}")
    print(f"```sh\nc10r {command}\n```\n")
    print(f"```text\n{output}\n```\n")
