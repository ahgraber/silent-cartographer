# Design: spec-contract-cleanup

## Context

The spec audit of 2026-11-11 found requirements that carry their own rationale, scenarios that check behavior their requirement does not state, requirements that state construction instead of outcome, and rules stated in more than one requirement.
The user decided each finding one at a time.
This change applies those decisions to the baseline specs.
Findings in specs of active changes are fixed in those changes.

Most of the change is spec text.
Two parts change code or tests:

- The MCP tools that accept a source position gain byte offsets.
- The two dependents timing tests compare two runs instead of checking a fixed wall-clock limit.

A delta spec cannot hold a `## Technical Notes` section.
The section "Technical Notes Text" below holds the text that the sync step adds to each baseline spec.

## Decisions

### Decision: One requirement owns supersession

**Chosen:** "Builds wholly supersede prior derived state" states that everything a build derives and persists comes from that build alone, that a failed build leaves the prior state intact, and that a rebuild over unchanged sources under unchanged build parameters yields identical state.
Six requirements lose their copy of the rule, and their supersession scenarios move under the owner.

**Rationale:** each copy could drift from the others when one was edited.
One owner states the rule once, and the moved scenarios keep the per-artifact evidence.

**Alternatives considered:**

- Keep each copy and align the wording: the copies stay, and so does the drift.

### Decision: One requirement owns each rule, and other specs refer to it

**Chosen:** a rule or definition that two specs need is stated in one requirement, and the other spec refers to it by name.
In this change:

- code-navigation's clone certainty requirement defines exact and variant clones; code-graph's clone-equivalence keys requirement defines its two keys through those definitions.
- code-graph's clone-equivalence keys requirement defines the documentation that the clone definitions disregard.
- command-surface's chunk parameters requirement refers to code-graph's bounded chunk scope requirement for the size bound.
- mcp-surface's mirror requirement covers the inputs a tool accepts; "Answers pass through unmodified" already covers the answer it returns.

**Rationale:** the user's rule (2026-11-12): specs cross-reference each other so that a rule is not duplicated.

**Alternatives considered:**

- Keep the clone definitions in code-graph through its keys: the answer requirements would describe answers through an internal artifact, which the proposal rules out.

### Decision: Rationale moves to Technical Notes

**Chosen:** a reason inside a requirement is removed from the requirement and added to that spec's `## Technical Notes` at sync.
The four eval specs and mcp-surface gain the section.
A clause that states an outcome the requirement promises stays, even when it begins with "so that".

**Rationale:** a reason is not a contract, and it makes the rule harder to read.
The reason is still useful to a later reader, so it moves instead of being deleted.

### Decision: Construction moves to this design

**Chosen:** requirements for search representations, shared-fragment evidence, ranking, and clone answers state what the answer contains.
The construction text that leaves them is recorded under "Construction Moved From Specs".
Chunks stay in the specs, because the chunk size and overlap are user settings and the bounded chunk scope requirement states what those settings act on.

**Rationale:** an internal rewrite that keeps the answers must not disagree with the spec.

**Alternatives considered:**

- Move the chunk boundary rules too: an implementer could then split a chunk inside a statement and still meet every requirement (user decision 2026-11-12: keep them).

### Decision: Catalogues without counts

**Chosen:** the alignment rules and the test classification rules keep their full lists, without the number of rules per language.

**Rationale:** a count goes stale when a rule is added, and the list already shows the number.
The lists stay because each aligned attribution and each test classification names its rule.

### Decision: Dependents timing compares two runs

**Chosen:** each timing test computes the same answer twice under two conditions and compares the times.

- Closed reachable set: over `dense_graph(120)`, compute the seed's dependents at depth 2 and at `DEPENDENTS_HORIZON`.
  The reachable set closes at distance 1, and depth 2 is the first bound that expands the closed set once and finds nothing new.
  Any traversal must do that expansion to learn that the set is closed, so the two runs differ only in the remaining bound.
- Several seeds: over `dense_graph(120)`, compute the dependents of `seed` and the combined dependents of `node_0` through `node_9`.
  Both answers hold the 120 clique nodes.
- Each condition runs 5 times, and the test takes the fastest run of each.
- The test fails when the slower condition takes more than 3 times the faster one plus 5 ms.

