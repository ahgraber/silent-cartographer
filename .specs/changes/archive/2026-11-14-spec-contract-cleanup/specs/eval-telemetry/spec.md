# Delta for Eval Telemetry

## MODIFIED Requirements

### Requirement: Complete Trial Capture

> Previously: the requirement carried a rationale clause for the pending rule and did not state which outcomes carry the agent-failure and infrastructure-failure states; a trial that reached its spend cap was graded on the answer it left as a completed trial.

For every scheduled trial that recorded an outcome, the experiment store SHALL contain exactly one record carrying the trial's identity (dataset revision, instance, arm, agent, model, attempt, platform, and — for treatment trials — instruction-set version), the pre-run task characteristics recorded with its task, its terminal state, its cost totals, its reward scores, its invocation counts, and its raw trajectory and reward artifacts where they exist.

A trial that ended before the agent finished, because the agent reached one of its limits (the execution timeout, the turn cap, the spend cap, or the output ceiling), SHALL carry the agent-failure state and empty-answer reward scores.
A trial whose agent finished on its own but left a missing or unparseable answer SHALL carry the completed state, empty-answer reward scores, and the unparsed marker.
A trial that ended through a provisioning, container, harness, or model-endpoint fault independent of the agent SHALL carry the infrastructure-failure state and no reward scores.

A trial killed before it recorded an outcome SHALL NOT be imported; such a trial SHALL be reported as pending so it can be run again.

#### Scenario: Graded treatment trial captured

- **GIVEN** a completed treatment trial with a parsed answer
- **WHEN** import runs over the trial's outputs
- **THEN** one record exists carrying identity, the task's pre-run characteristics, cost totals, reward scores, uptake, and attached trajectory and reward artifacts

#### Scenario: Unparsed trial still captured

- **GIVEN** a completed trial whose answer was scored as empty for being unparseable
- **WHEN** import runs
- **THEN** one record exists carrying the empty-answer scores and the unparsed marker

#### Scenario: Baseline trial captured with zero uptake

- **GIVEN** a completed baseline trial
- **WHEN** import runs
- **THEN** one record exists and its uptake count is zero

#### Scenario: Agent-failure trial captured

- **GIVEN** a scheduled trial that ended in timeout or budget exhaustion
- **WHEN** import runs
- **THEN** one record exists carrying the agent-failure terminal state, empty-answer reward scores, and the cost totals consumed before failure

#### Scenario: Infrastructure-failure trial captured

- **GIVEN** a scheduled trial that failed on provisioning before the agent acted
- **WHEN** import runs
- **THEN** one record exists carrying the infrastructure-failure terminal state and no reward scores

#### Scenario: Endpoint failure during an episode captured as infrastructure failure

- **GIVEN** a scheduled trial that consumed tokens and then ended because the model endpoint refused or stopped answering
- **WHEN** import runs
- **THEN** one record exists carrying the infrastructure-failure terminal state and no reward scores

#### Scenario: Output ceiling captured as agent failure

- **GIVEN** a scheduled trial that ended because one agent response exceeded the configured output ceiling
- **WHEN** import runs
- **THEN** one record exists carrying the agent-failure terminal state

#### Scenario: Turn or spend cap captured as agent failure

- **GIVEN** a scheduled trial whose agent stopped because it reached its turn cap or its spend cap, once for each cap
- **WHEN** import runs
- **THEN** each record carries the agent-failure terminal state and empty-answer reward scores

#### Scenario: Trial killed before recording an outcome reported as pending

- **GIVEN** a scheduled trial whose run was interrupted before it wrote its outcome
- **WHEN** import runs and the arm's pending instances are listed
- **THEN** no record exists for that trial and its instance is listed as pending

### Requirement: Cross-Run Comparability

> Previously: the requirement ended with a "so that" clause about the trajectory and task tree.

Recorded trials SHALL be selectable by instance, arm, and instruction-set version, and each trial's record SHALL carry its pre-run task characteristics as recorded values.

#### Scenario: Selection by arm and version

- **GIVEN** a store holding trials from two arms and two instruction-set versions
- **WHEN** trials are selected by one arm and one version
- **THEN** exactly the matching trials return

#### Scenario: Task characteristics read from the store

- **GIVEN** a store holding a paired run's trials
- **WHEN** the task-level analyses read each trial's pre-run task characteristics
- **THEN** each trial's pre-run task characteristics are present on its record
