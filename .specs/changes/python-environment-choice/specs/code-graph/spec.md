# Delta: code-graph

## ADDED Requirements

### Requirement: One rule resolves the Python environment

A Python build SHALL resolve the interpreter environment its index resolves against from the first of these sources that names one:

1. the environment the selected indexer's project configuration declares;
2. the `--environment` option;
3. a `.venv` directory in the workspace root, then a `venv` directory in the workspace root;
4. the environment the existing index of the workspace was built against, while that path is still a directory;
5. the activated environment named by `$VIRTUAL_ENV`.

When no source names an environment, the build SHALL refuse as the baseline requires for an unresolvable environment.
When the `--environment` option names a path that is not a directory, or an environment other than one the project configuration declares, the build SHALL refuse with a typed setup error that names the path and the declaration, and SHALL NOT resolve the environment from another source.
When the project configuration declares an environment that is not a directory, the build SHALL refuse with a typed setup error that names the declaration.
When the rule reaches `$VIRTUAL_ENV` and it names a path that is not a directory, the build SHALL refuse with a typed setup error that names the variable and the path.
When a declared environment is a directory that cannot be used as an environment, the build's error SHALL name the declaration as the setting to change, and SHALL NOT direct the user to `--environment`.
For either indexer, a declared path SHALL be read with a leading `~` as the home directory and each `$NAME` or `${NAME}` as the value of that environment variable; when a variable it names is not set, the build SHALL refuse with a typed setup error that names the variable and the declaration.
The environment in effect for a query or for the index status report SHALL be the one this rule resolves without the `--environment` option, so the verdict does not depend on the caller's activated environment while any earlier source names one.

Serves: one-environment-per-workspace

#### Scenario: A pyright declaration names the environment for scip-python

- **GIVEN** a Python workspace with a `.venv` directory, whose pyright configuration declares another environment
- **WHEN** a build runs with scip-python and without `--environment`
- **THEN** the index resolves against the declared environment, and the recorded environment is the declared one

#### Scenario: A ty declaration names the environment for ty-scip

- **GIVEN** a Python workspace with a `.venv` directory, whose ty configuration declares another environment
- **WHEN** a build runs with ty-scip and without `--environment`
- **THEN** the index resolves against the declared environment, and the recorded environment is the declared one

#### Scenario: An option that conflicts with a declaration refuses

- **GIVEN** a Python workspace whose configuration for the selected indexer declares an environment
- **WHEN** a build runs with `--environment` naming a different environment
- **THEN** the build refuses with a typed setup error naming both, and no index is persisted from the attempt

#### Scenario: A missing declared environment refuses

- **GIVEN** a Python workspace whose configuration for the selected indexer declares a path that does not exist
- **WHEN** a build runs
- **THEN** the build refuses with a typed setup error naming the declaration, and no index is persisted from the attempt

#### Scenario: A declared environment that cannot be used names the declaration to change

- **GIVEN** a Python workspace whose configuration for the selected indexer declares a directory that holds no interpreter
- **WHEN** a build runs
- **THEN** the build fails with an error that names the declaration as the setting to change and does not direct the user to `--environment`, and no index is persisted from the attempt

#### Scenario: A home-relative declaration resolves the same for either indexer

- **GIVEN** a Python workspace whose configuration for the selected indexer declares an environment under `~`
- **WHEN** a build runs with either indexer
- **THEN** the index resolves against that environment in the home directory, and the recorded environment is its full path

#### Scenario: A declaration that names an unset variable refuses

- **GIVEN** a Python workspace whose configuration for the selected indexer declares an environment through a variable that is not set, `$HOME` for a leading `~` included
- **WHEN** a build runs
- **THEN** the build refuses with a typed setup error naming the variable and the declaration

#### Scenario: The option outranks the workspace directory

- **GIVEN** a Python workspace with a `.venv` directory and no declaration
- **WHEN** a build runs with `--environment` naming another environment
- **THEN** the index resolves against the named environment

#### Scenario: A missing option path refuses instead of falling back

- **GIVEN** a Python workspace with a `.venv` directory
- **WHEN** a build runs with `--environment` naming a path that does not exist
- **THEN** the build refuses with a typed setup error naming that path, and no index is persisted from the attempt

#### Scenario: A missing activated environment refuses