**Rationale:** the spec says "not materially slower", and that is a comparison between two runs.
A fixed wall-clock limit depends on the host and passes a slow implementation on a fast host.
The fastest of several runs removes most scheduling noise.
The 5 ms term keeps a sub-millisecond baseline from failing on noise alone.
The pathological traversal re-expands every level up to the horizon, which is far more than 3 times the closed-set time on this graph.

**Measurement (2026-11-13, `cargo test`, debug build, three runs):**

- Depth 2 against `DEPENDENTS_HORIZON`: about 52 to 62 ms each, a ratio of 0.95 to 1.03.
- One seed against the ten seeds `node_0` through `node_9`: about 49 to 63 ms each, a ratio of 0.94 to 0.96.
- Depth 1 against `DEPENDENTS_HORIZON`: about 4 ms against 60 ms, a ratio of 14.
  A depth-1 run never expands the closed set, so this comparison measures that one expansion and not the remaining bound.

The measured ratios support the threshold of 3 times plus 5 ms.

**Alternatives considered:**

- Keep the 5 s limit: it does not test the comparison the spec states.
- Count internal work: the spec no longer states a work bound (user decision 2026-11-11).

### Decision: MCP tools take a `position` parameter

**Chosen:** `get`, `similar`, and `clones` gain a `position` parameter with the values `line` and `byte`, defaulting to `line`.
The server passes it to the CLI as `--position`.
Under `byte`, `at` reads `path:byte_offset`.
The parameter's description states that it sets how `at` is read, because the MCP tools return only the machine answer, which carries both units.

**Rationale:** it maps one-to-one onto the CLI flag, so the mirror requirement stays a direct comparison with the command's inputs (user decision 2026-11-12).

**Alternatives considered:**

- A separate `at_byte` parameter, mutually exclusive with `at`: a unit mix-up becomes impossible, but the parameter has no CLI counterpart and each tool gains an exclusivity rule.

### Decision: The exit-code taxonomy names the general failure category

**Chosen:** the taxonomy states that every failure outside its named categories exits with a general failure code distinct from all of them.

**Rationale:** the code already has this category (`ExitCode::General`, exit 1, `src/exit.rs`), and baseline scenarios already expect "a failure code" for it, but no requirement named it.
scip-range-encodings refers to it by name (user decision 2026-11-13).

**Alternatives considered:**

- Write "a failure code, not the indexer/setup-failure code" in scip-range-encodings: it avoids the scope, but the taxonomy keeps a category that no spec names.

### Decision: Eval boundaries come from the criteria input

**Chosen:** claims and plots use the accuracy boundary that the criteria input declares, and a token-use ratio boundary of `1.00` plus the declared token-use boundary.
A scenario keeps `0.025` and `0.10` as the example.

**Rationale:** the code already reads both values from `evals/criteria.json` (`accuracy_reference_boundary`, `token_use_reference_boundary`).
The criteria file declares the token-use boundary as a proportion, so the spec states the ratio as `1.00` plus that value.

### Decision: A trial's terminal state follows why it ended

**Chosen:** a trial that one of the agent's limits ended (execution timeout, turn cap, spend cap, output ceiling) carries the agent-failure state.
A trial whose agent finished on its own carries the completed state, and an unusable answer carries the unparsed marker.
The importer reads the agent CLI's final result record: the subtypes `error_max_turns` and `error_max_budget_usd` mark an agent failure, whatever exit status the agent reported.
When the agent's last model call failed at the endpoint, the endpoint error takes precedence over a cap: the trial is an infrastructure failure and is run again (user decision 2026-11-13).
The importer reads the agent log once per trial as bytes, and skips a line that is not valid UTF-8 or not valid JSON, so a log cut off mid-character does not stop the import.

**Rationale:** the failure counts per arm exist to show an arm that runs out of limits more often (user decision 2026-11-13).
All four limits stop the agent before it finishes, so they are one state.
Before this change, the importer graded a spend-capped trial as completed, because it assumed the CLI exits with status 0 at that cap.
The CLI documentation names a result subtype for each cap (`error_max_turns`, `error_max_budget_usd`) and does not state the exit status at the spend cap.
The result record is the documented signal, so the importer reads it.

**Evidence (2026-11-13):** over the 974 recorded trials under `evals/`, the 18 trials that reached the turn cap all carry `error_max_turns` and a non-zero exit, and the importer already classified them as agent failures.
No recorded trial reached the spend cap, so no stored record changes on re-import.

**Alternatives considered:**

