# Delta for Eval Analysis

## MODIFIED Requirements

### Requirement: Registered Claims

> Previously: the requirement fixed the accuracy boundary at `0.025` and the token-use ratio boundary at `1.10`.

The analysis SHALL evaluate the claims registered before the frozen run against the accuracy boundary that the criteria input declares and against a token-use ratio boundary of `1.00` plus the token-use boundary that the criteria input declares.
Before the frozen run, the criteria input SHALL declare `total_tokens` as the primary token-use metric, the interval methods and confidence levels, both reference boundaries, and the failure-state scoring policy.
For accuracy, superiority requires a one-sided 95% lower score bound above `0`; non-inferiority requires that bound above the negated accuracy boundary; equivalence requires the two-sided 90% score interval inside the range from the negated accuracy boundary to the accuracy boundary; harm requires a one-sided 95% upper score bound below `0`; and material harm requires that bound below the negated accuracy boundary.
For token use, superiority requires a one-sided 95% upper bootstrap ratio bound below `1.00`; non-inferiority requires that bound below the token-use ratio boundary; harm requires a one-sided 95% lower bootstrap ratio bound above `1.00`; and material harm requires that bound above the token-use ratio boundary.
Token-use equivalence SHALL NOT be registered.
The analysis SHALL evaluate each applicable claim independently and SHALL NOT combine the accuracy and token-use results into one outcome.

#### Scenario: Every registered claim reported

- **GIVEN** a completed frozen run and pre-declared criteria
- **WHEN** the analysis runs
- **THEN** the report states the outcome of every claim registered for each axis, the criteria applied, and the observed effect estimates

#### Scenario: Overlapping claims both reported

- **GIVEN** paired results whose accuracy upper bound is below zero and whose lower bound is above the negated accuracy boundary
- **WHEN** the analysis runs
- **THEN** the report states both the harm claim and the non-inferiority claim as supported

#### Scenario: Non-inferiority checks use the declared boundaries

- **GIVEN** criteria that declare an accuracy boundary of `0.025` and a token-use boundary of `0.10`
- **WHEN** the analysis runs
- **THEN** accuracy non-inferiority is checked against a lower score bound of `-0.025` and token-use non-inferiority is checked against an upper bootstrap ratio bound of `1.10`

#### Scenario: No combined verdict

- **GIVEN** a completed analysis
- **WHEN** the report is inspected
- **THEN** no reported field states a single pass, fail, or adoption outcome across the two axes

### Requirement: Summary Report

> Previously: the scenario "Boundaries drawn when the interval crosses them" sat under this requirement; it now sits under Registered Plots.

The analysis SHALL produce a report containing arm-level summaries per metric, paired effect estimates, the paired accuracy outcome table, the distribution of per-trajectory token ratios with the median paired ratio and the ratio of total tokens beside the mean paired log ratio, paired per-instance deltas, uptake and search-displacement summaries, failure and exclusion summaries, and the registered plots.
The report SHALL state numeric results before formal claims and interpretation.
It SHALL label exploratory findings and SHALL NOT convert a formal claim that lacks support into a negative product decision.

#### Scenario: Report contents

- **GIVEN** a store holding a paired run's trials
- **WHEN** the analysis runs
- **THEN** one report renders arm-level summaries, paired effect estimates, the paired accuracy outcome table, the token-ratio distribution with all three token summaries, paired deltas, uptake and search-displacement summaries, and failure and exclusion summaries

<!-- modified-removes: Boundaries drawn when the interval crosses them -->

#### Scenario: Results precede interpretation

- **GIVEN** a completed analysis
- **WHEN** the report is inspected
- **THEN** numeric results appear before formal claims and interpretation, and exploratory findings carry an explicit label

### Requirement: Registered Plots

> Previously: plot 1 shaded `-0.025` to `+0.025` and plot 2 drew a reference line at `1.10`; the boundary-drawing scenario sat under Summary Report.

The analysis SHALL render these four plots:

1. Paired localization accuracy SHALL show the four paired outcome counts beside the paired hit-rate difference and its two-sided 95% Tango score interval, with a line at `0` and a shaded region from the negated accuracy boundary to the accuracy boundary that the criteria input declares.
2. Paired token-ratio distribution SHALL show an equal-width histogram on a log scale, an observation rug, a box-and-whisker summary, the geometric mean and its two-sided 95% percentile-bootstrap interval, the median, and reference lines at `1.00` and at the token-use ratio boundary.
3. Comparative token summaries SHALL show arm-level box-and-whisker plots for `total_tokens` and average tokens per turn on log scales, with paired observations connected.
4. Turn count and average turn size SHALL use separate arm panels to plot average tokens per turn against turns used, with distinct hit and miss markers and curves for equal `total_tokens` values.

Average tokens per turn SHALL equal `total_tokens / total_steps`.

#### Scenario: All registered plots render

- **GIVEN** a completed paired analysis
- **WHEN** the report renders its plots
- **THEN** it emits all four registered plots with the required observations, summaries, intervals, and applicable reference boundaries

#### Scenario: Boundaries drawn when the interval crosses them

- **GIVEN** a paired run whose confidence interval crosses a reference boundary
- **WHEN** the registered plots render
- **THEN** each applicable comparison plot still draws its reference boundary

### Requirement: Reproducible Trajectory-Level Output

> Previously: the requirement ended with a "so that" clause about reproducing estimates and applying other boundaries.

The analysis SHALL emit the per-trajectory data the report is computed from.

#### Scenario: Per-trajectory data emitted

- **GIVEN** a completed analysis
- **WHEN** its outputs are inspected
- **THEN** they include the per-trajectory measures and per-instance pairings behind every reported estimate
