# Delta for MCP Surface

## ADDED Requirements

### Requirement: The server serves the agent skill

The server SHALL serve the agent skill as MCP resources to a client of either protocol era.
Each served file of the skill folder SHALL be byte-identical to the file of the same path that `c10r`'s skill installation command writes, when `c10r` is built from the same release as the server.
The server SHALL serve the skill whether or not a binary at its built surface version is installed.

Serves: agent-knows-when-to-use-c10r

#### Scenario: The skill matches the binary's skill

- **GIVEN** a server and a `c10r` built from the same release
- **WHEN** a client reads each served file of the skill
- **THEN** each file's content is byte-identical to the file of the same path that the binary's skill installation command writes

#### Scenario: The skill is served without a binary

- **GIVEN** a server started on a host where `c10r` cannot be found
- **WHEN** a client lists and reads the server's resources
- **THEN** the skill is listed and its content is returned

### Requirement: The server answers only through a binary at its built surface version

The server SHALL check, at startup and after each install, whether the binary it would run reports the command-surface version the server was built against.
A failed check SHALL NOT stop the server: it SHALL still accept connections, list its tools, give its instructions, and serve the skill.
Until a check succeeds, every tool other than `install_c10r` SHALL fail with a typed error that names `install_c10r` and is distinguishable from every index-state failure.
That error SHALL distinguish a binary that cannot be found or run from a binary that reports a different surface version; for a different version, it SHALL name both versions.

Serves: install-with-a-package-manager

#### Scenario: A matching surface version serves

- **GIVEN** an installed binary whose reported surface version equals the version the server was built against
- **WHEN** the server starts and a query tool is invoked
- **THEN** the tool returns its command's answer

#### Scenario: A differing surface version is a typed error

- **GIVEN** an installed binary whose reported surface version differs from the version the server was built against
- **WHEN** the server starts and a query tool is invoked
- **THEN** the tool fails with an error that names both versions and `install_c10r`, distinct from every index-state failure

#### Scenario: A missing binary is a distinct typed error

- **GIVEN** a host where the binary cannot be found or cannot be run
- **WHEN** the server starts and a query tool is invoked
- **THEN** the tool fails with an error that names the binary and `install_c10r`, distinct from a surface-version difference

#### Scenario: A failed check leaves the server reachable

- **GIVEN** a host where the binary cannot be found
- **WHEN** the server starts and a client connects
- **THEN** the client receives the instructions and the tool list

#### Scenario: Lifecycle tools also wait for a verified binary

- **GIVEN** a host where the binary cannot be found
- **WHEN** the build tool is invoked with its acknowledgment parameter set
- **THEN** the tool fails with the error that names `install_c10r`, and no confirmation is requested

### Requirement: `install_c10r` installs the release the server was built against

The server SHALL expose an `install_c10r` lifecycle tool.
On confirmed consent, the tool SHALL install the `silent-cartographer` release recorded when the server was built, through `uv tool install`, and SHALL then check the installed binary.
The confirmation SHALL name the release to be installed and, when a binary is present, the version it replaces.
When the check succeeds, later tool invocations SHALL answer through the installed binary without a server restart.
When a binary at the server's built surface version is already verified, the tool SHALL install nothing and report that the binary is current.

Serves: install-with-a-package-manager

#### Scenario: A confirmed install makes the tools answer

- **GIVEN** a host with `uv` and no `c10r`, and a client offering an elicitation capability
- **WHEN** `install_c10r` is invoked with its acknowledgment parameter set and the caller confirms
- **THEN** the recorded release is installed, and a query tool invoked afterwards on the same server returns its command's answer

#### Scenario: A uv-managed binary at another version is replaced

- **GIVEN** a `c10r` installed with `uv tool install` that reports a different surface version, and a client offering an elicitation capability
- **WHEN** `install_c10r` is invoked with its acknowledgment parameter set and the caller confirms
- **THEN** the confirmation named the installed version and the release that replaces it, and one `c10r` remains, at the recorded release

#### Scenario: A current binary is left alone

- **GIVEN** a verified binary at the server's built surface version
- **WHEN** `install_c10r` is invoked with its acknowledgment parameter set
- **THEN** nothing is installed, no confirmation is requested, and the tool reports that the binary is current

### Requirement: The server installs the agent skill

The server SHALL expose an `install_skill` lifecycle tool.
A confirmed invocation SHALL leave the invocation's workspace in the state the CLI's skill installation command leaves it, with the same options, and SHALL return that command's report of each path.

Serves: agent-knows-when-to-use-c10r

#### Scenario: A confirmed skill install matches the command

- **GIVEN** two copies of a git worktree with no installed skill
- **WHEN** `install_skill` is invoked with its acknowledgment parameter set and the caller confirms in one copy, and the skill installation command runs in the other
- **THEN** both copies hold the same files and links, and the tool's report names the same paths with the same outcomes

### Requirement: `install_c10r` never leaves two binaries

`install_c10r` SHALL refuse, before it installs anything, when an install would leave a host with a second `c10r` beside the one the server found.
That is the case when the server found a binary at another surface version that `uv tool install` did not install, or when the binary was named through the binary-path setting.
The refusal SHALL name the existing binary's path and its surface version, explain that a second install would leave the server running the existing binary, and state two remedies: update that binary the way it was installed, or remove it and invoke `install_c10r` again.
When `uv` cannot be run, the tool SHALL refuse, explain that the install needs `uv`, and name the command that performs the install.

