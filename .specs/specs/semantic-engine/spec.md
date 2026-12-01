# Semantic Engine Specification

## Purpose

Defines the backend contract for producing a project's symbols and occurrences from a semantic analyzer.
The contract is the intersection every backend must satisfy; capabilities only some backends offer are exposed as queryable feature detection, keeping backends substitutable.

## Requirements

### Requirement: Mandatory extraction contract

The system SHALL define a backend contract — the intersection every semantic backend must satisfy — under which a backend, given a project, produces the project's symbols with their resolved canonical descriptors and the occurrences of each symbol, where every occurrence is classified by role (at minimum, definition versus reference) and carries a source range that maps unambiguously to a file position.
Under the same contract, a backend SHALL also produce, for each document, the source range of every occurrence of a symbol local to that document, such as a parameter, a local variable, or a closure binding, without a symbol identity; these ranges SHALL NOT become persisted symbols or occurrences.
A backend SHALL be usable through this contract if and only if it satisfies the contract in full, verified by a backend conformance suite that every shipped adapter passes.

#### Scenario: Definition occurrence extracted

- **GIVEN** a Rust project containing a symbol declaration
- **WHEN** the project is indexed through the backend contract
- **THEN** the symbol appears with its resolved descriptor and a definition-role occurrence whose range maps to the declaration's position

#### Scenario: Reference occurrence extracted

- **GIVEN** a Rust project where a symbol is used away from its declaration
- **WHEN** the project is indexed through the backend contract
- **THEN** a reference-role occurrence for that symbol is produced with a range that maps to the use site

#### Scenario: Python definition occurrence extracted

- **GIVEN** a Python project containing a function or class definition
- **WHEN** the project is indexed through the backend contract
- **THEN** the symbol appears with its resolved descriptor and a definition-role occurrence whose range maps to the definition's position

#### Scenario: Python reference occurrence extracted

- **GIVEN** a Python project where a symbol is used in a different module than the one defining it
- **WHEN** the project is indexed through the backend contract
- **THEN** a reference-role occurrence for that symbol is produced with a range that maps to the use site

#### Scenario: Local occurrence ranges extracted

- **GIVEN** a Python function that assigns a function to a local variable and calls it as `helper()`, and a Rust function that calls its closure parameter as `callback()`
- **WHEN** each project is indexed through the backend contract, the Python project once through each Python adapter
- **THEN** the range of the `helper` token and of the `callback` token is reported as a local occurrence range of its document, and no persisted symbol or occurrence is created for it

#### Scenario: The Rust adapter passes the conformance suite

- **GIVEN** a Rust project
- **WHEN** it is indexed through the Rust adapter (`rust-analyzer scip` with `tree-sitter-rust`)
- **THEN** the conformance suite reports the adapter conformant on its index

#### Scenario: Each Python adapter passes the conformance suite

- **GIVEN** the shared Python conformance project
- **WHEN** it is indexed once through the scip-python adapter (`scip-python` with `tree-sitter-python`) and once through the ty-scip adapter (`ty-scip` with `tree-sitter-python`)
- **THEN** the conformance suite reports each adapter conformant on its own index

#### Scenario: Conformance suite gates usability

- **GIVEN** a candidate backend that fails any clause of the extraction contract
- **WHEN** it is run against the conformance suite
- **THEN** the suite reports the backend as non-conformant and the system does not treat it as usable

#### Scenario: Backends gate independently

- **GIVEN** one conforming adapter and a second candidate adapter that fails a contract clause
- **WHEN** the conformance suite runs
- **THEN** the failing adapter is reported non-conformant and the conforming adapter's usability is unaffected

### Requirement: Same-descriptor definitions extracted as distinct symbols

When a backend's output contains more than one distinct definition under an identical resolved descriptor, extraction through the backend contract SHALL yield one symbol per definition — distinct definitions SHALL never be merged on descriptor equality — and SHALL return every non-definition occurrence of the duplicated descriptor without assigning it to any single one of the definitions.

#### Scenario: Twin definitions yield distinct symbols

