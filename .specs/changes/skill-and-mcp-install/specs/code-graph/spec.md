# Delta for Code Graph

## ADDED Requirements

### Requirement: A Python build reads packages only from its resolved environment

A Python build SHALL resolve third-party packages only from the environment that the requirement "One rule resolves the Python environment" chose.
Its success and its index SHALL NOT depend on whether that environment contains pip, on any other interpreter or pip on `PATH`, or on any pip configuration.
This SHALL hold for each Python indexer.

Serves: python-build-without-pip

#### Scenario: An environment without pip builds

- **GIVEN** a Python workspace whose `.venv` was created without pip and holds an installed third-party package that the workspace imports
- **WHEN** a build runs with each Python indexer
- **THEN** each build succeeds, and a reference from the workspace into that package resolves to the package installed in `.venv`

#### Scenario: Another pip on the path does not affect the build

- **GIVEN** a Python workspace whose `.venv` has no pip, and a `PATH` whose first `pip3` and `pip` fail on every invocation
- **WHEN** a build runs with each Python indexer
- **THEN** each build succeeds, and its index equals the index built with a `PATH` that has no pip

#### Scenario: Packages of another interpreter are not resolved

- **GIVEN** a Python workspace whose `.venv` has no pip and lacks a package, and a `PATH` whose first `pip3` belongs to an interpreter that has that package installed
- **WHEN** a build runs with each Python indexer
- **THEN** no reference from the workspace resolves into the other interpreter's copy of that package
