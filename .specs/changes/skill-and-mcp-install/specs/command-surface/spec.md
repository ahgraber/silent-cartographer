# Delta for Command Surface

## ADDED Requirements

### Requirement: Agent skill content

The system SHALL carry one agent skill in the Agent Skills format: a `SKILL.md` file whose frontmatter holds a `name` and a `description`.
The skill SHALL state when to prefer c10r over text search, what the index covers, and which command answers each of these questions: where a symbol is defined and used, what depends on a symbol before it changes, what a Git diff could affect, how code is structured, and where code that does a described thing is.
Every command the skill names SHALL be a command the surface index of the same build reports.
For a Python workspace, the skill SHALL state the order of sources in the requirement "One rule resolves the Python environment", that an activated environment is the last source, when `--environment` is needed, and what a changed-environment staleness reason means.
It SHALL direct an agent to read the environment in use from the build answer or the index status report before it reasons about which packages the index resolves against.

Serves: agent-knows-when-to-use-c10r

#### Scenario: The skill names only real commands

- **GIVEN** a build's skill and the same build's surface index
- **WHEN** each command the skill names is looked up in the surface index
- **THEN** every command is found

#### Scenario: The skill states the Python environment order

- **GIVEN** a build's skill
- **WHEN** its Python environment guidance is compared with the requirement "One rule resolves the Python environment"
- **THEN** the skill lists the same sources in the same order and names the build answer and the index status report as the place to read the environment in use

#### Scenario: The skill is a valid Agent Skills file

- **GIVEN** a build's skill
- **WHEN** its frontmatter is parsed
- **THEN** it holds a non-empty `name` and a non-empty `description`

### Requirement: Agent skill output

The system SHALL provide a command that writes the skill's `SKILL.md` to standard output, byte-identical to the `SKILL.md` the build carries, and exits with the success code whether or not an index exists.
The command SHALL reject an explicit `--json` as a usage error, because the skill is not a machine answer.

Serves: agent-knows-when-to-use-c10r

#### Scenario: The skill is printed without an index

- **GIVEN** a directory with no built index
- **WHEN** the skill command runs
- **THEN** the skill lands on standard output and the process exits with the success code

#### Scenario: An explicit `--json` is rejected

- **GIVEN** the skill command
- **WHEN** it is invoked with `--json` explicitly
- **THEN** the invocation is rejected as a usage error

### Requirement: Agent skill installation

The system SHALL provide a command that writes the skill folder to `.agents/skills/c10r/`.
By default, that folder is under the root of the Git repository that holds the current directory, or under the current directory when it is in no Git repository; with the global flag, it is under the user's home directory.
When the user chooses to link for Claude Code, the command SHALL also create a link at `.claude/skills/c10r`, beside the `.agents` folder it wrote, that resolves to the written skill folder.
The user SHALL choose with a flag that links or a flag that does not; without either flag, the command SHALL ask, as a confirmation question under "Non-interactive operation"; when it cannot ask, it SHALL create no link, and its report SHALL name the flag that links.
The command SHALL create a missing folder, SHALL report each path it handles with whether it was created, updated, or unchanged, and SHALL leave a file or link that already matches unchanged.
The command SHALL write nothing outside the skill folder and the link, and SHALL leave every other file in their parent folders unchanged.
When a path cannot be written, the command SHALL fail with the general failure code, name the path, and state which paths were written.
When `.agents/skills/c10r` exists as anything other than a folder, or `.claude/skills/c10r` exists as anything other than a link that resolves to the skill folder, the command SHALL leave that path unchanged and fail with the general failure code.
The error SHALL name the path, state what is there, explain that it would hide the installed skill, state which paths were written, and tell the user to remove the path and run the command again.

Serves: agent-knows-when-to-use-c10r

#### Scenario: The skill is installed at the repository root

- **GIVEN** a Git repository with no `.agents` folder, and a current directory in a subfolder of it
- **WHEN** the skill installation command runs there with the flag that does not link
- **THEN** the skill folder exists under the repository root with the skill's files, no `.claude` folder is created, the folder is reported as created, and the process exits with the success code

#### Scenario: Outside a repository the current directory is used

- **GIVEN** a current directory that is in no Git repository
- **WHEN** the skill installation command runs there with the flag that does not link
- **THEN** the skill folder exists under the current directory

#### Scenario: The Claude Code link is created on request

- **GIVEN** a Git repository with no `.agents` or `.claude` folder
- **WHEN** the skill installation command runs at its root with the flag that links
- **THEN** `.claude/skills/c10r` is a link that resolves to the written skill folder, and both paths are reported as created

#### Scenario: A user at a terminal is asked

- **GIVEN** a Git repository with no installed skill, and standard input and standard error attached to a terminal
- **WHEN** the skill installation command runs without either link flag and the user answers yes
- **THEN** the skill folder and the link both exist

#### Scenario: Without a terminal no link is made and the flag is named

- **GIVEN** a Git repository with no installed skill, and standard input not attached to a terminal
- **WHEN** the skill installation command runs without either link flag
- **THEN** the skill folder exists, no link exists, no question is asked, and the report names the flag that links

#### Scenario: Reinstalling the same skill changes nothing

- **GIVEN** a repository where the skill installation command already ran with the same build and the flag that links
- **WHEN** the command runs again with the flag that links
- **THEN** every file and the link are unchanged, and each path is reported as unchanged

#### Scenario: An older or edited skill is replaced

- **GIVEN** a repository whose `.agents/skills/c10r/SKILL.md` holds text other than the skill
- **WHEN** the skill installation command runs
- **THEN** that file holds the skill's content, and its path is reported as updated

#### Scenario: Other skills are left alone

- **GIVEN** a repository whose `.agents/skills/` and `.claude/skills/` folders each hold another skill
- **WHEN** the skill installation command runs with the flag that links
- **THEN** the other skills' files are byte-for-byte unchanged

#### Scenario: The global flag writes under the home directory

- **GIVEN** a home directory with no `.agents` or `.claude` folder
- **WHEN** the skill installation command runs with the global flag and the flag that links
- **THEN** the skill folder and the link exist under the home directory, and nothing is written under the current repository

#### Scenario: A real folder in place of the Claude Code link is refused

- **GIVEN** a repository whose `.claude/skills/c10r` is a folder holding a `SKILL.md`
- **WHEN** the skill installation command runs with the flag that links
- **THEN** that folder and its files are byte-for-byte unchanged, the skill folder under `.agents` is written, the process exits with the general failure code, and the error names the path, states that it is a folder, and tells the user to remove it and run the command again

#### Scenario: A link in place of the skill folder is refused

- **GIVEN** a repository whose `.agents/skills/c10r` is a link to another folder
- **WHEN** the skill installation command runs
- **THEN** the link and the folder it resolves to are unchanged, the process exits with the general failure code, and the error names the path, states that it is a link, and tells the user to remove it and run the command again

#### Scenario: An unwritable path fails with its name

- **GIVEN** a repository where `.agents` is a file, not a folder
- **WHEN** the skill installation command runs
- **THEN** the process exits with the general failure code, and the error names the path and states which paths were written
