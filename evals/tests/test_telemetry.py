"""Telemetry import: capture partitions, idempotency, invocation counts, store-only queries."""

import json
import shutil

import pier_fixtures as fx
import pytest

from c10r_evals.telemetry import (
    AGENT_FAILURE,
    COMPLETED,
    INFRA_FAILURE,
    ImportMismatchError,
    import_sweep,
    query_trials,
)


@pytest.fixture
def tracking_uri(tmp_path):
    return f"sqlite:///{tmp_path}/mlflow.db"


def _single(trials, instance_id):
    matching = [t for t in trials if t["instance_id"] == instance_id]
    assert len(matching) == 1, f"expected exactly one record for {instance_id}, got {len(matching)}"
    return matching[0]


# --- Complete trial capture, one scenario per terminal-state partition.


def test_capture_completed(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-graded", trajectory=fx.make_trajectory([fx.bash_call("c10r get handler")]))

    summary = import_sweep(sweep, tracking_uri)
    assert summary.imported == 1

    record = _single(query_trials(tracking_uri), "inst-graded")
    assert record["terminal_state"] == COMPLETED
    assert record["params"]["arm"] == "treatment"
    assert record["params"]["model"] == "proxy/some-local-model"
    assert record["params"]["instruction_set_version"] == "v1"
    assert record["params"]["dataset_revision"] == "rev-abc"
    assert record["params"]["platform"] == "linux/amd64"
    assert record["metrics"]["total_tokens"] == 32_000
    assert record["metrics"]["reward"] == pytest.approx(0.8)
    assert record["metrics"]["any_gold_hit"] == 1
    assert record["metrics"]["uptake_count"] == 1
    assert record["params"]["attempt"] == "inst-graded__1"
    assert record["metrics"]["total_cost_usd"] == pytest.approx(0.12)
    assert record["metrics"]["total_steps"] == 14
    assert record["metrics"]["precision"] == pytest.approx(1.0)
    assert record["metrics"]["recall"] == pytest.approx(0.6666)
    assert record["metrics"]["f1"] == pytest.approx(0.8)


def test_raw_artifacts_are_attached_to_the_record(tmp_path, tracking_uri):
    from mlflow.tracking import MlflowClient

    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-graded", trajectory=fx.make_trajectory([fx.bash_call("c10r get handler")]))

    import_sweep(sweep, tracking_uri)

    client = MlflowClient(tracking_uri=tracking_uri)
    experiment = client.get_experiment_by_name("c10r-evals")
    run = client.search_runs([experiment.experiment_id], filter_string="tags.instance_id = 'inst-graded'")[0]
    attached = {a.path for a in client.list_artifacts(run.info.run_id)}
    assert attached == {"trajectory.json", "reward.json", "result.json"}


def test_capture_unparsed(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-unparsed", reward=fx.UNPARSED_REWARD)

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-unparsed")
    assert record["terminal_state"] == COMPLETED
    assert record["metrics"]["unparsed"] == 1.0
    assert record["metrics"]["reward"] == 0.0


def test_token_categories_recorded(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep, endpoint="https://proxy.example/v1")
    final_metrics = {
        "total_prompt_tokens": 10_000,
        "total_completion_tokens": 2_000,
        "total_cached_tokens": 6_000,
        "total_steps": 5,
        "extra": {"total_reasoning_tokens": 800, "total_cache_creation_input_tokens": 300},
    }
    trajectory = fx.make_trajectory([fx.bash_call("ls")], final_metrics)
    fx.make_trial(sweep, "inst-1", trajectory=trajectory)

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-1")
    assert record["metrics"]["total_prompt_tokens"] == 10_000
    assert record["metrics"]["total_completion_tokens"] == 2_000
    assert record["metrics"]["total_cached_tokens"] == 6_000
    assert record["metrics"]["total_reasoning_tokens"] == 800
    assert record["metrics"]["total_cache_creation_input_tokens"] == 300
    # The proxy endpoint identifies the provider.
    assert record["params"]["model"] == "proxy/some-local-model"
    assert record["params"]["agent"] == "claude-code"
    assert record["params"]["endpoint"] == "https://proxy.example/v1"
    assert record["params"]["prompt_caching"] == "True"


def test_unreported_category_absent(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-1", trajectory=fx.make_trajectory([fx.bash_call("ls")]))

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-1")
    assert "total_reasoning_tokens" not in record["metrics"]
    assert "total_cache_creation_input_tokens" not in record["metrics"]


def test_reported_zero_token_category_recorded_as_zero(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    final_metrics = {**fx.DEFAULT_FINAL_METRICS, "extra": {"total_reasoning_tokens": 0}}
    fx.make_trial(sweep, "inst-1", trajectory=fx.make_trajectory([fx.bash_call("ls")], final_metrics))

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-1")
    assert record["metrics"]["total_reasoning_tokens"] == 0.0
    assert "total_cache_creation_input_tokens" not in record["metrics"]


def test_capture_baseline_zero_uptake(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep, arm="baseline", instruction_set_version="none")
    fx.make_trial(sweep, "inst-base")

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-base")
    assert record["arm"] == "baseline"
    assert record["metrics"]["uptake_count"] == 0


def test_capture_agent_failure(tmp_path, tracking_uri):
    """The agent's own execution timeout is its doing: scored as an empty answer, cost retained."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    partial = fx.make_trajectory(
        [fx.bash_call("grep -rn x /repo")],
        {"total_prompt_tokens": 90_000, "total_completion_tokens": 5_000, "total_cost_usd": 0.4, "total_steps": 40},
    )
    fx.make_trial(sweep, "inst-timeout", exception_type="AgentTimeoutError", reward=None, trajectory=partial)

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-timeout")
    assert record["terminal_state"] == AGENT_FAILURE
    assert record["metrics"]["reward"] == 0.0
    assert record["metrics"]["any_gold_hit"] == 0
    assert record["metrics"]["unparsed"] == 1.0
    assert record["metrics"]["total_tokens"] == 95_000  # consumed cost still counts


def _write_agent_log(trial, *events) -> None:
    (trial / "agent" / "claude-code.txt").write_text("".join(json.dumps(event) + "\n" for event in events))


@pytest.mark.parametrize("subtype", ["error_max_turns", "error_max_budget_usd"])
@pytest.mark.parametrize(
    ("exception_type", "reward"),
    [(None, fx.GRADED_REWARD), ("NonZeroAgentExitCodeError", None)],
    ids=["exit-zero-graded", "non-zero-exit"],
)
def test_reached_cap_is_agent_failure_whatever_the_exit(tmp_path, tracking_uri, subtype, exception_type, reward):
    """The agent's result record names the cap it reached; that ends the trial as an agent failure whether the
    agent exits zero with a graded answer left behind or exits non-zero with nothing spent on record."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    trial = fx.make_trial(sweep, "inst-capped", exception_type=exception_type, reward=reward)
    (trial / "agent" / "trajectory.json").unlink(missing_ok=True)
    _write_agent_log(trial, {"type": "result", "subtype": subtype, "is_error": True})

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-capped")
    assert record["terminal_state"] == AGENT_FAILURE
    assert record["metrics"]["reward"] == 0.0


def test_a_successful_result_record_leaves_the_trial_completed(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    trial = fx.make_trial(sweep, "inst-done", reward=fx.GRADED_REWARD)
    _write_agent_log(trial, {"type": "result", "subtype": "success", "is_error": False})

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-done")
    assert record["terminal_state"] == COMPLETED
    assert record["metrics"]["reward"] == fx.GRADED_REWARD["reward"]


def test_an_endpoint_error_outranks_a_reached_cap(tmp_path, tracking_uri):
    """When the last model call failed at the endpoint, the endpoint ended the episode even if the result record
    names a cap, so the trial is an infrastructure failure to run again."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    trial = fx.make_trial(sweep, "inst-endpoint", exception_type="NonZeroAgentExitCodeError", reward=None)
    _write_agent_log(
        trial,
        {"type": "assistant", "error": "server_error", "is_api_error_message": True, "message": {"content": []}},
        {"type": "result", "subtype": "error_max_turns", "is_error": True},
    )

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-endpoint")
    assert record["terminal_state"] == INFRA_FAILURE
    assert "reward" not in record["metrics"]


def test_an_undecodable_log_line_is_skipped_not_fatal(tmp_path, tracking_uri):
    """A killed episode's log can end mid-character; that line is skipped and the rest of the log still decides."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    trial = fx.make_trial(sweep, "inst-cut", reward=fx.GRADED_REWARD)
    cap = json.dumps({"type": "result", "subtype": "error_max_turns", "is_error": True}).encode()
    (trial / "agent" / "claude-code.txt").write_bytes(cap + b"\n" + b'{"type": "assistant", "text": "\xe2\x82')

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-cut")
    assert record["terminal_state"] == AGENT_FAILURE


@pytest.mark.parametrize(
    "exception_type",
    ["NonZeroAgentExitCodeError", "AgentSetupTimeoutError", "EnvironmentStartTimeoutError", "HealthcheckError"],
)
def test_capture_infra_failure(tmp_path, tracking_uri, exception_type):
    """A harness or endpoint failure is excluded, not scored — an unreachable model is not a wrong answer."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    trial = fx.make_trial(sweep, "inst-infra", exception_type=exception_type, reward=None)
    shutil.rmtree(trial / "agent")

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-infra")
    assert record["terminal_state"] == INFRA_FAILURE
    assert "reward" not in record["metrics"]


def test_exhausted_limit_scores_as_agent_failure(tmp_path, tracking_uri):
    """The agent CLI exits non-zero when it talks past its output ceiling; that is its own doing."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    spent = fx.make_trajectory(
        [fx.bash_call("grep -rn x /repo")],
        {"total_prompt_tokens": 1_069_590, "total_completion_tokens": 242_914, "total_steps": 40},
    )
    fx.make_trial(sweep, "inst-ceiling", exception_type="NonZeroAgentExitCodeError", reward=None, trajectory=spent)

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-ceiling")
    assert record["terminal_state"] == AGENT_FAILURE
    assert record["metrics"]["reward"] == 0.0
    assert record["metrics"]["unparsed"] == 1.0


def test_refused_endpoint_stays_infra_failure(tmp_path, tracking_uri):
    """The same exit code with nothing spent means the endpoint refused, so nothing ran to score."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    untouched = fx.make_toolless_trajectory({"total_prompt_tokens": 0, "total_completion_tokens": 0, "total_steps": 2})
    fx.make_trial(sweep, "inst-404", exception_type="NonZeroAgentExitCodeError", reward=None, trajectory=untouched)

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-404")
    assert record["terminal_state"] == INFRA_FAILURE
    assert "reward" not in record["metrics"]


@pytest.mark.parametrize(
    ("error", "text", "expected"),
    [
        ("server_error", "Request timed out", INFRA_FAILURE),
        ("max_output_tokens", "API Error: Claude's response exceeded the 8000 output token maximum.", AGENT_FAILURE),
    ],
)
def test_an_api_error_after_spending_tokens_is_classified_by_its_kind(tmp_path, tracking_uri, error, text, expected):
    """An endpoint that stops answering mid-episode is not the agent's doing; its own output ceiling is."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    spent = fx.make_trajectory(
        [fx.bash_call("grep -rn x /repo")],
        {"total_prompt_tokens": 30_227, "total_completion_tokens": 1_067, "total_steps": 5},
    )
    trial = fx.make_trial(sweep, "inst-api", exception_type="NonZeroAgentExitCodeError", reward=None, trajectory=spent)
    final = {
        "type": "assistant",
        "error": error,
        "is_api_error_message": True,
        "message": {"content": [{"text": text}]},
    }
    result = {"type": "result", "terminal_reason": "api_error", "is_error": True}
    (trial / "agent" / "claude-code.txt").write_text(f"{json.dumps(final)}\n{json.dumps(result)}\n")

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-api")
    assert record["terminal_state"] == expected
    assert ("reward" in record["metrics"]) == (expected == AGENT_FAILURE)


def test_ungraded_trial_is_infra_failure(tmp_path, tracking_uri):
    """No exception but no reward means the verifier never ran: not an answer to score."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-ungraded", reward=None)

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-ungraded")
    assert record["terminal_state"] == INFRA_FAILURE
    assert "reward" not in record["metrics"]


# --- Idempotent import: novel, re-import, interrupted resume, changed artifacts.


def test_import_novel_once(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-1")
    summary = import_sweep(sweep, tracking_uri)
    assert (summary.imported, summary.skipped) == (1, 0)
    assert len(query_trials(tracking_uri)) == 1


def test_reimport_no_duplicate(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-1")
    import_sweep(sweep, tracking_uri)
    summary = import_sweep(sweep, tracking_uri)
    assert (summary.imported, summary.skipped) == (0, 1)
    assert len(query_trials(tracking_uri)) == 1


def test_interrupted_import_converges(tmp_path, tracking_uri):
    full = tmp_path / "sweep"
    fx.write_sweep_meta(full)
    fx.make_trial(full, "inst-1")
    fx.make_trial(full, "inst-2")
    fx.make_trial(full, "inst-3")

    partial = tmp_path / "partial"
    fx.write_sweep_meta(partial)
    fx.make_trial(partial, "inst-1")
    import_sweep(partial, tracking_uri)  # the interrupted first pass recorded one trial

    summary = import_sweep(full, tracking_uri)
    assert (summary.imported, summary.skipped) == (2, 1)
    trials = query_trials(tracking_uri)
    assert sorted(t["instance_id"] for t in trials) == ["inst-1", "inst-2", "inst-3"]


def test_changed_artifacts_rejected(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    trial = fx.make_trial(sweep, "inst-1")
    import_sweep(sweep, tracking_uri)

    before = _single(query_trials(tracking_uri), "inst-1")
    (trial / "verifier" / "reward.json").write_text(json.dumps({**fx.GRADED_REWARD, "reward": 1.0}))

    with pytest.raises(ImportMismatchError, match="artifacts changed"):
        import_sweep(sweep, tracking_uri)

    after = _single(query_trials(tracking_uri), "inst-1")
    assert after == before


# --- Invocation counts.


def test_uptake_count(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    calls = [fx.bash_call("c10r get handler"), fx.bash_call("c10r trace callers handler && c10r find core")]
    fx.make_trial(sweep, "inst-1", trajectory=fx.make_trajectory(calls))

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-1")
    assert record["metrics"]["uptake_count"] == 3


def test_uptake_zero(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-1", trajectory=fx.make_trajectory([fx.bash_call("cat pkg/core.py")]))

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-1")
    assert record["metrics"]["uptake_count"] == 0


def test_invocations_are_counted_at_command_boundaries(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    calls = [
        fx.bash_call("c10r get handler\nc10r get parser\nc10r get router"),
        fx.bash_call("c10r find Dataset | head -5"),
        fx.bash_call("grep -rn term /repo --exclude-dir=.c10r\ngrep -rn other /repo"),
        fx.bash_call("./c10r-wrapper.sh && git log --all --grep=fix"),
    ]
    fx.make_trial(sweep, "inst-1", trajectory=fx.make_trajectory(calls))

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-1")
    assert record["metrics"]["uptake_count"] == 4
    assert record["metrics"]["search_count"] == 2


def test_mixed_counts(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    calls = [fx.bash_call("c10r get handler")] + [fx.bash_call(f"grep -rn term{i} /repo") for i in range(20)]
    fx.make_trial(sweep, "inst-1", trajectory=fx.make_trajectory(calls))

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-1")
    assert record["metrics"]["uptake_count"] == 1
    assert record["metrics"]["search_count"] == 20


def test_native_search_tools_counted(tmp_path, tracking_uri):
    """Search happens through the agent's own Grep and Glob tools as well as through Bash."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    calls = [fx.tool_call("Grep", pattern="handler"), fx.tool_call("Glob", pattern="**/*.py"), fx.bash_call("rg x")]
    fx.make_trial(sweep, "inst-1", trajectory=fx.make_trajectory(calls))

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-1")
    assert record["metrics"]["search_count"] == 3
    assert record["metrics"]["uptake_count"] == 0


def test_toolless_steps_counted_as_zero(tmp_path, tracking_uri):
    """A step that called no tool omits `tool_calls`; counting must not treat that as missing data."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-1", trajectory=fx.make_toolless_trajectory())

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-1")
    assert record["metrics"]["uptake_count"] == 0
    assert record["metrics"]["search_count"] == 0


def test_instance_id_strips_the_arm_prefix(tmp_path, tracking_uri):
    """Pairing joins arms on the instance id, so the arm prefix Pier puts in the task name must come off."""
    baseline = tmp_path / "sweep-b"
    fx.write_sweep_meta(baseline, arm="baseline", instruction_set_version="none")
    fx.make_trial(baseline, "jazzband__tablib-613", arm="baseline")
    treatment = tmp_path / "sweep-t"
    fx.write_sweep_meta(treatment, arm="treatment")
    fx.make_trial(treatment, "jazzband__tablib-613", arm="treatment")

    import_sweep(baseline, tracking_uri)
    import_sweep(treatment, tracking_uri)

    ids = {t["instance_id"] for t in query_trials(tracking_uri)}
    assert ids == {"jazzband__tablib-613"}, "both arms must land on one instance id or no pair can form"


def test_wall_clock_from_timestamps(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    calls = [fx.bash_call("ls"), fx.bash_call("cat x"), fx.bash_call("ls /repo")]
    fx.make_trial(sweep, "inst-1", trajectory=fx.make_trajectory(calls, step_seconds=45.0))

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-1")
    assert record["metrics"]["wall_clock_s"] == 90.0


# --- Cross-run comparability.


def test_query_by_arm_and_version(tmp_path, tracking_uri):
    treatment_v1 = tmp_path / "sweep-t1"
    fx.write_sweep_meta(treatment_v1, arm="treatment", instruction_set_version="v1")
    fx.make_trial(treatment_v1, "inst-1")
    treatment_v2 = tmp_path / "sweep-t2"
    fx.write_sweep_meta(treatment_v2, arm="treatment", instruction_set_version="v2")
    fx.make_trial(treatment_v2, "inst-1")
    baseline = tmp_path / "sweep-b"
    fx.write_sweep_meta(baseline, arm="baseline", instruction_set_version="none")
    fx.make_trial(baseline, "inst-1")

    for sweep in (treatment_v1, treatment_v2, baseline):
        import_sweep(sweep, tracking_uri)
        shutil.rmtree(sweep)  # selection must work from the store alone

    selected = query_trials(tracking_uri, arm="treatment", instruction_set_version="v2")
    assert len(selected) == 1
    assert selected[0]["instruction_set_version"] == "v2"
    assert len(query_trials(tracking_uri, arm="treatment")) == 2
    assert len(query_trials(tracking_uri)) == 3


def test_task_characteristics_recorded(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-1", source_file_count=87, source_file_cue=True)

    import_sweep(sweep, tracking_uri)
    record = _single(query_trials(tracking_uri), "inst-1")
    assert record["metrics"]["source_file_count"] == 87
    assert record["metrics"]["source_file_cue"] == 1.0


def test_task_characteristics_relative_task_id_resolved_against_project_root(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    trial = fx.make_trial(sweep, "inst-1", source_file_count=13, source_file_cue=False)
    result_path = trial / "result.json"
    result = json.loads(result_path.read_text())
    result["task_id"] = {"path": "tasks/dev/treatment/inst-1"}
    result_path.write_text(json.dumps(result))

    import_sweep(sweep, tracking_uri, project_root=tmp_path)
    record = _single(query_trials(tracking_uri), "inst-1")
    assert record["metrics"]["source_file_count"] == 13


def test_task_characteristics_read_without_trajectory(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-1", source_file_count=201, source_file_cue=True)

    import_sweep(sweep, tracking_uri)
    task_dir = fx.task_toml_path(sweep, "treatment", "inst-1").parent
    # Remove the task tree and sweep artifacts.
    shutil.rmtree(task_dir.parent.parent.parent)
    shutil.rmtree(sweep)

    record = _single(query_trials(tracking_uri), "inst-1")
    assert record["metrics"]["source_file_count"] == 201
    assert record["metrics"]["source_file_cue"] == 1.0


def test_task_characteristics_missing_from_task_toml_raises(tmp_path, tracking_uri):
    """Reject stale or damaged task metadata instead of inventing defaults."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-1")
    fx.task_toml_path(sweep, "treatment", "inst-1").write_text("[metadata]\n")

    with pytest.raises(ValueError, match="source_file_count"):
        import_sweep(sweep, tracking_uri)
    assert query_trials(tracking_uri) == []


def test_task_characteristics_missing_task_tree_raises(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-1", write_task=False)

    with pytest.raises(ValueError, match="task tree not found"):
        import_sweep(sweep, tracking_uri)
    assert query_trials(tracking_uri) == []


def test_import_refuses_sweep_missing_a_declared_setting(tmp_path, tracking_uri):
    """Require every sweep to record the same setting keys."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-1")

    meta_path = sweep / "sweep-meta.json"
    trimmed = json.loads(meta_path.read_text())
    del trimmed["endpoint"]
    meta_path.write_text(json.dumps(trimmed))

    with pytest.raises(ValueError, match="endpoint"):
        import_sweep(sweep, tracking_uri)
    assert query_trials(tracking_uri) == []


def test_trial_without_result_json_is_skipped(tmp_path, tracking_uri):
    """Skip trials with no `result.json` and therefore no instance ID."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    fx.make_trial(sweep, "inst-finished")
    partial = fx.make_trial(sweep, "inst-cancelled")
    (partial / "result.json").unlink()

    summary = import_sweep(sweep, tracking_uri)
    assert summary.imported == 1
    assert [t["instance_id"] for t in query_trials(tracking_uri)] == ["inst-finished"]


def test_import_tolerates_an_arm_that_has_not_run(tmp_path, tracking_uri):
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)

    summary = import_sweep(sweep, tracking_uri)
    assert summary.imported == 0
    assert query_trials(tracking_uri) == []


def test_digest_ignores_agent_session_state(tmp_path, tracking_uri):
    """Exclude variable, potentially sensitive session state from evidence digests."""
    sweep = tmp_path / "sweep"
    fx.write_sweep_meta(sweep)
    trial = fx.make_trial(sweep, "inst-1")
    import_sweep(sweep, tracking_uri)

    sessions = trial / "agent" / "sessions"
    sessions.mkdir(parents=True, exist_ok=True)
    (sessions / "session-state.json").write_text('{"rotated": "between runs"}')

    summary = import_sweep(sweep, tracking_uri)
    assert summary.skipped == 1, "a changed session file must not look like changed evidence"
