# Tasks: prek-0-6-shims

## 1. Fixtures

- [x] 1.1 Capture the four hook files that prek 0.6.1 writes (`post-commit`, `post-rewrite`, `post-checkout`, `post-merge`) into `tests/fixtures/prek-shims/0.6.1/`.
  Capture them verbatim: copy the 0.5.3 fixtures into a scratch repository's hooks directory, then run `prek install -t post-commit -t post-rewrite -t post-checkout -t post-merge` with prek 0.6.1. prek 0.6.1 writes files only when it finds its own earlier files; without them it registers in git configuration and writes nothing.

## 2. Recognition

- [x] 2.1 Add the 0.6.1 forms to the forms that the prek hook-file match accepts for each event.
  The line that sets the prek path may differ in value, with or without quotes.
- [x] 2.2 Unit test: for each event, the 0.5.3 form and the 0.6.1 form are both recognized, each with its prek path changed to another path; a 0.6.1 form with any other line changed is not recognized; a form for one event is not recognized for another event.
- [x] 2.3 Capture the `post-commit` file that prek 0.6.1 writes when its path holds a space into `tests/fixtures/prek-shims/0.6.1-path-with-space/`.
  prek 0.6.1 single-quotes such a path, so the line that sets the prek path also matches a single-quoted value with no single quote inside.
  Unit test: the captured file is recognized; a single-quoted value that is not closed, or that holds another single quote, is not.

## 3. Behavior tests

- [x] 3.1 Extend the prek stand-in in `tests/hooks.rs` so that it accepts both argument styles: `--hook-dir <dir>` and `--script-version <n>` (0.5.3), and `--hook-dir=<dir>` and `--script-version=<n>` (0.6.1).
  Let the simulated `prek install` take the prek version whose hook file it writes, and let it replace an earlier recognized prek file at the event's path with the newer form, as prek 0.6.1 does.
- [x] 3.2 Integration test for the scenario "Each supported prek version's hook file is recognized", once per prek version: install the refresh hooks over prek's file, install prek again, and fire each event.
  Assert that the stand-in logs each event once, that the index is refreshed, and that no `<event>.c10r-prior` file exists.
- [x] 3.3 Integration test for the scenario "A supported hook manager upgraded in place runs once": install the refresh hooks under the 0.5.3 files, install prek 0.6.1, and fire each event.
  Assert that the stand-in logs each event once, that the index is refreshed, and that standard error reports no failure.
- [x] 3.4 Readiness test: with the refresh hooks at the legacy path under the 0.6.1 files, the readiness command reports each event installed with its workspace.

## 4. Documentation

- [x] 4.1 Update `docs/commands/hooks.md` § prek support to name prek 0.5.3 and 0.6.1, and to say that prek 0.6.1 registers in git configuration when it finds no hook file of its own, and that the refresh hooks then run beside it unchanged.
- [x] 4.2 Draft the `CHANGELOG.md` entry under `[Unreleased]` with the `changelog` skill.

## 5. Checks

- [x] 5.1 Run the full test suite and the pre-commit hooks on every changed file.
