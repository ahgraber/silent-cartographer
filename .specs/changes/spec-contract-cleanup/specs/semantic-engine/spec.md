# Delta for Semantic Engine

## MODIFIED Requirements

### Requirement: Mandatory extraction contract

> Previously: the requirement text named the shipped adapters and their roles as exemplars.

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

> Previously: a scenario compared the outcome for a unique descriptor with earlier behavior ("exactly as before").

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

> Previously: the requirement text named the Python adapter's interpreter environment as the example of a declared environment fact.

The system SHALL obtain, with every index a backend produces, the backend's analyzer identity and version, together with every environment fact the backend declares material to the index's meaning, and SHALL make that provenance available to consumers of the resulting graph.

#### Scenario: Provenance accompanies an index

- **GIVEN** a backend that has produced an index for a project
- **WHEN** the index is ingested
- **THEN** the analyzer name and version are recorded and retrievable as provenance of that index

#### Scenario: Declared environment facts ride the provenance

- **GIVEN** a Python adapter that declares the interpreter environment its index resolved against
- **WHEN** the index is ingested
- **THEN** the declared environment facts are recorded and retrievable alongside the analyzer identity
