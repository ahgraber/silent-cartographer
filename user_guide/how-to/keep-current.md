---
title: Keep the index current
---

c10r answers every query from its index, a file in your project's `.c10r/` directory that `c10r build` creates and updates.
The index records your code as it was when you last ran `c10r build`.
When you edit, commit, switch branches, or merge, your code changes, and the index no longer matches it.
c10r then marks its answers `stale`, and the answers describe the old code: line numbers can point at the wrong place, and new or moved functions are missing.
To get answers about your current code, build the index again.

Start from [an indexed project](../tutorials/first-project.qmd).

## Install the hooks

Git hooks are scripts that Git runs after events such as a commit.
c10r's hooks build the index again after every commit, rebase, branch switch, and merge, so answers describe the code you have checked out without you running `c10r build`.
Install them from your project directory:

```sh
c10r hooks install
```

Run `c10r hooks install` once in each project you index.
Git keeps hooks inside each repository, so hooks installed in one project do not run in another.

c10r's hook installation is designed to keep the hooks your project already has: your existing hooks will still run, before c10r's hook.

Git waits while the hook rebuilds the index.
If nothing that c10r indexes changed, the rebuild is skipped and the wait is short.
On a large project, a rebuild can take a minute or more.

To check the hooks, run `c10r doctor`.
Each hook should say `installed`.

To remove them, run `c10r hooks uninstall`.

## Rebuild by hand

The hooks do not run while you edit files, or after `git reset --hard` or `git stash pop`.
In those cases, answers show `stale` with a `refresh:` line.
Run the command on the `refresh:` line, or run the build again:

```sh
c10r build --language rust    # or --language python
```

`build` checks what changed first, so running it when nothing changed is fast.

## Start over

If answers look wrong and a normal build does not fix them, replace the whole index:

```sh
c10r build --language rust --force
```

c10r asks you to confirm before it replaces the index.
If the build fails, the old index stays in place.

::: {.callout-note}
In a project with linked Git worktrees, a commit in one worktree can rebuild another worktree's index instead of its own.
See [hook limits](../../docs/commands/hooks.md#not-yet-handled).
:::
