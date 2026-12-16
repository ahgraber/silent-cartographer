# c10r skill

Print or install the agent skill: a `SKILL.md` file, in the [Agent Skills](https://agentskills.io) format, that tells an AI agent when to use c10r and which command answers which question.

```sh
c10r skill                    # print SKILL.md
c10r skill install            # install the skill folder in this repository
c10r skill install --claude   # also link it for Claude Code
c10r skill install --global   # install it in your home directory
```

## Arguments

| Argument | Meaning                                                                                    |
| -------- | ------------------------------------------------------------------------------------------ |
| `ACTION` | `install`. Without it, `skill` prints the skill's `SKILL.md` to standard output and exits. |

## Options

| Flag          | Meaning                                                                      |
| ------------- | ---------------------------------------------------------------------------- |
| `--claude`    | With `install`, link the skill into `.claude/skills/` for Claude Code.       |
| `--no-claude` | With `install`, do not link the skill and do not ask.                        |
| `--global`    | With `install`, install under your home directory instead of the repository. |

`--claude`, `--no-claude`, and `--global` without `install` are usage errors.
`skill` without `install` rejects `--json`, because it prints a document, not an answer.
`skill install` takes `--json` and reports the same paths as JSON.

## What it installs

`install` writes the skill folder to `.agents/skills/c10r/` at the root of the Git repository that holds the current directory.
Outside a Git repository, it writes the folder under the current directory.
With `--global`, it writes the folder under your home directory.
The folder holds `SKILL.md` and `references/environments.md`, which explains how c10r chooses a Python environment.

Most agents read skills from `.agents/skills/`.
Claude Code reads them only from `.claude/skills/`, so `install` can add the link `.claude/skills/c10r`, which points to `../../.agents/skills/c10r`.
Without `--claude` or `--no-claude`, `install` asks whether to add the link.
When it cannot ask, because standard input or standard error is not a terminal, it adds no link and prints the command that adds it.

`install` prints one line for each path, with `created`, `updated`, or `unchanged`:

```text
created /work/my-repo/.agents/skills/c10r
created /work/my-repo/.agents/skills/c10r/SKILL.md
created /work/my-repo/.agents/skills/c10r/references/environments.md
created /work/my-repo/.claude/skills/c10r
```

A file that already holds the skill's text is left unchanged.
A file with other text, such as a skill from an older release or a file you edited, is replaced.
`install` does not remove or change other files, so other skills in `.agents/skills/` and `.claude/skills/` are kept.

## When install refuses

`install` refuses, and exits with the general failure code, when one of these paths holds something that would hide the installed skill:

- `.agents/skills/c10r` is a link or a file, not a folder.
- `.claude/skills/c10r` is a folder, a file, or a link to another place.

It leaves that path unchanged, names it, says what is there, and lists the paths it already wrote.
Remove the path and run `c10r skill install` again.