Serves: install-with-a-package-manager

#### Scenario: A binary installed another way is refused

- **GIVEN** a `c10r` at another surface version that was not installed with `uv tool install`
- **WHEN** `install_c10r` is invoked with its acknowledgment parameter set
- **THEN** nothing is installed, no confirmation is requested, and the refusal names the binary's path and both remedies

#### Scenario: A binary named by the binary-path setting is refused

- **GIVEN** a server whose binary-path setting names a `c10r` at another surface version
- **WHEN** `install_c10r` is invoked with its acknowledgment parameter set
- **THEN** nothing is installed, and the refusal names that path and both remedies

#### Scenario: A host without uv is refused with the install command

- **GIVEN** a host with no `c10r` and no runnable `uv`
- **WHEN** `install_c10r` is invoked with its acknowledgment parameter set
- **THEN** nothing is installed, and the refusal names the command that installs the recorded release

## MODIFIED Requirements

### Requirement: The server states when to prefer it

> Previously: the instructions named recoveries for index-state failures only, and did not mention the skill.

The server SHALL provide instructions, to a client of either protocol era, that state when to prefer these tools over textual search, what the graph covers and does not, how to recover from each index-state failure a tool can report, and how to recover when the binary is missing or reports a different surface version.
The instructions SHALL state that the agent skill is available from the server.

Serves: agent-knows-when-to-use-c10r, install-with-a-package-manager

#### Scenario: Instructions reach a client of either era

- **GIVEN** a running server and a client of either protocol era
- **WHEN** it connects
- **THEN** it receives the server's instructions

#### Scenario: Instructions state the coverage boundary and the recoveries

- **GIVEN** the server's instructions
- **WHEN** they are read
- **THEN** they name each tool, state what the graph covers and when to use textual search instead, and name the recovery for each index-state failure category

#### Scenario: Instructions name the binary recovery and the skill

- **GIVEN** the server's instructions
- **WHEN** they are read
- **THEN** they name `install_c10r` as the recovery for a missing or mismatched binary, and state that the agent skill is available

### Requirement: The server runs the binary it verified

> Previously: the server verified the binary once, at startup.

Every invocation SHALL execute the binary that the most recent successful check verified, whatever workspace the invocation resolves to.

Serves: install-with-a-package-manager

#### Scenario: The verified binary is run from any workspace

- **GIVEN** a server whose binary was located through a path relative to the directory it started in
- **WHEN** a tool is invoked against a workspace containing a different executable at that same relative path
- **THEN** the answer comes from the binary the startup check verified, not from the one in the workspace

#### Scenario: An installed binary is run after the install

- **GIVEN** a server whose startup check failed, and a confirmed `install_c10r` invocation that succeeded
- **WHEN** a query tool is invoked
- **THEN** the answer comes from the binary the install put in place

### Requirement: Lifecycle tools require an explicit acknowledgment

> Previously: the requirement covered `build` and the hook-installation tool, named `hooks_install`, only.

The lifecycle tools are `build`, `install_hooks`, `install_c10r`, and `install_skill`; each install tool's name starts with `install_`.
A lifecycle tool SHALL NOT perform its operation unless the invocation explicitly sets that tool's acknowledgment parameter.
An unacknowledged invocation SHALL leave every store, file, and repository it would have touched unchanged, and SHALL be refused with a diagnostic stating the operation's cost and how to proceed.

Serves: install-with-a-package-manager

#### Scenario: An unacknowledged build changes nothing

- **GIVEN** a workspace with no built index
- **WHEN** the build tool is invoked without its acknowledgment parameter set
- **THEN** no store is created and the refusal states the cost of building and how to proceed

#### Scenario: An acknowledged build proceeds

- **GIVEN** a workspace with no built index
- **WHEN** the build tool is invoked with its acknowledgment parameter set
- **THEN** the index is built and the tool returns the command's answer

#### Scenario: An unacknowledged hook installation writes nothing

- **GIVEN** a git worktree with no refresh hooks installed
- **WHEN** `install_hooks` is invoked without its acknowledgment parameter set
- **THEN** no file is written and the refusal states what the operation would write and how to proceed

#### Scenario: An acknowledged hook installation proceeds

- **GIVEN** a git worktree with no refresh hooks installed
- **WHEN** `install_hooks` is invoked with its acknowledgment parameter set
- **THEN** the refresh hooks are installed and the tool returns the command's answer

#### Scenario: An unacknowledged binary install installs nothing

- **GIVEN** a host with no `c10r`
- **WHEN** `install_c10r` is invoked without its acknowledgment parameter set
- **THEN** nothing is installed and the refusal states that the install downloads `c10r` from PyPI and how to proceed

#### Scenario: An unacknowledged skill install writes nothing

- **GIVEN** a git worktree with no installed skill
- **WHEN** `install_skill` is invoked without its acknowledgment parameter set
- **THEN** no file is written and the refusal states what the operation would write and how to proceed

## REMOVED Requirements

### Requirement: The server refuses a surface it was not built against

Removed because: the server no longer refuses to start on a missing binary or a different surface version; it starts and offers to install the matching release.
"The server answers only through a binary at its built surface version" replaces it and keeps the distinct, typed failure for each case.
