# Delta: mcp-surface

## ADDED Requirements

### Requirement: The server never passes an activated environment to c10r

Every `c10r` invocation the server runs SHALL run without an activated environment, whatever activated environment the server's own process carries, so that `c10r` resolves each workspace's environment as it does from a shell with none activated.

Serves: one-environment-per-workspace

#### Scenario: The server's own environment is withheld

- **GIVEN** a server launched so that its process carries its own Python environment as the activated environment
- **WHEN** a tool call runs `c10r`
- **THEN** `c10r` runs with no activated environment

#### Scenario: An environment inherited from the client is withheld

- **GIVEN** a server whose process inherits an activated environment from its client
- **WHEN** a tool call runs `c10r` for a workspace with a `.venv` directory
- **THEN** `c10r` runs with no activated environment, and a build resolves the workspace's `.venv` directory

#### Scenario: An MCP build of a terminal-built index stays current

- **GIVEN** a Python workspace with a `.venv` directory, indexed from a terminal with no activated environment, and a server whose process carries an activated environment
- **WHEN** a query tool and then the build tool run against that workspace through the server
- **THEN** the query reports no changed environment, and the build reports the index already current
