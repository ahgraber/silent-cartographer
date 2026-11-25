# Change order

This file records the recommended order in which the active changes are fleshed out and implemented, and why.
Remove an entry when its change is archived.

`scip-range-encodings` and `retained-utility` are fully proposed.
The other nine active changes are placeholders: each has a proposal and no delta specs, `design.md`, or `tasks.md`.
The order puts dependencies first, then severity.
Severity ranks a wrong answer above a loud failure, and a loud failure above a missing feature.

## Sequence

01. `scip-range-encodings`
02. `retained-utility`
03. `multi-language-builds`
04. `unresolved-call-hints`
05. `unresolved-call-filter` (conditional; see its section)
06. `unreadable-sources`
07. `c10r-settings`
08. `ty-scip-default` (blocked; see Blocked)
09. `search-accuracy`
10. `blink-embedding-model`

### 1. `scip-range-encodings`

It makes c10r read the newer SCIP position encoding, `typed_range`, as well as the deprecated `range`, and makes a declaration's stored span cover the declaration: attributes and decorators, fields, enum variants, module-level and class-level variables, and macro-generated functions.
scip-go writes only the newer encoding from release 0.2.8, so an index from it builds without error and answers almost nothing; the same holds for any indexer that drops `range`.
Its span changes correct answers that are incomplete today: an edit inside a field or variable attaches to the enclosing declaration, and references inside fields, variables, attributes, and decorators are attributed to the enclosing scope.
It also changes which declarations `impact` seeds: an edit to a declaration's header seeds the declaration, not its parameters or members, and an insertion seeds the declaration that contains the inserted lines after the change, which `impact` finds by reading and parsing the changed file's post-change content.
It must land before any change that adopts a SCIP indexer for a new language.

### 2. `retained-utility`

It starts after `scip-range-encodings` syncs.
`scip-range-encodings` adds the requirement "An index with no readable position is a typed refusal"; `retained-utility` offers a structural index after that failure, so it modifies that requirement after it syncs.
Its structural builds take their declarations from the syntax tree, and `scip-range-encodings` adds fields, enum variants, and scope-level variables to the syntax tree's declarations.
Its structural `impact` answers use "the same seed selection as on a semantic index", which after `scip-range-encodings` reads each declaration's header end, so its structural declarations need header ends.
Its Bash classification in `run_impact` reads post-change content, which `scip-range-encodings` also starts reading there for insertions, so it reuses that read.
It uses the unresolved-call group of the `references` answer for an index with no semantic analyzer, where every call is unresolved.
Its deltas modify four requirements whose baseline text changed on 2026-10-20: "Relationship trace", "Unresolved calls are recorded", "References answers disclose unresolved calls that share the subject's name", and "Empty answers of reference-derived relations claim no proof".
Each is rebased on the baseline text before the change syncs.
It is the largest of the changes.
It goes after the smaller changes that fix its interfaces.
Its structural-build prompt reuses the `confirm` parameter of `run_build`.
Its delta of "Non-interactive operation" is rebased on the baseline text synced on 2026-10-21.
Its delta of "Relationship trace" is also rebased on the baseline text synced on 2026-10-22, which adds the `implements` relation and extends `implementers` to method subjects.

### 3. `multi-language-builds`

It indexes every supported language of a workspace into one store, such as Bash scripts inside a Rust workspace.
It depends on `retained-utility`, which adds the Bash profile and records a language and tier for each file.
It follows that change directly, because most shell scripts live inside workspaces of another language.

### 4. `unresolved-call-hints`

It is small and depends on no active change; the unresolved calls it reads are recorded by every build.
It could move up to first, because it is cheap.
It stays third because it has the lowest severity: without it no answer is wrong, the index only resolves fewer calls.

### 5. `unresolved-call-filter`

It narrows the unresolved-call group of a `references` answer by receiver.
It is built only if dogfood use shows that the group is too noisy, or too large for an MCP tool result, for common names.
A query that lists calls by name, which `multi-language-builds` asks about, may make it unnecessary.

### 6. `unreadable-sources`

It depends on no other change, and no other change depends on it.
Its unreadable-entry story fixes a loud failure, not a wrong answer.
Its unindexed-source story fixes a silent wrong answer: a symbol in a Rust file that no module loads is reported as absent.
That case is rare and is usually dead code, so the change ranks below the changes that fix common wrong answers.
Its size depends on its first open question.

- If an unreadable directory or entry keeps failing the invocation and the error names the path, the change extends the baseline requirement "Source discovery excludes undecodable files".
  It is a few lines and two tests, and it can move first.
- If an unreadable directory or entry is excluded and disclosed instead, the change reverses that requirement and adds a value to the `change` field of the `status` and `build` answers.
  Decide this before agents depend on the `changed`, `added`, and `removed` values those answers carry now.

A persistent list of excluded paths, which this change leaves out of scope, belongs to `c10r-settings`.

### 7. `c10r-settings`

It depends on no other change, so its place depends on how urgent it is.
The chunk parameters are the case that motivates it: a build that omits the chunk flags rebuilds the whole index at the defaults without a report.

The Python indexer is a weaker case.
Since `ty-scip-backend`, a build without `--python-indexer` uses the indexer recorded in the existing store, so the indexer does not reset on later builds.
The indexer reverts to the default only for a new store.
That gap matters when `ty-scip-default` changes the default, so `c10r-settings` comes before `ty-scip-default`.

### 8. `ty-scip-default`

It decides whether ty-scip becomes the indexer for a new Python store.
It cannot be decided until the conditions in Blocked are met.
It follows `c10r-settings`, so that a project can fix its indexer before any store exists.

### 9. `search-accuracy`

It measures `search` ranking directly, with issue text as the query and the fixed code as the expected answer, and no agent.
No wrong answer depends on it, so it follows the changes that fix wrong answers.
It goes before `blink-embedding-model`, which uses its measurement to compare embedding models.

### 10. `blink-embedding-model`

It replaces the embedding model if a candidate ranks better on the `search-accuracy` measurement.
It depends on `search-accuracy`, and it fixes no wrong answer.

## Shared specs

Most of these changes modify `code-graph`.
The change that syncs second rebases its delta on the synced text.
These pairs are expected to modify the same requirement:

- "A Python build selects its indexer": `c10r-settings` and `ty-scip-default`.
- "Build selects exactly one language backend" and "Unavailable backend is a typed refusal, never a partial index": `retained-utility` and `multi-language-builds`.
- The status report's changed-file classification in `code-navigation`: `unreadable-sources`, if it chooses exclusion.
- "An index with no readable position is a typed refusal" in `semantic-engine`: added by `scip-range-encodings`, then modified by `retained-utility`.

## Independent

- `unreadable-sources`
- `c10r-settings`

## Blocked

`ty-scip-default` waits for two conditions outside this repository:

- ty-scip emits one definition per name ([ty-scip#19](https://github.com/brendan-m-murphy/ty-scip/issues/19)).
- A comparison gate run passes after that fix.
  The 2026-10-16 run failed edge retention on Flask, httpx2, and Faker, and join acceptance on httpx2 and Faker.

`eval-code-review` waits for semantic-tier support of more languages.
Rust and Python cover 52 of the 219 ReviewBench pull requests; TypeScript and JavaScript would add 83.
No active change adds a language, so no change in this file unblocks it.

## Satisfied prerequisites

`ty-scip-backend` is archived (2026-10-16).
`ty-scip-default` can use its comparison gate and its `--python-indexer` option.