- **GIVEN** a project in which two different definitions receive a byte-identical resolved descriptor from the backend
- **WHEN** the project is indexed through the backend contract
- **THEN** extraction yields two distinct symbols, each carrying the definition occurrence at its own location

#### Scenario: References to a duplicated descriptor survive extraction unassigned

- **GIVEN** a duplicated descriptor that is also referenced away from its definitions
- **WHEN** the project is indexed through the backend contract
- **THEN** every reference occurrence of that descriptor is preserved and none is exclusively assigned to a single definition by extraction itself

#### Scenario: Unique descriptors are unaffected

- **GIVEN** a descriptor carried by exactly one definition
- **WHEN** the project is indexed through the backend contract
- **THEN** extraction yields one symbol with its definition and reference occurrences

### Requirement: Backend provenance reporting

The system SHALL obtain, with every index a backend produces, the backend's analyzer identity and version, together with every environment fact the backend declares material to the index's meaning, and SHALL make that provenance available to consumers of the resulting graph.

#### Scenario: Provenance accompanies an index

- **GIVEN** a backend that has produced an index for a project
- **WHEN** the index is ingested
- **THEN** the analyzer name and version are recorded and retrievable as provenance of that index

#### Scenario: Declared environment facts ride the provenance

- **GIVEN** a Python adapter that declares the interpreter environment its index resolved against
- **WHEN** the index is ingested
- **THEN** the declared environment facts are recorded and retrievable alongside the analyzer identity

### Requirement: Unavailable backend is a typed refusal, never a partial index

When a backend's external toolchain is unavailable, or the project's environment cannot be resolved well enough to produce a faithful index, indexing SHALL fail with a typed, actionable error naming what is missing, and SHALL NOT produce or persist a partial or degraded index in its place.
Indexing that fails this way SHALL leave any existing store unchanged.

#### Scenario: Missing indexer tool refuses with guidance

- **GIVEN** a project whose backend indexer tool is not present in the environment
- **WHEN** a build is attempted
- **THEN** the build fails with a typed error naming the missing tool, and any existing store is left untouched

#### Scenario: Unresolvable environment refuses with guidance

- **GIVEN** a Python project whose interpreter environment cannot be resolved
- **WHEN** a build is attempted
- **THEN** the build fails with a typed error naming the environment problem, and no index is persisted from the failed attempt

### Requirement: Optional capabilities are queryable

The system SHALL expose capabilities that not every backend guarantees — such as enclosure information, base-index eligibility, or live incremental updates — as queryable feature detection, and SHALL NOT assume an undeclared capability is present.

#### Scenario: Declared capability is usable

- **GIVEN** a backend that declares it supplies enclosure information
- **WHEN** the system queries that capability before use
- **THEN** the capability is reported present

#### Scenario: Undeclared capability is not assumed

- **GIVEN** a backend that does not declare base-index eligibility
- **WHEN** the system inspects the backend
- **THEN** the capability is reported absent, and the backend is not used as an authoritative base index

### Requirement: A workspace file the indexer rejects is a typed refusal

When the selected Python indexer rejects the workspace because a project file has no importable module name, indexing SHALL fail with a typed, actionable error that names the rejected file and the configuration remedy for its cause, and SHALL NOT produce or persist a partial index in its place.
The system SHALL NOT exclude the rejected file on the user's behalf.

#### Scenario: A file carrying inline script metadata is refused with the script remedy

- **GIVEN** a Python workspace holding a file that begins with PEP 723 inline script metadata, built with the ty-scip indexer
- **WHEN** a build is attempted
- **THEN** the build fails with a typed error naming that file and the setting that excludes script files, and no index is persisted from the attempt

#### Scenario: A file whose path is not an importable name is refused with the exclude remedy

- **GIVEN** a Python workspace holding a source file under a directory whose name is not a valid Python identifier, built with the ty-scip indexer
- **WHEN** a build is attempted
- **THEN** the build fails with a typed error naming that file and the exclude setting, and no index is persisted from the attempt

#### Scenario: A refused build leaves the existing store untouched

- **GIVEN** a workspace with an existing store, and a new file the ty-scip indexer rejects
- **WHEN** a build is attempted
- **THEN** the build fails with the typed error and the existing store is unchanged

