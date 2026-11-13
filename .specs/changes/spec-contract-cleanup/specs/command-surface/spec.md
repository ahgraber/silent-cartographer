# Delta for Command Surface

## MODIFIED Requirements

### Requirement: Refresh-hook installation

> Previously: the requirement, its exception to the disagreement refusal, and its line-break refusal carried their reasons.

The system SHALL provide a command that installs, for a workspace, repository hooks that refresh that workspace's index when a git operation changes the checked-out commit.
Installation SHALL write the hooks to the paths the worktree resolves its hooks to, SHALL make each written hook executable, and SHALL report each path written.
One set of hooks SHALL refresh every workspace installed into it: installing a second workspace SHALL keep the first workspace refreshed, and installing a workspace that is already installed SHALL leave every hook file unchanged.
When a refresh hook for one event is missing and the remaining refresh hooks agree on the installed workspaces, installation SHALL restore the missing hook for all of those workspaces.
When the present refresh hooks disagree on the installed workspaces, installation SHALL refuse before changing any file and SHALL name the hook files that disagree, unless they differ only by the workspace being installed; then installation SHALL complete.
Installation SHALL NOT write git configuration.
Installation SHALL refuse, before changing any file, a workspace root, index path, or workspace identity that contains a line break.
Installation outside a git worktree SHALL fail with the environment/setup-failure exit code and state that the directory is not a git worktree.

#### Scenario: Hooks installed where none exist

- **GIVEN** a git worktree with no hook files
- **WHEN** the hook-installation command runs for a workspace
- **THEN** an executable hook is written for each refresh event, each path is reported, and the process exits with the success code

#### Scenario: A second workspace joins the installed hooks

- **GIVEN** a git worktree whose hooks are installed for one workspace
- **WHEN** the hook-installation command runs for a second workspace in the same worktree
- **THEN** a commit refreshes both workspaces' indexes

#### Scenario: Reinstalling a workspace changes nothing

- **GIVEN** a git worktree whose hooks are installed for a workspace
- **WHEN** the hook-installation command runs again for the same workspace
- **THEN** every hook file is byte-for-byte unchanged and the process exits with the success code

#### Scenario: A removed refresh hook is restored for every workspace

- **GIVEN** refresh hooks installed for two workspaces, and one event's refresh hook deleted by another tool
- **WHEN** the hook-installation command runs for one of the workspaces
- **THEN** that event refreshes both workspaces' indexes again

#### Scenario: A retry completes an installation that failed partway

- **GIVEN** refresh hooks installed for one workspace, and an installation of a second workspace that added it to some refresh hooks and then failed
- **WHEN** the hook-installation command runs again for the second workspace
- **THEN** every refresh hook names both workspaces and the process exits with the success code

#### Scenario: Disagreeing refresh hooks are refused

- **GIVEN** refresh hooks for different events that name different sets of workspaces
- **WHEN** the hook-installation command runs
- **THEN** no hook file changes, and the refusal names the hook files that disagree

#### Scenario: Installation leaves git configuration unchanged

- **GIVEN** a git worktree
- **WHEN** the hook-installation command runs
- **THEN** the repository's git configuration is byte-for-byte unchanged

#### Scenario: A workspace path with a line break is refused

- **GIVEN** a workspace whose root path contains a line break
- **WHEN** the hook-installation command runs
- **THEN** no hook file changes, and the refusal states that the path contains a line break

#### Scenario: Installing outside a git worktree is a typed environment failure

- **GIVEN** a directory that is not inside a git worktree
- **WHEN** the hook-installation command runs
- **THEN** the failure states that the directory is not a git worktree and exits through the environment/setup-failure code

#### Scenario: The hooks are installed where this worktree resolves its hooks

- **GIVEN** a git worktree whose hook directory is not a `.git/hooks` directory beside the working tree — a linked worktree, or a repository with a relocated hook path
- **WHEN** the hook-installation command runs
- **THEN** the hooks are written to the paths that worktree actually resolves its hooks to, rather than to an assumed location

### Requirement: Refresh-hook status report

> Previously: the modified-hook rule carried its reason.

