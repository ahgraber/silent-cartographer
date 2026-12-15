# Delta: command-surface

## MODIFIED Requirements

### Requirement: Existing hooks keep running

When the hook-installation command finds a hook file that it did not write, at an event's path or at that event's legacy path (`<event>.legacy`), it SHALL keep that hook.
A kept hook that git would have run — an executable file, or a symbolic link to one — SHALL continue to run on its event with the arguments and standard input git gives that event, and the git operation SHALL exit with the status it would have had without the refresh hooks.
A kept file that git would not have run SHALL be preserved unchanged and SHALL NOT be run.
A kept symbolic link SHALL be preserved as a link to the same target.
For any order of installing and removing the refresh hooks and a supported hook manager, each hook that existed before either SHALL run on its event while it remains installed, and SHALL be back at the path it was found at once both are removed.
A forced reinstall of the hook manager that deletes the refresh hook is the exception: until the hook-installation command runs again, neither the refresh nor the kept hook runs on that event, the kept hook stays in the hooks directory, and the readiness command reports the event as not installed.
While a supported hook manager and the refresh hooks are both installed, each of the hook manager's hooks SHALL run once per event, and no output SHALL report a failure that did not occur.
A supported hook manager is one whose generated hook file matches a form the system recognizes; prek is a supported hook manager in the hook-file forms that prek 0.5.3 and prek 0.6.1 generate.

> Previously: prek was supported only in the hook-file forms that prek 0.5.3 generates.

Serves: prek-runs-once

#### Scenario: A supported hook manager installed first keeps running

- **GIVEN** a git worktree where prek already owns an event's hook file
- **WHEN** the hook-installation command runs and the event occurs
- **THEN** prek's hooks run once, the index is refreshed, and prek's hook file is unchanged

#### Scenario: Each supported prek version's hook file is recognized

- **GIVEN** a git worktree where an event's hook file is the one that prek 0.5.3 generates, or the one that prek 0.6.1 generates
- **WHEN** the hook-installation command runs, prek is installed again, and the event occurs
- **THEN** each of prek's hooks runs once, the index is refreshed, and prek's hook file is not kept as a prior hook

#### Scenario: A supported hook manager upgraded in place runs once

- **GIVEN** a git worktree with the refresh hooks installed under the hook file that prek 0.5.3 generates
- **WHEN** prek 0.6.1 is installed and the event occurs
- **THEN** each of prek's hooks runs once, the index is refreshed, and no output reports a failure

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
