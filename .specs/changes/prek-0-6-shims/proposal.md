# Proposal: prek-0-6-shims

## Intent

The refresh hooks work beside prek only when c10r recognizes the hook file prek wrote at an event's path.
c10r recognizes only the hook files that prek 0.5.3 writes.
prek 0.6.1 writes its hook files in a different form: the line that sets the prek path has no quotes, and the line that runs prek uses `--flag=value` arguments.

prek 0.6.1 writes a hook file only when it finds its own earlier hook file at the event's path.
That is the case in every repository that installed prek before version 0.6, because `prek install` rewrites those files in the 0.6.1 form.
In such a repository, the hook-installation command treats prek's file as an unrecognized hook.
It keeps the file as `<event>.c10r-prior` and writes the refresh hook at the event's path.
The next `prek install` then registers prek in git configuration, and the kept file still runs prek too.
After that, each of prek's hooks runs twice on every event.
The readiness command also reports a refresh hook at `<event>.legacy` under a 0.6.1 hook file as present with its activation unverified, although git runs it.

This was observed on 2026-12-14 with prek 0.6.1 and git 2.54 in scratch repositories.

## User Stories

### Story: prek-runs-once

As a developer whose repository uses prek and the refresh hooks, I want c10r to recognize the hook files that current prek versions write, so that prek's hooks run once per event and the readiness command reports the refresh hooks as installed.

> Ladders to the guiding principle **Adopt over build**: c10r works beside the hook managers a repository already uses.
> Ladders to north-star outcome 5 (**Calibrated trust**): the readiness report matches what git runs.

## Scope

**In scope:**

- `command-surface`: prek is a supported hook manager in the hook-file forms that prek 0.5.3 and prek 0.6.1 generate.

**Out of scope:**

- prek's registration in git configuration, which prek 0.6.1 uses when it finds no hook file of its own.
  The refresh hook then has the event's path to itself, and git runs both.
  This works today and needs no change.
- Hook files written by c10r 0.1.1, which later versions do not recognize as their own.
  Their only user fixes them by hand with `c10r hooks install --overwrite`.
- Other hook managers.

## Approach

Capture the four hook files that prek 0.6.1 writes, one for each refresh event, as test fixtures next to the 0.5.3 fixtures.
Add them to the forms that the hook-file match accepts.
The match lets the line that sets the prek path differ in value, so that rule must accept the line with and without quotes.