- **GIVEN** a Python workspace with no declaration, no `.venv` or `venv` directory, and no existing index
- **WHEN** a build runs without `--environment`, with `$VIRTUAL_ENV` naming a path that does not exist
- **THEN** the build refuses with a typed setup error naming `$VIRTUAL_ENV` and that path, and no index is persisted from the attempt

#### Scenario: The workspace directory outranks an activated environment

- **GIVEN** a Python workspace with a `.venv` directory and no declaration
- **WHEN** a build runs without `--environment`, with `$VIRTUAL_ENV` naming another environment
- **THEN** the index resolves against the `.venv` directory

#### Scenario: `.venv` outranks `venv`

- **GIVEN** a Python workspace with both a `.venv` and a `venv` directory and no declaration
- **WHEN** a build runs without `--environment` and without `$VIRTUAL_ENV`
- **THEN** the index resolves against the `.venv` directory

#### Scenario: A rebuild keeps an environment chosen by the option

- **GIVEN** a Python workspace with no declaration and no `.venv` or `venv` directory, whose index was built with `--environment` naming an environment
- **WHEN** a build runs again without `--environment`, with `$VIRTUAL_ENV` naming another environment
- **THEN** the index resolves against the environment the existing index was built against

#### Scenario: Another workspace's index does not name the environment

- **GIVEN** an index built for another workspace against an environment chosen with `--environment`, and a Python workspace with no declaration and no `.venv` or `venv` directory
- **WHEN** this workspace is built over that index without `--environment`, with `$VIRTUAL_ENV` naming an environment
- **THEN** the index resolves against the activated environment

#### Scenario: A removed recorded environment is not reused

- **GIVEN** a Python workspace with no declaration and no `.venv` or `venv` directory, whose index was built against an environment that has since been deleted
- **WHEN** a build runs without `--environment`, with `$VIRTUAL_ENV` naming an environment
- **THEN** the index resolves against the activated environment

#### Scenario: The activated environment is the last source

- **GIVEN** a Python workspace with no declaration, no `.venv` or `venv` directory, and no existing index
- **WHEN** a build runs without `--environment`, with `$VIRTUAL_ENV` naming an environment
- **THEN** the index resolves against the activated environment

#### Scenario: A query ignores an activated environment while the workspace names one

- **GIVEN** a Python workspace with a `.venv` directory, indexed against it
- **WHEN** a query runs with `$VIRTUAL_ENV` naming another environment
- **THEN** the answer reports no changed environment

#### Scenario: A query answers fresh for an environment chosen by the option

- **GIVEN** a Python workspace with no declaration and no `.venv` or `venv` directory, indexed with `--environment` naming an environment
- **WHEN** a query runs without `$VIRTUAL_ENV`
- **THEN** the answer reports no changed environment

#### Scenario: A changed declaration marks the index stale

- **GIVEN** a Python workspace indexed against the environment its configuration declares
- **WHEN** the declaration is edited to name another environment and a query runs
- **THEN** the answer reports a changed environment

#### Scenario: A refresh hook keeps the workspace environment

- **GIVEN** a Python workspace with a `.venv` directory, indexed against it, with the refresh hooks installed
- **WHEN** a commit is made from a shell whose `$VIRTUAL_ENV` names another environment
- **THEN** the hook's rebuild resolves the `.venv` directory, and the recorded environment does not change

### Requirement: A build names the environment it resolved

For each environment input the selected backend declares material to the index, a build's human answer and machine answer SHALL name the value the build resolved and the source that chose it.
This SHALL hold for a build that analyzes the workspace and for a build that finds the stored index already current.
For a backend that declares no environment input, the machine answer SHALL carry an empty list of inputs and the human answer SHALL name none.

Serves: chosen-environment-is-named

#### Scenario: Each source is named

- **GIVEN** five Python workspaces, each resolving its environment from a different source of the resolution rule
- **WHEN** each is built
- **THEN** both answers of each build name the resolved environment's path and its source

#### Scenario: An already-current build names the environment

- **GIVEN** a Python workspace whose stored index is already current
- **WHEN** the build runs again without the explicit rebuild option
- **THEN** no analysis runs, and both answers name the environment path and its source

#### Scenario: A Rust build names no environment

- **GIVEN** a Rust workspace
- **WHEN** the build runs
- **THEN** the machine answer carries an empty list of environment inputs and the human answer names none
