# Delta for Code Navigation

## MODIFIED Requirements

### Requirement: Answers report locations as line and column

> Previously: a symbol's location carried only its definition span, and the human rendering named the span's start; a scenario was set up through an internal join discrepancy.

Every location in every answer — a result's location in `get`, `trace`, `find`, `search`, `similar`, and `impact`, a region `impact` could not map, and a discrepancy row in the index status report — SHALL carry its start and end line and column beside its byte offsets in the machine answer, and both forms SHALL denote the same positions.
A symbol's location SHALL cover the symbol's definition span, and SHALL also carry the position of the symbol's name, as byte offsets and as line and column, when the index records the name's position.
The line and column of a location drawn from the index SHALL describe the text the index was built from, as its byte offsets do, including when that answer is marked stale.
The line and column of a region `impact` could not map SHALL describe the pre-change text that region's byte offsets describe, and SHALL be absent when that pre-change text could not be read.
For a query that reads no `--at` position, the machine answer SHALL be the same whichever position unit the caller selects.
Under the line position unit, which is the default, the human rendering SHALL name a location's start as `path:line:column`, and for a symbol's location it SHALL name the start of the symbol's name when the location carries it; under the byte position unit, it SHALL name the location as `path:start-end` in byte offsets.

Serves: a-declaration-reads-as-written

#### Scenario: A result location carries both forms

- **GIVEN** an indexed symbol
- **WHEN** `find` returns it with `--json`
- **THEN** its location carries byte offsets and a start and end line and column, and both denote the same positions

#### Scenario: The default human rendering names line and column

- **GIVEN** an indexed symbol whose name starts at line 12, column 5
- **WHEN** `get` returns it at location detail without `--json`
- **THEN** the rendering names the location as `path:12:5`

#### Scenario: An attributed symbol's location covers its span and names its name

- **GIVEN** an indexed Rust struct `pub struct Opts` declared below a `#[derive(Parser)]` attribute
- **WHEN** `get` returns it at location detail, once with `--json` and once without
- **THEN** the machine location's span starts at the attribute and carries the position of `Opts` beside it, and the human rendering names the line and column of `Opts`

#### Scenario: A decorated function's location names its name

- **GIVEN** an indexed Python function `def handler` declared below a decorator
- **WHEN** `get` returns it at location detail without `--json`, once for each Python backend
- **THEN** the rendering names the line and column of `handler`

#### Scenario: The byte unit renders byte offsets

- **GIVEN** an indexed symbol
- **WHEN** `get` returns it at location detail with `--position byte` and without `--json`
- **THEN** the rendering names the location by its start and end byte offsets

#### Scenario: The position unit does not change the machine answer

- **GIVEN** an indexed symbol
- **WHEN** `trace` returns it with `--json`, once under each position unit
- **THEN** the two machine answers are identical

#### Scenario: A stale answer's lines describe the indexed text

- **GIVEN** an index built before lines were inserted above a symbol's definition
- **WHEN** a query returns that symbol
- **THEN** the answer is marked stale, and its line and column equal the definition's position in the indexed text, not in the edited file

#### Scenario: An unmappable impact region carries line and column

- **GIVEN** a change to a file the index does not hold
- **WHEN** `impact` reports the changed region as unmappable with `--json`
- **THEN** the region carries the line and column that its byte offsets denote in the pre-change text

#### Scenario: An unreadable pre-change file carries no line and column

- **GIVEN** a change to a file whose pre-change content cannot be read
- **WHEN** `impact` reports the file as unmappable with `--json`
- **THEN** the region carries no line and no column

#### Scenario: A status discrepancy row carries line and column

- **GIVEN** an index whose status report lists a discrepancy at a readable location
- **WHEN** the index status is reported with `--discrepancies --all --json`
- **THEN** the discrepancy row carries a line and column beside its byte offsets

### Requirement: Similar-code lookup

> Previously: similarity was stated through chunks, with a reason; a subject with no corpus passage yielded a typed-empty answer, the same answer as a subject whose neighbors were not found.

