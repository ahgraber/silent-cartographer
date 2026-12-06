# Delta: code-navigation

## ADDED Requirements

### Requirement: The index status report names the recorded environment

For each environment input the index's backend recorded with the index, the index status report SHALL name the recorded value, in the machine answer and in the human rendering alike.
The report SHALL name the recorded value, not the value in effect, so the two can differ when the report names a changed environment.
For an index whose backend recorded no environment input, the machine answer SHALL carry an empty list of inputs and the human rendering SHALL name none.

Serves: chosen-environment-is-named

#### Scenario: A Python index names its environment

- **GIVEN** a Python index built against an environment
- **WHEN** the index status is reported
- **THEN** the report names that environment's path

#### Scenario: A changed environment still names the recorded one

- **GIVEN** a Python workspace with no `.venv` or `venv` directory, indexed against an activated environment, in which a `.venv` directory is created afterward
- **WHEN** the index status is reported
- **THEN** the report names a changed environment as a staleness reason, and names the activated environment's path as the recorded environment

#### Scenario: A Rust index names no environment

- **GIVEN** a Rust index
- **WHEN** the index status is reported
- **THEN** the machine answer carries an empty list of environment inputs and the human rendering names none