The readiness command SHALL report, for each refresh event of the git worktree it runs in, whether a refresh hook will run for that event and which workspaces it refreshes.
A refresh hook SHALL be reported as installed only when git will run it: it is executable and at the event's path, or it is executable and at the event's legacy path under an executable supported hook manager's file.
A refresh hook whose content differs from what installation writes for its workspaces SHALL be reported as modified, SHALL NOT be reported as refreshing its workspaces and SHALL state that installation and removal replace the file and that the user's own commands belong in the kept hook.
A refresh hook at the legacy path under any other file SHALL be reported as present with its activation unverified, and SHALL NOT be reported as refreshing its workspaces.
A refresh hook that is absent, including one that another tool removed, SHALL be reported as not installed with the action that fixes it: the installation command, or, when a kept hook remains without a refresh hook, the remaining hook's path and the need to remove or rename it.
Refresh hooks that disagree on the installed workspaces SHALL be reported with each file's workspaces.
Hook status SHALL NOT change the readiness command's exit code, and outside a git worktree the report SHALL state that hook status does not apply.

#### Scenario: Installed hooks are reported

- **GIVEN** a git worktree with refresh hooks installed for a workspace
- **WHEN** the readiness command runs
- **THEN** each refresh event is reported installed with that workspace

#### Scenario: Hooks under a supported hook manager are reported installed

- **GIVEN** refresh hooks installed at the legacy path under prek's hook file
- **WHEN** the readiness command runs
- **THEN** each refresh event is reported installed

#### Scenario: Hooks under an unrecognized file are reported unverified

- **GIVEN** a refresh hook at an event's legacy path, under a file at the event's path that is not a recognized hook-manager file
- **WHEN** the readiness command runs
- **THEN** that event is reported present with activation unverified, and its workspaces are not reported as refreshed

#### Scenario: A removed hook is reported with its fix

- **GIVEN** refresh hooks whose file for one event another tool removed (for example, by a forced hook-manager reinstall)
- **WHEN** the readiness command runs
- **THEN** that event is reported not installed with the installation command, and the exit code is the one the indexer readiness alone determines

#### Scenario: A remaining kept hook is reported with its path

- **GIVEN** a kept hook that remains without a refresh hook, and that differs from the hook now at its event's path
- **WHEN** the readiness command runs
- **THEN** that event is reported not installed, naming the remaining hook's path and the need to remove or rename it

#### Scenario: A non-executable hook is not reported installed

- **GIVEN** refresh hooks installed for a workspace, and one event's refresh hook no longer executable
- **WHEN** the readiness command runs
- **THEN** that event is not reported installed

#### Scenario: A hand-edited hook is reported modified

- **GIVEN** refresh hooks installed for a workspace, and a command added by hand to one event's refresh hook
- **WHEN** the readiness command runs
- **THEN** that event is reported modified, its workspaces are not reported as refreshed, and the kept hook is named as the place for the user's own commands

#### Scenario: Disagreeing hooks are reported

- **GIVEN** refresh hooks for different events that name different sets of workspaces
- **WHEN** the readiness command runs
- **THEN** each event is reported with the workspaces its file names

#### Scenario: Outside a git worktree

- **GIVEN** a directory that is not inside a git worktree
- **WHEN** the readiness command runs
- **THEN** the report states that hook status does not apply and the exit code is the one the indexer readiness alone determines

### Requirement: Refresh-hook event action

> Previously: the requirement stated that the installed hooks call this action once per installed workspace.

The hooks command SHALL provide an action that applies one event's refresh rules to one workspace and refreshes its index when the rules call for it.
The installed hooks SHALL cause this refresh to run once per installed workspace on each event.
The action SHALL exit with the success code whether or not the refresh runs or fails, SHALL write a failed refresh to standard error naming the event and the workspace, and SHALL write nothing to standard output when the rules call for no refresh.
An event, a workspace root, or trailing git arguments given to any other action of the hooks command, and the overwrite flag given to any action other than installation, SHALL be rejected as a usage error, before any file changes, naming the action the argument belongs to.

#### Scenario: An event that calls for no refresh prints nothing