The system SHALL provide a CLI command `similar` that, given a subject symbol supplied as a symbol reference or a source position — resolved under the symbol-reference resolution contract, a position resolving to the symbol enclosing it — returns other corpus-contributing symbols ordered by estimated similarity of their content to the subject's, most similar first.
Similarity between the subject and a candidate SHALL be judged by the regions of their content that match best, and two symbols that share one region of content SHALL rank as similar.
Among the candidates each ranking method considers, no candidate SHALL rank higher because its content is longer.
An answer MAY be drawn from a bounded set of candidates; like a `search` answer, it states that its rows are candidates and not a complete list.
The subject SHALL NOT appear in its own answer.
Each result row SHALL identify its symbol and location and carry content at the same per-query detail axis as `search`, with signature as the default, and the chosen detail SHALL NOT alter which symbols are returned or their order.
An ambiguous subject reference SHALL yield the typed candidate set, and a corpus containing no symbol other than the subject SHALL yield a typed-empty answer.
A subject that contributes no passage to the corpus SHALL yield a typed answer stating that the subject has no comparable content, distinct from a typed-empty answer, and its human rendering SHALL state that the subject is not compared and that its container can be.

Serves: a-declaration-reads-as-written

#### Scenario: Neighbors ranked with the subject excluded

- **GIVEN** an indexed function and several other corpus-contributing symbols
- **WHEN** `similar` is invoked for the function
- **THEN** other symbols are returned ordered most similar first, and the subject function is not among them

#### Scenario: A multi-chunk subject excludes only itself

- **GIVEN** an indexed subject with long content
- **WHEN** `similar` is invoked for that subject
- **THEN** no returned row is the subject

#### Scenario: Symbols sharing one region rank as similar

- **GIVEN** two indexed symbols with long content that coincides in one region only
- **WHEN** `similar` is invoked for one of them
- **THEN** the other is among the returned rows

#### Scenario: A position resolves the enclosing symbol as subject

- **GIVEN** a source position inside a method body
- **WHEN** `similar` is invoked for that position
- **THEN** the answer's subject is the method enclosing the position

#### Scenario: An ambiguous reference yields candidates

- **GIVEN** a short name shared by several indexed symbols
- **WHEN** `similar` is invoked with that name
- **THEN** a typed candidate set of the matching symbols is returned rather than an arbitrary one being chosen

#### Scenario: No other corpus symbol is typed absence

- **GIVEN** a built store whose corpus holds only the subject symbol
- **WHEN** `similar` is invoked for that symbol
- **THEN** an empty set is returned as a definite "none", distinct from an unavailable or failed answer

#### Scenario: A member subject has no comparable content

- **GIVEN** an indexed Rust struct field, and an indexed Python class-level variable
- **WHEN** `similar` is invoked for each, once for each Python backend for the Python variable
- **THEN** each answer states that the subject has no comparable content, distinct from a typed-empty answer

#### Scenario: Similar rows default to signature detail

- **GIVEN** an indexed workspace and a resolved subject
- **WHEN** `similar` is invoked with no detail requested
- **THEN** each returned row carries the signature tier of its symbol

#### Scenario: Similar detail does not change the result set

- **GIVEN** a subject with several corpus neighbors
- **WHEN** the same `similar` is invoked at two different detail levels
- **THEN** both answers return the same symbols in the same order

### Requirement: Change seed selection

> Previously: the requirement gave the reason a range answer discloses its snapshot; no rule addressed a change inside a field, an enum variant, or a module-level or class-level variable, because their spans held only their names.

The system SHALL seed the impact assessment from a git diff selected by a seed mode — the working-tree change (default), the staged change, or a revision range — optionally narrowed to a set of paths, and SHALL recognize a renamed file as the same file across the change, so that path narrowing reaches it by either its pre-change or post-change path.
The seed SHALL be taken from the change's pre-change side — content and path alike — so that a symbol removed or renamed by the change is still resolved to its prior identity and its dependents are still reported.
An answer seeded from a revision range SHALL disclose which snapshot its dependents reflect: the current index, not either endpoint of the range.
A continuation token presented after the seeding change has moved SHALL be rejected rather than resumed against a different change's results.
A change inside a field, an enum variant, or a module-level or class-level variable SHALL seed that member.
A change inside the attributes of a Rust field or enum variant SHALL also seed each enclosing declaration up to and including the first one that is not a field or variant.
A change inside a Python class-level variable SHALL also seed its class.

