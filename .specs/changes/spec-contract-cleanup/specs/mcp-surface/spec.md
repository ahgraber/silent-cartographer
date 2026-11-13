# Delta for MCP Surface

## MODIFIED Requirements

### Requirement: Tools mirror query commands

> Previously: each tool accepted the bounding and projection controls of its command, with a rationale; a source position was not required in every unit.

The server SHALL expose exactly one tool per query command it covers — `get`, `trace`, `find`, `search`, `similar`, `clones`, and `impact` — named for that command, and SHALL NOT expose a tool that answers a question no single command answers.
Each tool SHALL accept every input its mirrored command uses to choose the subject, relation, scope, and rows of its answer.
A tool that accepts a source position SHALL accept it in every unit its mirrored command accepts.

Serves: tools-not-shell

#### Scenario: Tool list enumerates the mirrored commands

- **GIVEN** a running server
- **WHEN** a client lists the available tools
- **THEN** the list names one tool per covered query command and nothing else beyond the lifecycle tools

#### Scenario: An uncovered command has no tool

- **GIVEN** a running server
- **WHEN** a client lists the available tools
- **THEN** no tool corresponds to a command that removes the stored index

#### Scenario: Bounding controls reach the command

- **GIVEN** a workspace whose index holds more matches than a requested cap
- **WHEN** a tool is invoked with that cap
- **THEN** the answer carries no more results than the cap and discloses that the result set was truncated

#### Scenario: The clones tool is listed

- **GIVEN** a running server
- **WHEN** a client lists the available tools
- **THEN** the list names a `clones` tool

#### Scenario: Many subjects reach similar in one tool call

- **GIVEN** a workspace with three indexed symbols
- **WHEN** the `similar` tool is invoked once with the three references as its subject list
- **THEN** the answer holds three per-subject answers in list order

#### Scenario: Exclusions reach similar

- **GIVEN** a subject whose `similar` answer holds a row carrying `tests_subject`
- **WHEN** the `similar` tool is invoked for the subject excluding `tests_subject`
- **THEN** the answer holds no row carrying `tests_subject`

#### Scenario: A byte-offset position reaches a position-taking tool

- **GIVEN** a workspace whose index holds a symbol enclosing a known byte offset of a file
- **WHEN** a tool that accepts a source position (such as `get`, `similar`, or `clones`) is invoked with that file's path and byte offset as its source position
- **THEN** the answer is the answer its mirrored command returns for the same position given as `path:byte_offset` under `--position byte`

### Requirement: Command failures surface as typed tool errors

> Previously: the first sentence carried its reason.

Every non-success outcome of a mirrored command SHALL surface as a tool error that distinguishes the command's exit category and preserves the command's own diagnostic text.
A successful outcome SHALL NOT surface as an error, a typed-empty answer included.

#### Scenario: An absent index is a distinct error naming its recovery

- **GIVEN** a workspace with no built index
- **WHEN** a query tool is invoked against it
- **THEN** the error identifies the absent-index category and carries the diagnostic naming the rebuild

#### Scenario: An incompatible store is distinct from an absent index

- **GIVEN** a store recorded under a different schema version than the installed binary expects
- **WHEN** a query tool is invoked against it
- **THEN** the error identifies the incompatible-store category, distinct from the absent-index category

#### Scenario: An unrecognized store is distinct

- **GIVEN** a file at the index path that the binary does not recognize as its own store
- **WHEN** a query tool is invoked against it
- **THEN** the error identifies the unrecognized-store category, distinct from the absent-index and incompatible-store categories

#### Scenario: A rejected invocation is a usage error

- **GIVEN** a tool invoked with a value outside an enumerated parameter's accepted set
- **WHEN** the invocation is made
- **THEN** the error identifies the usage category and names the accepted values

#### Scenario: A missing language indexer is distinct

- **GIVEN** a workspace whose required language indexer is not installed
- **WHEN** a tool that needs it is invoked
- **THEN** the error identifies the indexer-or-setup category, distinct from every index-state category

#### Scenario: A typed-empty answer is not an error

- **GIVEN** a query that resolves correctly and stands in no instance of the requested relation
- **WHEN** it is invoked as a tool
- **THEN** the tool returns a result rather than raising an error