### Requirement: Occurrence positions are read from either SCIP position encoding

The system SHALL take an occurrence's source position from its typed SCIP position encoding (`typed_range`) when the occurrence carries one the system recognizes, and otherwise from its legacy encoding (`range`).
A typed encoding the system does not recognize SHALL be treated as absent.
For any index, the symbols and occurrences extracted, and every answer derived from them, SHALL be the same whether the index carries each position in the typed encoding only, in the legacy encoding only, or in both.

#### Scenario: A typed-only index yields the same graph as one carrying both encodings

- **GIVEN** a committed fixture index that carries each position in both encodings, and a copy of it with every legacy position removed
- **WHEN** each is ingested
- **THEN** the two resulting stores hold the same symbols, occurrences, edges, and spans

#### Scenario: A legacy-only index is read as before

- **GIVEN** an index whose occurrences carry only the legacy encoding
- **WHEN** it is ingested
- **THEN** every occurrence with a well-formed legacy position is extracted at that position

#### Scenario: A multi-line typed position is read

- **GIVEN** an occurrence whose only position is a typed multi-line range
- **WHEN** the index is ingested
- **THEN** the occurrence is extracted with its start and end on the lines that range names

#### Scenario: An unrecognized typed encoding falls back to the legacy encoding

- **GIVEN** an occurrence that carries a typed position encoding the system does not recognize and a well-formed legacy position
- **WHEN** the index is ingested
- **THEN** the occurrence is extracted at its legacy position

### Requirement: The conformance suite checks that position encodings agree

For every adapter whose conformance index carries an occurrence's position in both the typed and the legacy encoding, the backend conformance suite SHALL check that both encodings denote the same position, and SHALL report the adapter non-conformant when any occurrence's two encodings differ.

#### Scenario: Agreeing encodings pass

- **GIVEN** the ty-scip adapter's conformance index, whose occurrences carry both encodings
- **WHEN** the conformance suite runs
- **THEN** the encoding-agreement check passes for every occurrence

#### Scenario: Disagreeing encodings fail the adapter

- **GIVEN** a conformance index in which one occurrence's typed and legacy positions differ
- **WHEN** the conformance suite runs
- **THEN** the adapter is reported non-conformant, naming the occurrence whose encodings differ

#### Scenario: An adapter with one encoding is not checked for agreement

- **GIVEN** an adapter whose conformance index carries only the legacy encoding
- **WHEN** the conformance suite runs
- **THEN** the encoding-agreement check reports nothing to compare and does not affect the adapter's conformance

### Requirement: An index with no readable position is a typed refusal

When a backend's index holds at least one occurrence and no occurrence has a readable position in either encoding, indexing SHALL fail with a typed, actionable error that names the analyzer and its version and states that the system cannot read the index's position encoding, and SHALL NOT produce or persist an index in its place.
Indexing that fails this way SHALL leave any existing store unchanged.
The refusal SHALL exit with the general failure code.

#### Scenario: An index whose positions are all unreadable is refused

- **GIVEN** an index holding occurrences none of which carries a readable position in either encoding
- **WHEN** a build is attempted
- **THEN** the build fails with a typed error naming the analyzer and its version and stating that its position encoding cannot be read

#### Scenario: The refusal exits with the general failure code

- **GIVEN** an index holding occurrences none of which carries a readable position in either encoding
- **WHEN** a build is attempted
- **THEN** the process exits with the general failure code

#### Scenario: A refused build leaves the existing store unchanged

- **GIVEN** a workspace with an existing store, and an index whose occurrences carry no readable position
- **WHEN** a build is attempted
- **THEN** the build fails and the existing store is unchanged

#### Scenario: Some unreadable occurrences do not refuse the build

- **GIVEN** an index in which some occurrences carry no readable position and the rest carry readable positions
- **WHEN** a build is attempted
- **THEN** the build succeeds

#### Scenario: An index with no occurrences is not refused for its encoding

- **GIVEN** an index that holds no occurrences
- **WHEN** a build is attempted
- **THEN** the build is not refused for an unreadable position encoding

## Technical Notes

- **Implementation**: `src/semantic/`
- **Dependencies**: symbol-identity