- **GIVEN** a workspace with an index
- **WHEN** the event action runs for a file checkout
- **THEN** standard output is empty and the process exits with the success code

#### Scenario: An argument given to the wrong action is a usage error

- **GIVEN** a git worktree
- **WHEN** the hook-installation command runs with an event name, or the removal command runs with the overwrite flag
- **THEN** no hook file changes, the process exits with the usage-error code, and the diagnostic names the action the argument belongs to

### Requirement: Existing hooks keep running

> Previously: prek was supported for the shim forms the system's tests capture.

When the hook-installation command finds a hook file that it did not write, at an event's path or at that event's legacy path (`<event>.legacy`), it SHALL keep that hook.
A kept hook that git would have run — an executable file, or a symbolic link to one — SHALL continue to run on its event with the arguments and standard input git gives that event, and the git operation SHALL exit with the status it would have had without the refresh hooks.
A kept file that git would not have run SHALL be preserved unchanged and SHALL NOT be run.
A kept symbolic link SHALL be preserved as a link to the same target.
For any order of installing and removing the refresh hooks and a supported hook manager, each hook that existed before either SHALL run on its event while it remains installed, and SHALL be back at the path it was found at once both are removed.
A forced reinstall of the hook manager that deletes the refresh hook is the exception: until the hook-installation command runs again, neither the refresh nor the kept hook runs on that event, the kept hook stays in the hooks directory, and the readiness command reports the event as not installed.
While a supported hook manager and the refresh hooks are both installed, each of the hook manager's hooks SHALL run once per event, and no output SHALL report a failure that did not occur.
A supported hook manager is one whose generated hook file matches a form the system recognizes; prek is a supported hook manager in the hook-file forms that prek 0.5.3 generates.

#### Scenario: A supported hook manager installed first keeps running

- **GIVEN** a git worktree where prek already owns an event's hook file
- **WHEN** the hook-installation command runs and the event occurs
- **THEN** prek's hooks run once, the index is refreshed, and prek's hook file is unchanged

#### Scenario: A supported hook manager installed later keeps both running

- **GIVEN** a git worktree with installed refresh hooks
- **WHEN** prek is installed and the event occurs
- **THEN** prek's hooks run once and the index is refreshed

#### Scenario: A supported hook manager reinstalled runs once

- **GIVEN** a git worktree with prek and the refresh hooks both installed, in either order
- **WHEN** prek is installed again and the event occurs
- **THEN** each of prek's hooks runs once, the index is refreshed, and no output reports a failure

#### Scenario: A pre-existing hook survives the tools installed around it

- **GIVEN** an executable hook H at an event's path before either prek or the refresh hooks are installed
- **WHEN** prek and the refresh hooks are installed in either order, prek is installed again, and both are then removed in either order
- **THEN** H runs on every event while installed, and H is back at the event path, byte-for-byte as it was found, after both are removed

#### Scenario: An unrecognized hook at the event path is chained

- **GIVEN** an event's path holding a hook that is not a recognized hook-manager file, and a separate file at that event's legacy path
- **WHEN** the hook-installation command runs and the event occurs
- **THEN** the hook at the event path runs, the index is refreshed, and the file at the legacy path is unchanged

#### Scenario: A kept hook receives the event's standard input

- **GIVEN** an existing `post-rewrite` hook that records its standard input, kept by the hook-installation command
- **WHEN** a rebase completes
- **THEN** the kept hook records the list of rewritten commits that git supplied

#### Scenario: A kept hook's failure still fails the checkout

- **GIVEN** an existing `post-checkout` hook that exits with a failure status, kept by the hook-installation command
- **WHEN** another branch is checked out
- **THEN** the checkout exits with a failure status and the index is refreshed

#### Scenario: A non-executable kept file is not run

- **GIVEN** a non-executable file at an event's path
- **WHEN** the hook-installation command runs and the event occurs
- **THEN** the file is not run, the index is refreshed, and removing the refresh hooks puts the file back unchanged

#### Scenario: A kept symbolic link keeps its target

- **GIVEN** an event's path holding a relative symbolic link to an executable hook
- **WHEN** the hook-installation command runs and the event occurs
- **THEN** the linked hook runs, and the kept link points to the same target