- Keep the completed state for a spend-capped trial: an arm that exhausts its spend more often would show a lower accuracy but no higher failure count.
- A separate state for a limit the agent reached: no analysis treats it differently from other agent failures.
  A later split can recover the cause: the retained trial directory keeps the agent log that names the cap, and the stored record keeps the turn and spend limits and the step and cost totals.

### Decision: MCP positional values follow `--`

**Chosen:** each MCP tool passes a caller-supplied positional value (`reference`, `fragment`, `query`) to the CLI after `--`, as the last argument.
`impact` refuses a `revspec` that starts with `-`, because its `paths` already follow `--`.

**Rationale:** without the separator, a value such as `--db=<path>` was read as a CLI option that the tool does not expose (user decision 2026-11-13: fix it in this change).
A git revision never starts with `-`, so the refusal loses no valid input.

### Decision: Kept as stated

**Chosen:** these stay in the specs unchanged:

- "Parse each document once" and the attribution work bound, because their tests read internal counters (`parse_count`, `attribution_comparisons`) and the user kept them (2026-11-11).
- The eval-analysis method and formulas, because they are part of the pre-registered analysis.
- The eval-arms block-and-reversal schedule, because it is part of the experiment protocol (user decision 2026-11-12).

## Construction Moved From Specs

- **Semantic representations**: each vector derives from one chunk, which is the passage's identifying header together with a bounded run of the passage's content.
  The lexical representation derives from the passage's whole render.
- **Shared-fragment evidence**: comparable content is the documentation-disregarding token sequence that the equivalence keys read.
  For a function or method that contains other corpus-contributing symbols, the sequence covers its own span, and the tokens of each contained symbol are replaced by one boundary that no run of shared tokens can include.
- **Ranking**: a symbol represented by several chunks ranks by its best-matching chunk, and similarity between two symbols is their best-matching pair of chunks.
  Length neutrality means that no symbol ranks higher because more chunks represent it.
- **Clone answers**: exact-clone and variant-clone markers and clone groups come from shared formatting-insensitive and substitution-insensitive keys.
  A subject that carries no equivalence key gets no markers.
- **Record literals**: data tokens of a record literal are the tokens that the language's syntax backend classifies as record-literal structure.
  Rust classifies the type name that opens a struct expression, the field name of each field initializer, and each shorthand field initializer.
  Python classifies none.
- **Clone comparison limit**: the comparison of the subject with one symbol stops at a documented limit on comparison work.
- **Line and column locations**: a discrepancy location is normalized from the coordinates the join persisted.
- **Refresh hooks**: the installed hooks call the refresh action once per installed workspace on each event.
- **Endpoint probe**: the probe sends the arm's model endpoint one generation request and waits `PROBE_TIMEOUT_SEC` (60 s, `evals/src/c10r_evals/probe.py`).

## Technical Notes Text

The sync step adds these entries to each baseline spec's `## Technical Notes`, under a `- **Rationale**:` bullet.
It creates the section where it does not exist.

### code-graph

- Rule families for alignment and for test classification are added per language as calibration evidence justifies each one, so a stronger rule can join the set without redefining the result.
- The Rust test-directory rule is the static reading of the integration-test layout, symmetric with the Python directory rule.
- A declaration-name convention alone does not classify a symbol as test code, because the test runner's own collection would not reach it, and a confident false positive is worse than a disclosed miss.
- A name-only symbol contributes no passage, because its content carries nothing beyond its identity, and name-only passages would displace content-bearing candidates in every answer.
- A symbol that encloses only name-only symbols is a leaf, because no nested passage exists whose content its body could double-count.
- A module defined by a document carries no declaration form in source, so its signature tier is its qualified name.
- Every chunk carries its passage's header, so content drawn from anywhere in the passage is represented as content of that symbol.

### code-navigation

- A revision range's dependents are drawn from the single current index, not from either endpoint of the range, which is why the answer discloses its snapshot.
- The index is a point-in-time snapshot that may not match the change being asked about, which is why impact discloses freshness across the straddle.
- A region in a held document with no declaration is not reported unmappable, because an approximate answer already discloses that declarations may be missing.
- A changed file whose pre-change content cannot be obtained is unmappable in whole, because no region within it can be located; this differs from a located region that no declaration overlaps.
- A structural or semantic label asserts a derivation, never only the relation requested or the command invoked, so an ambiguous-reference or unresolved-subject answer carries none.
  The label is the consumer's attribution of a ranking to the regime that produced it.
