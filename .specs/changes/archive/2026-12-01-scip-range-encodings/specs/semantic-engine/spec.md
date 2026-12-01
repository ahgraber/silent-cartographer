# Delta for Semantic Engine

## ADDED Requirements

### Requirement: Occurrence positions are read from either SCIP position encoding

The system SHALL take an occurrence's source position from its typed SCIP position encoding (`typed_range`) when the occurrence carries one the system recognizes, and otherwise from its legacy encoding (`range`).
A typed encoding the system does not recognize SHALL be treated as absent.
For any index, the symbols and occurrences extracted, and every answer derived from them, SHALL be the same whether the index carries each position in the typed encoding only, in the legacy encoding only, or in both.

Serves: any-conforming-indexer-is-read-in-full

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

Serves: any-conforming-indexer-is-read-in-full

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

Serves: an-unreadable-position-is-not-silent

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