Serves: blast-radius-reaches-through-members

#### Scenario: A range answer discloses which snapshot its dependents reflect

- **GIVEN** a revision range whose seeds resolve against the range's pre-change side
- **WHEN** `impact` is invoked for that range
- **THEN** the answer states that the dependents reported are those the current index holds, not those of either endpoint

#### Scenario: A continuation token is refused after the change moves

- **GIVEN** a truncated impact answer and its continuation token
- **WHEN** the seeding change is altered and the token is presented again
- **THEN** it is rejected as a usage error rather than resumed against the altered change's results

#### Scenario: Working-tree change seeds the assessment

- **GIVEN** a workspace with uncommitted edits to an indexed symbol
- **WHEN** `impact` is invoked in its default mode
- **THEN** the seed is the symbol touched by the working-tree change and its dependents are returned

#### Scenario: Staged mode seeds only staged changes

- **GIVEN** a workspace with both staged and unstaged edits to different indexed symbols
- **WHEN** `impact` is invoked in staged mode
- **THEN** the seed is drawn only from the staged change, and the unstaged edit does not contribute to the seed

#### Scenario: Revision-range mode seeds from the range

- **GIVEN** two revisions between which an indexed symbol changed
- **WHEN** `impact` is invoked for that revision range
- **THEN** the seed is the symbol changed across the range and its dependents are returned

#### Scenario: Path narrowing restricts the seed

- **GIVEN** a change touching indexed symbols in two directories
- **WHEN** `impact` is invoked narrowed to one of those directories
- **THEN** only symbols under that path contribute to the seed

#### Scenario: A deleted symbol still resolves to its dependents

- **GIVEN** an index matching the change's pre-change state, and a change that deletes an indexed symbol other declarations depended on
- **WHEN** `impact` is invoked
- **THEN** the deleted symbol is resolved from the pre-change side and its dependents appear in the impact answer

#### Scenario: Path narrowing reaches a renamed file by its post-change path

- **GIVEN** an index matching the change's pre-change state, and a change that renames a file into a directory and edits an indexed symbol within it
- **WHEN** `impact` is invoked narrowed to the file's post-change directory
- **THEN** the edited symbol is still seeded from its pre-change side, rather than the narrowing reducing the change to an addition with no pre-change side

#### Scenario: A renamed file's changes still map

- **GIVEN** an index matching the change's pre-change state, and a change that renames a file and edits an indexed symbol within it
- **WHEN** `impact` is invoked
- **THEN** the edited symbol is resolved at its pre-change path and its dependents appear in the impact answer

#### Scenario: A change to a Rust field's type seeds the field

- **GIVEN** an index of a Rust struct whose field's type spans two lines, and a change to the field's type on its second line
- **WHEN** `impact` is invoked
- **THEN** the field is a seed and the struct is not

#### Scenario: A change inside a Rust field's attribute also seeds its struct

- **GIVEN** an index of a Rust struct whose field carries an attribute on its own line, and a change inside that attribute
- **WHEN** `impact` is invoked
- **THEN** the field and the struct are seeds

#### Scenario: A change inside an attribute of a variant's field seeds up to the enum

- **GIVEN** an index of a Rust enum with a struct-like variant whose field carries an attribute, and a change inside that attribute
- **WHEN** `impact` is invoked
- **THEN** the field, the variant, and the enum are seeds

#### Scenario: A change to a class-level variable's value also seeds its class

- **GIVEN** an index of a Python class whose class-level variable's value spans several lines, and a change on a line after the variable's first
- **WHEN** `impact` is invoked, once for each Python backend
- **THEN** the variable and the class are seeds

#### Scenario: A change to a module-level variable seeds the variable only

