# Proposal: spec-contract-cleanup

## Intent

An audit of the baseline specs on 2026-11-11 found four ways in which a requirement does not state the contract that its tests and its design depend on:

- A requirement contains its own rationale ("because", "so that", "as before").
  The reason is not a contract, and it makes the rule harder to read.
- A scenario checks behavior that its requirement does not state.
  An implementer who reads only the specs can build something that meets every requirement and still misses the intended behavior.
- A requirement states how the code computes an answer, instead of what the answer is.
  An internal rewrite that keeps the behavior then disagrees with the spec, and the requirement cannot be checked from outside the tool.
- One rule is stated in several requirements.
  An edit to one copy leaves the other copies saying the old thing.

The audit also found one gap between the CLI and the MCP surface: the CLI accepts a source position as a byte offset, and the MCP tools do not.

This change fixes the baseline specs and the code that the fixes require.
Findings in specs of changes that are not yet implemented are fixed in those changes, not here.

## User Stories

This change adds no story.
The spec edits restate requirements that already serve the stories of the changes that introduced them, so the edited requirements carry no `Serves:` backlink.
MCP byte positions serve the existing story `tools-not-shell` (`archive/2026-08-16-mcp-surface`), which "Tools mirror query commands" already serves:

> As a coding agent in a host that exposes MCP tools, I want c10r's queries as named tools with typed parameters, so that I reach for them directly instead of learning and composing a shell command line.

## Scope

**In scope:**

- semantic-engine: the backend contract states what every adapter guarantees; the Rust and Python adapters are named in scenarios only.
  Rationale and "as before" wording leave requirement text.
- code-graph:
  - "Builds wholly supersede prior derived state" covers everything a build derives and persists, a failed build, and an unchanged rebuild.
    Six other requirements lose their copy of that rule, and their supersession scenarios move under it.
  - Dependents: the requirement keeps the observable rule that raising the depth bound past closure neither changes the answer nor materially increases its time, and states that the time for several seeds does not grow with the number of seeds when their combined dependents stay the same.
    The internal work bound leaves the text.
  - Search representations, chunk boundaries, and shared-fragment evidence: requirements state the answer outcome; construction moves to `design.md`.
    Settings that a user can set stay in the spec.
  - The alignment rules keep their catalogue without counts; "rule families are added per language as calibration evidence justifies each one" moves to Technical Notes.
  - Rationale leaves requirement text.
  - "Parse each document once" and the attribution work bound stay as they are.
- code-navigation:
  - Ranking and similarity requirements state outcomes instead of chunks and equivalence keys.
  - The clone comparison limit: the system MAY stop comparing the subject with a symbol before the comparison completes; the size of the limit moves to `design.md`.
  - Rationale leaves requirement text.
- command-surface: rationale and internal call paths leave requirement text.
  A supported hook manager is defined by version: prek is a supported hook manager in the hook-file forms that prek 0.5.3 generates.
  The exit-code taxonomy names the general failure category, the code for every failure outside the other categories.
- mcp-surface:
  - "Tools mirror query commands" states that each tool accepts every input its command uses to choose the subject, relation, scope, and rows of its answer.
  - Tools that accept a source position accept it as a byte offset, as the CLI does under `--position byte`.
  - Tools pass a caller-supplied positional value to the CLI after `--`, so a value that starts with a dash is not read as an option.
  - A `## Technical Notes` section is added.
- eval-episodes, eval-arms, eval-telemetry, eval-analysis:
  - A `## Technical Notes` section is added to each, and rationale moves into it.
  - eval-arms: the endpoint probe states that the runner stops without starting an invocation when the endpoint does not answer a generation request; the request count and timeout move to Technical Notes.
  - eval-telemetry: "Complete Trial Capture" states which failures carry the agent-failure state and empty-answer reward scores, and which carry the infrastructure-failure state and no reward scores.
    The importer classifies a trial that reached its spend cap as an agent failure.
  - eval-analysis: claims and plots use the boundaries that the criteria input declares, with `0.025` and `1.10` kept as the example in a scenario.
    Technical Notes state that these values are reference points, not optimized or validated, and that a later criteria version may change them before its frozen run.
    The scenario "Boundaries drawn when the interval crosses them" moves from "Summary Report" to "Registered Plots".
- Tests for the two dependents timing rules, and for MCP byte positions.

**Out of scope:**

- Findings in active changes (`retained-utility`, `scip-range-encodings`, `c10r-settings`, and the other proposals).
  Each change fixes its own artifacts before it is implemented.
- The statistical method and formulas of eval-analysis: they stay in the spec, because they are part of the pre-registered analysis.
- Any change to what c10r answers, other than MCP byte positions.

## Approach

- Delta specs carry MODIFIED blocks only, plus any REMOVED block that the supersession merge needs.
- A delta spec cannot carry `## Technical Notes`.
  `design.md` holds the text for each spec's Technical Notes, and the sync step writes it into the baseline spec.
- Mechanism that leaves a requirement moves to this change's `design.md`, where it stays after archive.
- `retained-utility` and `scip-range-encodings` modify five of the requirements that lose their supersession clause.
  Their deltas are rebased onto this change's text before this change is committed.
- The dependents timing tests compare two runs of the same query.
  They take the fastest of several runs, so that timing noise does not fail them.

## Resolved Questions

- 2026-11-12: "default unit" in code-navigation's symbol reference resolution needs no change; symbol-identity's glossary defines it.
- 2026-11-12: prek support is stated by the prek version whose hook-file forms are recognized.
- 2026-11-12: the alignment rule catalogue stays in code-graph, because each aligned attribution names its rule; the counts are dropped.
- 2026-11-13: a trial ended by one of the agent's limits (execution timeout, turn cap, spend cap, output ceiling) is an agent failure; a trial whose agent finished on its own with an unusable answer is completed and carries the unparsed marker.
  The importer recognizes both caps from the agent's result record, so a spend cap is an agent failure whatever exit status the agent reports.
- 2026-11-13: when the agent's last model call failed at the endpoint and its result record names a cap, the endpoint error wins and the trial is an infrastructure failure.
- 2026-11-13: the MCP tools' missing `--` before positional values is fixed in this change.