### Requirement: Chunk parameters on build

> Previously: the requirement gave reasons for the defaults and for the size bound, and restated the size bound that code-graph defines.

The `build` command SHALL accept the two chunk parameters — the chunk size and the overlap between adjacent chunks — as canonical flags of the closed option vocabulary, and SHALL apply a recommended default to each when it is not supplied.

The supplied or default chunk size is the size that code-graph's bounded chunk scope requirement applies to the whole text a chunk is embedded from, its passage header included.

A supplied value SHALL be validated at the boundary: a chunk size that cannot admit content beside a passage's header, or an overlap not smaller than the chunk size, SHALL be rejected as a usage error rather than silently clamped.

#### Scenario: Defaults apply when unsupplied

- **GIVEN** a workspace to index
- **WHEN** `build` is invoked with neither parameter
- **THEN** the build completes and the store records the recommended defaults as the parameters in effect

#### Scenario: Supplied values take effect

- **GIVEN** a workspace to index
- **WHEN** `build` is invoked with an explicit chunk size and overlap
- **THEN** the build completes and the store records the supplied values as the parameters in effect

#### Scenario: No chunk exceeds the supplied size

- **GIVEN** a workspace holding a symbol whose content far exceeds the chunk size
- **WHEN** `build` is invoked with an explicit chunk size
- **THEN** every chunk the build embeds is within that size, header included

#### Scenario: An overlap that is not smaller than the chunk size is refused

- **GIVEN** a workspace to index
- **WHEN** `build` is invoked with an overlap equal to or greater than the chunk size
- **THEN** the invocation is rejected as a usage error and no build is performed

#### Scenario: A chunk size leaving no room for content is refused

- **GIVEN** a workspace to index
- **WHEN** `build` is invoked with a chunk size too small to admit content beside a passage's header
- **THEN** the invocation is rejected as a usage error and no build is performed

### Requirement: Exit-code taxonomy

> Previously: the taxonomy named no category for a failure outside the listed ones, although such a failure exits with its own code.

The system SHALL signal each invocation's outcome through a closed exit-code taxonomy, using a distinct code per category, that distinguishes success — including a typed-empty result — from a usage error, an absent index, a store unusable because its recorded schema version differs, a target refused because the system cannot confirm it is a store the system created, and an indexer or setup failure, and SHALL signal every other failure through a general failure code distinct from all of these.

#### Scenario: Success on a non-empty answer

- **GIVEN** an indexed workspace
- **WHEN** a query returns one or more results
- **THEN** the process exits with the success code

#### Scenario: A typed-empty answer is still success

- **GIVEN** an indexed workspace
- **WHEN** a query resolves correctly but stands in no instance of the requested relation
- **THEN** the process exits with the success code, not a failure code

#### Scenario: Usage error is distinct

- **GIVEN** any command
- **WHEN** it is invoked with an invalid flag or malformed argument
- **THEN** the process exits with the usage-error code, distinct from the success and failure codes

#### Scenario: Absent index is distinct

- **GIVEN** a directory with no built index
- **WHEN** a query command is invoked
- **THEN** the process exits with the no-index code, distinct from a usage error

#### Scenario: Incompatible store is distinct

- **GIVEN** a store the system created under a different schema version than the binary expects
- **WHEN** a query command runs against it
- **THEN** the process exits with the incompatible-store code, distinct from the no-index code

#### Scenario: Ownership refusal is distinct

- **GIVEN** a file at the index path that the system does not recognize as its own store
- **WHEN** a build, query, or reset command runs against it
- **THEN** the process exits with the unrecognized-store code, distinct from the absent-index and incompatible-store codes

#### Scenario: Indexer setup failure is distinct

- **GIVEN** a workspace whose required language indexer is not installed
- **WHEN** a command that needs it runs
- **THEN** the process exits with the indexer/setup-failure code, distinct from the other categories

#### Scenario: A failure outside every other category uses the general failure code

- **GIVEN** a stored index that the system recognizes as its own but cannot remove because of an operating-system error
- **WHEN** the reset command runs
- **THEN** the process exits with the general failure code, distinct from the other categories