- **GIVEN** an index of a Python module whose module-level variable's value spans several lines, and a change on a line after the variable's first
- **WHEN** `impact` is invoked, once for each Python backend
- **THEN** the variable is the only seed

### Requirement: References answers disclose unconfirmed uses of the subject

> Previously: a scenario was set up through the internal join, and no use was refused because its position could not be read.

Every `references` answer whose subject resolves to one symbol SHALL carry, separate from its results, an unconfirmed-use group: the refused reference occurrences whose recorded symbols include the subject.
The group SHALL carry the total number of such uses and the uses, each with its document, its location as line and column when the refusal recorded one, its refusal kind, and the detail of that refusal: for a duplicate-ambiguous use, the symbols it may denote and their number; for any other refusal, the source text found at its position when there was any.
A use whose refusal recorded no location, or no source text, SHALL carry typed absence for it, never a fabricated value.
A use SHALL list at most a documented number of the symbols it may denote, and at most a documented length of found source text, and SHALL disclose when either is shortened.
A group with no such uses SHALL carry a total of zero and no uses.
The group SHALL list at most the answer's result limit of uses, in the same order for identical inputs, SHALL disclose when it lists fewer uses than its total, and SHALL list every use when the caller requests an unbounded answer.
The group is not a paged result set: it SHALL carry no continuation token, and every page of a paged `references` answer SHALL carry the same group.
The group's uses SHALL NOT be counted among the answer's results or in its paging disclosure.
An ambiguous-reference or unresolved-subject answer SHALL NOT carry the group.
The human rendering SHALL present the group after the unresolved-call group, and SHALL label its uses as uses that may refer to the subject but are not counted, each with its reason.

Serves: an-unreadable-position-is-not-silent

#### Scenario: A use ambiguous between duplicates is disclosed on each duplicate

- **GIVEN** a reference recorded duplicate-ambiguous between three definitions that share one descriptor
- **WHEN** `trace` is invoked over the `references` relation for each of the three definitions
- **THEN** each answer's unconfirmed-use group lists that use with all three definitions as the symbols it may denote

#### Scenario: A use refused for mismatched text is disclosed with the text found

- **GIVEN** a reference occurrence of an indexed symbol, refused because the source text at its position is not the symbol's name
- **WHEN** `trace` is invoked for that symbol over the `references` relation
- **THEN** the unconfirmed-use group lists that use with the source text found at its position

#### Scenario: A refused use with no location is listed with typed absence

- **GIVEN** a reference occurrence of an indexed symbol whose range lies beyond the end of its document, so the refusal recorded no location and no source text
- **WHEN** `trace` is invoked for that symbol over the `references` relation and the answer is returned as JSON and rendered for a human
- **THEN** the unconfirmed-use group lists that use with its document and refusal kind, its location and source text are typed absence, and the rendering states that its position is unknown

#### Scenario: A use ambiguous among many duplicates lists a bounded candidate set

- **GIVEN** a reference recorded duplicate-ambiguous among more definitions than the documented candidate bound
- **WHEN** `trace` is invoked for one of them over the `references` relation
- **THEN** the use lists exactly the bound's number of candidates, carries the full number, and discloses that the list is shortened

#### Scenario: A subject with no refused use carries an empty group

- **GIVEN** an indexed symbol that no refused reference occurrence may denote
- **WHEN** `trace` is invoked for it over the `references` relation
- **THEN** the answer carries an unconfirmed-use group with a total of zero and no uses

#### Scenario: The unconfirmed-use group is capped at the result limit

- **GIVEN** an indexed symbol that more refused reference occurrences may denote than the requested result limit
- **WHEN** `trace` is invoked for it over the `references` relation at that limit
- **THEN** the group lists exactly the limit's number of uses, carries the full total, discloses that it lists fewer uses than its total, and carries no continuation token

#### Scenario: The unconfirmed-use group renders with its reasons

- **GIVEN** a `references` answer whose unconfirmed-use group lists a duplicate-ambiguous use and a use refused for mismatched text
- **WHEN** the answer is rendered for a human
- **THEN** the group appears after the unresolved-call group, the first use names the definitions it could mean, and the second names the source text found at its position