- Each empty answer of a reference-derived relation states a fact that the syntax tree establishes.
- A symbol ranks by the region of its content that best matches, so content anywhere in a long symbol can surface it.

### command-surface

- A refresh hook keeps the index tracking the checked-out state without the caller wiring that by hand.
- Installation completes when the disagreeing hooks differ only by the workspace being installed, so a retry finishes an installation that failed partway.
- Installation refuses a value with a line break, because the hook file cannot carry it.
- The status report treats an edited hook as modified, because the edit can stop the refresh lines from running.
- The chunk parameters have defaults and flags, so an operator can vary the retrieval tradeoff without rebuilding the tool.
- The chunk size bounds the whole embedded text, header included, so the size an operator supplies is the size the embedding model receives.

### mcp-surface

- Each tool accepts the bounding and projection controls of its command, so a caller governs result size through the tool instead of by post-processing the answer.
- A command failure surfaces as a typed tool error, so a caller recovers from the error alone.

### eval-telemetry

- A trial killed before it recorded an outcome is reported as pending, because its instance is not recoverable from its outputs.
- Each trial record carries its pre-run task characteristics, so neither selecting trials nor reading those characteristics needs the trial's trajectory or task tree.

### eval-arms

- The manifest records index build cost, so the one-time cost of adopting c10r stays measurable outside the paired comparison.
- Recorded settings cannot change, so a rerun cannot relabel trials produced under different settings.
- Blocks reverse which arm leads, so no arm is confined to one window of the run.
- The endpoint probe sends one generation request and waits a fixed timeout.
  A health or model-listing response does not count, because those stay available while generation hangs.

### eval-analysis

- The per-trajectory output lets a reader reproduce the reported estimates and apply different reference boundaries without rerunning the experiment.
- The current boundary values are reference points chosen for the 2026-09-11 criteria.
  They are not optimized or validated, and a later criteria version may change them before its own frozen run.

## Risks

- **Timing tests fail on a loaded host**: the tests take the fastest of 5 runs and allow 3 times plus 5 ms. If they still fail on CI, raise the run count before widening the ratio.
- **Active deltas carry the old text**: retained-utility and scip-range-encodings modify requirements that this change edits.
  Their deltas are rebased onto this change's text before this change is committed (see "Shared Requirements").
- **MCP schema change**: the `position` parameter changes three tool schemas.
  `c10r-mcp` needs a minor release; the `c10r` surface version does not change.
- **A caller sends a byte offset without `position: "byte"`**: the tool reads it as a line number and answers for that line.
  The parameter descriptions of `at` and `position` state the pairing.

## Shared Requirements

| Change               | Capability      | Requirement                                                 |
| -------------------- | --------------- | ----------------------------------------------------------- |
| retained-utility     | code-graph      | Per-symbol test classification                              |
| retained-utility     | code-navigation | Empty answers of reference-derived relations claim no proof |
| retained-utility     | command-surface | Exit-code taxonomy                                          |
| retained-utility     | mcp-surface     | Command failures surface as typed tool errors               |
| scip-range-encodings | code-graph      | Per-symbol tier content                                     |
| scip-range-encodings | code-graph      | Join discrepancies are inspectable                          |
| scip-range-encodings | code-graph      | Semantic corpus                                             |
| scip-range-encodings | code-graph      | Clone-equivalence keys                                      |
| scip-range-encodings | code-graph      | Shared-fragment evidence persisted per build                |
| scip-range-encodings | code-navigation | Clone certainty in similar answers                          |
| scip-range-encodings | code-navigation | Change seed selection                                       |
| scip-range-encodings | code-navigation | Similar-code lookup                                         |
| scip-range-encodings | code-navigation | Answers report locations as line and column                 |
| scip-range-encodings | code-navigation | References answers disclose unconfirmed uses of the subject |

## Spec Changes

- eval-telemetry, "Complete Trial Capture": the agent-failure sentence now names the four limits, and a new sentence states that an unusable answer from an agent that finished on its own is completed with the unparsed marker.
  Source: user decision 2026-11-13.
  Approved by user: 2026-11-13.
- eval-telemetry, scenario "Turn or spend cap captured as agent failure": added.
  Source: the same user decision.
  Approved by user: 2026-11-13.
