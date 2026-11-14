# Tasks: spec-contract-cleanup

## semantic-engine

- [x] Confirm that `exemplar_scip_fixture_translates_and_passes_conformance` (`tests/semantic_engine.rs`) is the evidence for the scenario "The Rust adapter passes the conformance suite", and that its comment cites that scenario name.

## code-graph

- [x] Measure the current dependents traversal on `dense_graph(120)`: the fastest of 5 runs at depth 2 against `DEPENDENTS_HORIZON`, and one seed against the ten seeds `node_0` through `node_9`.
  Record both ratios in `design.md` § "Dependents timing compares two runs", and adjust the threshold there if the measurement does not support 3 times plus 5 ms.
- [x] Add a test helper in `tests/code_graph.rs` that returns the fastest of 5 timed runs of a closure.
- [x] Rewrite `closed_reachable_set_does_not_pay_for_the_remaining_bound` to compare the fastest run at depth 2 with the fastest run at `DEPENDENTS_HORIZON`, keep its answer assertions, and fail when the larger bound takes more than the threshold in `design.md`.
- [x] Rewrite `overlapping_seeds_cost_no_more_than_their_combined_reach` to compare the fastest run for the seed `seed` with the fastest run for the seeds `node_0` through `node_9`, assert that both answers hold the same 120 symbols, and fail when the several-seed run takes more than the threshold in `design.md`.
- [x] Update the test comments in `tests/semantic_corpus.rs` that cite "Rebuild over unchanged sources is idempotent" for representations or for shared-fragment evidence, so that they cite "Rebuilt representations are identical" and "Rebuilt shared-fragment evidence is identical" under "Builds wholly supersede prior derived state".

## code-navigation

- [x] Rename the test comment in `tests/semantic_search.rs` that cites "A keyless subject yields no markers" to cite "A subject that contains other symbols yields no markers", and rename the test function to match.
- [x] Rename the test comment in `tests/clones.rs` that cites "No shared key is typed absence" to cite "A corpus without clones is typed absence", and rename the test function to match.
- [x] Confirm that the shared-fragment tests cover the scenario "Different tables of records share no fragment" with Rust struct expressions.

## command-surface

- [x] Add the scenario "A failure outside every other category uses the general failure code" to the comment of `cache_removal_os_error_names_the_path` (`tests/operational_commands.rs`), which already asserts exit code 1 for a failed removal of a recognized store.

## mcp-surface

- [x] Add a `position` parameter with the values `line` and `byte`, defaulting to `line`, to the `get`, `similar`, and `clones` tools in `mcp/src/c10r_mcp/server.py`, and pass it to the CLI as `--position`.
- [x] Update the `at` parameter description of the three tools to name `path:byte_offset` under `position: "byte"`, and write the `position` description so that it states that it sets how `at` is read.
- [x] Add a test in `mcp/tests/test_tool_invocation.py` that invokes each of `get`, `similar`, and `clones` with a byte offset and `position: "byte"`, and asserts that each answer equals its command's answer for `--at path:byte_offset --position byte`.
- [x] Update the tool schema snapshot or conformance fixture that pins the MCP tool schemas, if one exists, so that it includes the `position` parameter.
- [x] Document the `position` parameter in `mcp/README.md` and add an `Unreleased` entry to `mcp/CHANGELOG.md`.

## evals

- [x] Confirm that `test_capture_agent_failure`, `test_exhausted_limit_scores_as_agent_failure`, `test_capture_infra_failure`, `test_refused_endpoint_stays_infra_failure`, and `test_ungraded_trial_is_infra_failure` (`evals/tests/test_telemetry.py`) cover both failure-state sentences of "Complete Trial Capture"; add a test for any listed cause that none of them covers.
- [x] Replace `test_capture_exhausted_caps_as_graded_outcome` with `test_reached_cap_is_agent_failure_whatever_the_exit`, which writes a result record naming the turn cap and then the spend cap, with no agent exception and a graded reward, and asserts the agent-failure state and a reward of 0.
- [x] Make the importer (`evals/src/c10r_evals/trial_evidence.py`) classify a trial as an agent failure when the agent's result record names the turn cap or the spend cap, whatever its exit status.
- [x] Classify every recorded trial under `evals/` with the importer before and after the change, and confirm that no terminal state changes.
- [x] Confirm that `evals/tests/test_probe.py` covers an endpoint that does not answer a generation request and a health response that does not count as an answer.
- [x] Add a test in `evals/tests/test_analysis.py` that evaluates the non-inferiority claims under criteria declaring a non-default accuracy boundary and token-use boundary, and asserts that the claims use those values, with the ratio boundary at `1.00` plus the declared token-use boundary.