#### Scenario: A use whose position could not be read is disclosed

- **GIVEN** a reference occurrence of an indexed symbol whose position cannot be read in any position encoding
- **WHEN** `trace` is invoked for that symbol over the `references` relation and the answer is returned as JSON and rendered for a human
- **THEN** the unconfirmed-use group lists that use with its document and the unreadable-position refusal kind, its location and source text are typed absence, and the rendering states that its position could not be read

### Requirement: Clone certainty in similar answers

> Previously: the markers were defined by shared equivalence keys, and the clone definitions kept attributes and decorators.

Within a `similar` answer, a returned symbol that is an exact clone of the subject SHALL carry a typed exact-clone marker, and a returned symbol that is a variant clone of the subject SHALL carry a typed variant-clone marker — asserting an identical token structure with only names and literal values substituted and documentation, attributes, and decorators disregarded, never behavioral equivalence.
Two symbols that each contain no other corpus-contributing symbol are exact clones when their token sequences are identical with comments, whitespace, documentation, attributes, and decorators disregarded (documentation, attributes, and decorators as code-graph's clone-equivalence keys requirement defines them).
They are variant clones when they are not exact clones but their token sequences, with comments, whitespace, documentation, attributes, and decorators disregarded, are identical under a consistent one-to-one substitution of identifiers and literal values.
Rows carrying a clone marker SHALL precede rows carrying none, exact-clone rows SHALL precede variant-clone rows, and within each certainty class the estimated-similarity order SHALL apply.
The markers derive from deterministic equivalence and SHALL never be assigned from estimated similarity; when the subject contains another corpus-contributing symbol, no row SHALL carry a clone marker.

Serves: a-declaration-reads-as-written

<!-- modified-removes: A keyless subject yields no markers -->

#### Scenario: A verbatim copy is marked exact and ranks first

- **GIVEN** an indexed function and a copy of it differing only in whitespace and comments
- **WHEN** `similar` is invoked for the function
- **THEN** the copy carries the exact-clone marker and precedes every unmarked row

#### Scenario: A copy that differs only in an attribute or decorator is marked exact

- **GIVEN** a Rust function and a copy of it that carries an extra attribute, and a Python function and a copy of it that carries an extra decorator
- **WHEN** `similar` is invoked for each original
- **THEN** its copy carries the exact-clone marker

#### Scenario: A renamed copy is marked and ordered between

- **GIVEN** an indexed function, a whitespace-variant copy, and a consistently identifier-renamed copy
- **WHEN** `similar` is invoked for the function
- **THEN** the renamed copy carries the variant-clone marker, follows the exact-clone row, and precedes every unmarked row

#### Scenario: A literal-substituted copy is marked as a variant

- **GIVEN** an indexed function and a copy of it differing only in its literal values
- **WHEN** `similar` is invoked for the function
- **THEN** the copy carries the variant-clone marker, not the exact-clone marker

#### Scenario: An edited copy carries no marker

- **GIVEN** an indexed function and a copy of it with statements added
- **WHEN** `similar` is invoked for the function
- **THEN** the edited copy carries no clone marker and is ordered by estimated similarity alone

#### Scenario: A subject that contains other symbols yields no markers

- **GIVEN** an indexed type that contains other corpus-contributing symbols
- **WHEN** `similar` is invoked for the type
- **THEN** no returned row carries a clone marker

#### Scenario: The estimated order applies within a certainty class

- **GIVEN** a subject with two variant clones, one nearer the subject's content than the other
- **WHEN** `similar` is invoked for the subject
- **THEN** the nearer variant precedes the farther within the variant class

#### Scenario: A copy with a different docstring is marked exact

- **GIVEN** an indexed Python function and a copy of it differing only in its docstring
- **WHEN** `similar` is invoked for the function
- **THEN** the copy carries the exact-clone marker

#### Scenario: A renamed test with a docstring is marked as a variant

- **GIVEN** two indexed Python test functions identical except for consistently renamed identifiers and a docstring present in only one
- **WHEN** `similar` is invoked for either test
- **THEN** the other test carries the variant-clone marker
