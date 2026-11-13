# Tasks: spec-contract-cleanup

## semantic-engine

- [ ] Confirm that `exemplar_scip_fixture_translates_and_passes_conformance` (`tests/semantic_engine.rs`) is the evidence for the scenario "The Rust adapter passes the conformance suite", and that its comment cites that scenario name.

## code-graph

- [ ] Measure the current dependents traversal on `dense_graph(120)`: the fastest of 5 runs at depth 1 against `DEPENDENTS_HORIZON`, and one seed against the ten seeds `node_0` through `node_9`.
  Record both ratios in `design.md` § "Dependents timing compares two runs", and adjust the threshold there if the measurement does not support 3 times plus 5 ms.
- [ ] Add a test helper in `tests/code_graph.rs` that returns the fastest of 5 timed runs of a closure.
- [ ] Rewrite `closed_reachable_set_does_not_pay_for_the_remaining_bound` to compare the fastest run at depth 1 with the fastest run at `DEPENDENTS_HORIZON`, keep its answer assertions, and fail when the larger bound takes more than the threshold in `design.md`.
- [ ] Rewrite `overlapping_seeds_cost_no_more_than_their_combined_reach` to compare the fastest run for the seed `seed` with the fastest run for the seeds `node_0` through `node_9`, assert that both answers hold the same 120 symbols, and fail when the several-seed run takes more than the threshold in `design.md`.
- [ ] Update the test comments in `tests/semantic_corpus.rs` that cite "Rebuild over unchanged sources is idempotent" for representations or for shared-fragment evidence, so that they cite "Rebuilt representations are identical" and "Rebuilt shared-fragment evidence is identical" under "Builds wholly supersede prior derived state".

## code-navigation

- [ ] Rename the test comment in `tests/semantic_search.rs` that cites "A keyless subject yields no markers" to cite "A subject that contains other symbols yields no markers", and rename the test function to match.
- [ ] Rename the test comment in `tests/clones.rs` that cites "No shared key is typed absence" to cite "A corpus without clones is typed absence", and rename the test function to match.
- [ ] Confirm that the shared-fragment tests cover the scenario "Different tables of records share no fragment" with Rust struct expressions.

## command-surface

- [ ] Add the scenario "A failure outside every other category uses the general failure code" to the comment of `cache_removal_os_error_names_the_path` (`tests/operational_commands.rs`), which already asserts exit code 1 for a failed removal of a recognized store.

## mcp-surface

- [ ] Add a `position` parameter with the values `line` and `byte`, defaulting to `line`, to the `get`, `similar`, and `clones` tools in `mcp/src/c10r_mcp/server.py`, and pass it to the CLI as `--position`.
- [ ] Update the `at` parameter description of the three tools to name `path:byte_offset` under `position: "byte"`, and write the `position` description so that it states that it sets how `at` is read.
- [ ] Add a test in `mcp/tests/test_tools.py` that invokes each of `get`, `similar`, and `clones` with a byte offset and `position: "byte"`, and asserts that each answer equals its command's answer for `--at path:byte_offset --position byte`.
- [ ] Update the tool schema snapshot or conformance fixture that pins the MCP tool schemas, if one exists, so that it includes the `position` parameter.
- [ ] Document the `position` parameter in `mcp/README.md` and add an `Unreleased` entry to `mcp/CHANGELOG.md`.

## evals

- [ ] Confirm that `test_capture_agent_failure`, `test_exhausted_limit_scores_as_agent_failure`, `test_capture_infra_failure`, `test_refused_endpoint_stays_infra_failure`, and `test_ungraded_trial_is_infra_failure` (`evals/tests/test_telemetry.py`) cover both failure-state sentences of "Complete Trial Capture"; add a test for any listed cause that none of them covers.
- [ ] Confirm that `evals/tests/test_probe.py` covers an endpoint that does not answer a generation request and a health response that does not count as an answer.
- [ ] Add a test in `evals/tests/test_analysis.py` that evaluates the non-inferiority claims under criteria declaring a non-default accuracy boundary and token-use boundary, and asserts that the claims use those values, with the ratio boundary at `1.00` plus the declared token-use boundary.

## Close-out

- [ ] Run `cargo test`, `uv run pytest` in `mcp/`, and `uv run pytest` in `evals/`, with no exclusions.
- [ ] Run both spec checkers and every pre-commit hook on the changed files.
