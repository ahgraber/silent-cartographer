# Delta for Eval Arms

## MODIFIED Requirements

### Requirement: Index Build Cost Recording

> Previously: the first sentence ended with a clause on why the one-time cost is recorded.

The build manifest SHALL carry, for each treatment-arm task whose image was built, that task's index build wall-clock time and resulting index size.
Merging further build records into a manifest SHALL preserve the entries earlier builds recorded, and SHALL replace an entry only for a task the current records measure again.

The manifest is a captured artifact rather than report content; no requirement obliges the report to render it.

#### Scenario: Manifest carries each built task's index cost

- **GIVEN** build records from a treatment-arm image build
- **WHEN** they are merged into the build manifest
- **THEN** the manifest carries each recorded task's index build wall-clock time and index size

#### Scenario: An interrupted build keeps what it measured

- **GIVEN** a manifest holding entries from an earlier build
- **WHEN** records from a later build covering only some of those tasks are merged
- **THEN** the manifest retains the entries the later build did not measure and replaces those it did

#### Scenario: An incomplete record is refused

- **GIVEN** a build record missing the task identity, the wall-clock time, or the index size
- **WHEN** it is merged
- **THEN** the merge is refused and the existing manifest is left unchanged

### Requirement: Recorded Settings Immutability

> Previously: the first clause ended with a "so that" rationale about relabeling trials.

Rendering a run configuration into a directory that already holds trials SHALL be refused when a previously recorded setting has changed; a refusal SHALL leave every arm's recorded settings unaltered.

#### Scenario: Changed setting refuses the render

- **GIVEN** a run directory holding trials recorded under a given model and resource caps
- **WHEN** a configuration with a different model is rendered into it
- **THEN** the render is refused and names the settings that changed

#### Scenario: Refusal leaves the directory untouched

- **GIVEN** a render that is refused for one arm
- **WHEN** the run directory is inspected
- **THEN** no arm's recorded settings have changed

#### Scenario: A setting the record never carried is not a conflict

- **GIVEN** a run directory whose recorded settings predate a newly added setting
- **WHEN** a configuration carrying that setting is rendered into it
- **THEN** the render proceeds and records the new setting

### Requirement: Blocked Arm Interleaving

> Previously: the requirement ended with a "so that" clause about confining an arm to one window.

The runner SHALL divide the stable issue order into fixed-size blocks and run both arms within each block, and SHALL reverse which arm leads from one block to the next.

#### Scenario: Both arms run within each block

- **GIVEN** a paired sweep over a subset spanning several blocks
- **WHEN** the run plan is inspected
- **THEN** every block schedules both arms over the same issues

#### Scenario: Leading arm alternates between blocks

- **GIVEN** a run plan spanning at least two blocks
- **WHEN** the leading arm of consecutive blocks is compared
- **THEN** the leading arm differs between them

### Requirement: Endpoint Probe

> Previously: the runner sent one generation request and waited a fixed timeout; the requirement also gave a rationale for ignoring health responses.

Before each runner invocation, the runner SHALL stop without starting that invocation when the arm's model endpoint does not answer a generation request.
A health or model-listing response SHALL NOT count as an answer.

#### Scenario: Unresponsive endpoint stops the run

- **GIVEN** a planned run whose next invocation targets an endpoint that accepts connections but does not answer generation requests
- **WHEN** the runner reaches that invocation
- **THEN** the runner exits non-zero, records the endpoint failure, and starts no trial of that invocation

#### Scenario: Responsive endpoint lets the invocation start

- **GIVEN** a planned run whose endpoint answers a generation request
- **WHEN** the runner reaches the invocation
- **THEN** the invocation starts