## Verification gaps

- [x] Add `position` to the controls that `mcp/tests/test_conformance.py` requires `get`, `similar`, and `clones` to keep advertising.
- [x] Assert in `test_claims_use_the_boundaries_the_criteria_declare` that the accuracy and token-use bounds fall between the default and the declared boundaries, so that the boundary in force decides each claim.
- [x] Add `a_forced_hook_manager_reinstall_stops_the_refresh_and_the_kept_hook_until_install_runs_again` (`tests/hooks.rs`) for the forced-reinstall sentence of "Existing hooks keep running".
- [x] Add `supplied_chunk_parameters_are_recorded_by_the_build` and `no_chunk_the_build_embeds_exceeds_the_supplied_size` (`tests/command_surface.rs`), which run the `build` command for the scenarios "Supplied values take effect" and "No chunk exceeds the supplied size".
- [x] Add `build_refuses_a_foreign_store_and_leaves_it_untouched` (`tests/command_surface.rs`) for the build arm of "Ownership refusal is distinct".
- [x] Parametrize `test_merge_rejects_an_incomplete_record_without_touching_the_manifest` (`evals/tests/test_armtree.py`) over each of the three fields of "An incomplete record is refused".
- [x] Add `rust_definition_occurrence_extracted` and `rust_reference_occurrence_extracted` (`tests/semantic_engine.rs`), which read the committed rust-analyzer index through the Rust adapter's translation, and delete `definition_occurrence_extracted` and `reference_occurrence_extracted`, which checked only a hand-built fixture index and ran no product code.
- [x] Rebuild `a_subject_that_contains_other_symbols_yields_no_markers` (`tests/semantic_search.rs`) on two types that are copies of each other but for their names, in Rust and in Python, and confirm that it fails with the container rule removed; the old corpus held no copy of the subject, so the test could not fail.
- [x] Give the probe test server a GET handler, so that `test_an_endpoint_answering_only_health_and_model_listing_fails_the_probe` (`evals/tests/test_probe.py`) states its setup directly.

## Code review

- [x] Read the agent log once per trial as bytes, skip a line that is not valid UTF-8 or JSON, and let an endpoint error outrank a reached cap (`evals/src/c10r_evals/trial_evidence.py`); test the precedence, the decode skip, a `success` record, and a cap under a non-zero exit (`evals/tests/test_telemetry.py`), and confirm that no recorded trial changes state.
- [x] Add a resume test that lists a spend-capped trial for retry (`evals/tests/test_resume.py`), refuse a mixed batch whole in `test_armtree.py`, and choose boundaries in `test_analysis.py` whose swap flips a claim.
- [x] Pass every MCP positional value after `--`, refuse a dash-led `impact` `revspec`, and test both (`mcp/tests/test_tool_invocation.py`); test `position: "line"`, compute the byte offset from bytes, and require each closed CLI option to be an enumeration in the tool schema (`mcp/tests/test_conformance.py`).
- [x] Move the `position` documentation to its own section of `mcp/README.md` and add a `Fixed` entry to `mcp/CHANGELOG.md`.
- [x] Make the exit-6 build test use a stub analyzer, give the chunk test one source per value and a public lookup, check the UTF-8 encoding before slicing columns, reflow two long comments, assert every row in the container test, and assert the forced-reinstall `fix` field.
- [x] Create the live Python test's venv without pip, so it runs in the agent sandbox.

## Close-out

- [x] Run `cargo test`, `uv run pytest` in `mcp/`, and `uv run pytest` in `evals/`, with no exclusions.
- [x] Run both spec checkers and every pre-commit hook on the changed files.
