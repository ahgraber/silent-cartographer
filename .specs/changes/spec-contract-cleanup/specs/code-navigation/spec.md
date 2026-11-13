# Delta for Code Navigation

## MODIFIED Requirements

### Requirement: Change seed selection

> Previously: the requirement gave the reason a range answer discloses its snapshot.

The system SHALL seed the impact assessment from a git diff selected by a seed mode — the working-tree change (default), the staged change, or a revision range — optionally narrowed to a set of paths, and SHALL recognize a renamed file as the same file across the change, so that path narrowing reaches it by either its pre-change or post-change path.
The seed SHALL be taken from the change's pre-change side — content and path alike — so that a symbol removed or renamed by the change is still resolved to its prior identity and its dependents are still reported.
An answer seeded from a revision range SHALL disclose which snapshot its dependents reflect: the current index, not either endpoint of the range.
A continuation token presented after the seeding change has moved SHALL be rejected rather than resumed against a different change's results.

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

### Requirement: Impact freshness across the straddle

> Previously: three sentences carried their reasons.

The system SHALL label every impact answer as either exact — the index matches the change's pre-change state, meaning the workspace's discovered sources with the change reverted — or approximate — it does not.
A change whose pre-change side the system cannot reconstruct from the workspace SHALL be labeled approximate rather than assumed to match.
A changed region in a document the index does not hold SHALL be reported as unmappable rather than silently dropped; a region in a document the index holds, where the index has no declaration, SHALL NOT be reported unmappable.
A changed file whose pre-change content cannot be obtained at all SHALL be reported unmappable in whole, whether or not the index holds that document.
An approximate answer SHALL carry a runnable recovery procedure that names the resolved base revision, the index location, and the workspace identity needed to produce an exact answer, so the caller is never left to reconstruct those by hand.
The procedure SHALL NOT modify the index the query was answered from, and following it SHALL yield an exact answer for the seed mode it was emitted for.

#### Scenario: A change whose pre-change side cannot be reconstructed is approximate

- **GIVEN** a staged change to a file that also carries unstaged edits, so reverting the staged change alone does not reconstruct the file's pre-change content
- **WHEN** `impact` is invoked in staged mode
- **THEN** the answer is labeled approximate rather than exact

#### Scenario: The recovery procedure leaves the queried index untouched

- **GIVEN** an approximate impact answer whose recovery procedure has been followed to completion
- **WHEN** the index the original query was answered from is inspected
- **THEN** it is unchanged, rather than replaced by an index built at the change's base revision

#### Scenario: Following the recovery procedure yields an exact answer

- **GIVEN** an approximate impact answer for a revision range
- **WHEN** its recovery procedure is followed and the assessment re-run as the procedure directs
- **THEN** the re-run answer is labeled exact

#### Scenario: Matching index yields an exact answer

- **GIVEN** an index whose content matches the change's pre-change state
- **WHEN** `impact` is invoked
- **THEN** the answer is labeled exact

#### Scenario: An untracked source file does not forfeit exactness

- **GIVEN** an index built while an untracked source file was present, with no edits since apart from the change under assessment
- **WHEN** `impact` is invoked
- **THEN** the answer is labeled exact

#### Scenario: Mismatched index yields an approximate answer

- **GIVEN** an index whose content does not match the change's pre-change state
- **WHEN** `impact` is invoked
- **THEN** the answer is labeled approximate rather than presented as exact

#### Scenario: A changed symbol absent from the index is reported unmappable

- **GIVEN** an approximate run in which a changed region maps to no symbol present in the index
- **WHEN** `impact` is invoked
- **THEN** that region is reported as unmappable rather than omitted without trace

#### Scenario: A file whose pre-change content cannot be obtained is unmappable in whole

- **GIVEN** a change to a file the index holds a document for, whose pre-change content cannot be obtained
- **WHEN** `impact` is invoked
- **THEN** the whole file is reported unmappable, rather than its regions being dropped as merely overlapping no declaration

#### Scenario: An approximate answer carries a runnable recovery recipe

- **GIVEN** an approximate impact answer
- **WHEN** its disclosure is rendered
- **THEN** it includes a runnable recovery procedure naming the resolved base revision, the index location, and the workspace identity that together produce an exact answer

### Requirement: Heuristic-grade answers are structurally labeled

> Previously: the prohibition on the marker carried its reason.

The system SHALL carry, in every `tests` answer — in the machine answer and in the human rendering alike — a structural marker identifying the answer as derived from convention-based test classification rather than from resolved semantic fact; each returned site SHALL carry, as provenance, the convention rule that classified its enclosing declaration; and the marker SHALL accompany, never replace, the provenance and freshness labeling every answer carries.
An empty `tests` answer asserts only that no convention-classified reference site was found — never that nothing tests the subject — and SHALL carry the marker like any other `tests` answer.
An ambiguous-reference or unresolved-subject answer SHALL NOT carry the marker.
An answer of a relation derived only from resolved reference evidence SHALL NOT carry the heuristic-grade marker.

#### Scenario: Machine answer carries the marker

- **GIVEN** a `tests` query with one or more results
- **WHEN** the answer is returned as JSON
- **THEN** it carries a structural field marking the answer as convention-based classification

#### Scenario: Human render carries the marker

- **GIVEN** a `tests` query with one or more results
- **WHEN** the answer is rendered for a human
- **THEN** the rendering states that the results are convention-classified test code, not resolved semantic fact

#### Scenario: Each site carries its classification rule

- **GIVEN** a `tests` answer whose sites were classified under more than one convention rule
- **WHEN** the answer is returned as JSON
- **THEN** each site carries the convention rule that classified its enclosing declaration

#### Scenario: Resolved relations carry no heuristic marker

- **GIVEN** a `references` query against the same subject
- **WHEN** the answer is returned as JSON
- **THEN** it carries no heuristic-grade marker

#### Scenario: Unresolved subject carries no marker

- **GIVEN** a `tests` query whose subject resolves to no symbol
- **WHEN** the answer is returned as JSON
- **THEN** the typed absence carries no classification marker

#### Scenario: Ambiguous subject carries no marker

- **GIVEN** a `tests` query whose subject resolves ambiguously to several symbols
- **WHEN** the answer is returned as JSON
- **THEN** the ambiguous answer carries no classification marker

#### Scenario: Empty answer keeps the marker

- **GIVEN** a `tests` query whose subject has only production references
- **WHEN** the answer is returned as JSON
- **THEN** the empty answer carries the convention-based marker alongside its typed absence

#### Scenario: Empty human render states scoped absence

- **GIVEN** a `tests` query whose subject has only production references
- **WHEN** the answer is rendered for a human
- **THEN** the rendering presents the empty result as no convention-classified test reference found, not as proof that nothing tests the subject

#### Scenario: Heuristic marker composes with staleness

- **GIVEN** a `tests` query against an index whose sources changed since indexing
- **WHEN** the answer is returned
- **THEN** it carries both the staleness flag and the heuristic-grade marker, each independently

### Requirement: Search by meaning

> Previously: the ranking rule was stated through chunks, with a reason.

The system SHALL provide a CLI command `search` that, given a natural-language query, returns corpus-contributing symbols ordered by estimated relevance to the query, most relevant first, where a symbol's name, its documentation, and its source content all serve as relevance evidence — including name words the source spells within one compound token — and sharing exact tokens with the query is not a precondition for a symbol to be returned.
A symbol SHALL be ranked by the region of its content that best matches the query, wherever in the symbol that region lies.
Among the candidates each ranking method considers, no symbol SHALL rank higher because its content is longer.
An answer MAY be drawn from a bounded set of candidates; every answer already states that its rows are candidates and not a complete list, and the bound never changes the order of the candidates the answer returns.
Each result row SHALL identify its symbol and location and carry content at a per-query detail level — location, signature, interface, or body — with signature as the default, and the chosen detail SHALL NOT alter which symbols are returned or their order.
Each corpus-contributing symbol SHALL appear at most once in a search answer, and a search against a store whose corpus is empty SHALL be a typed-empty answer, not a failure.

#### Scenario: Documentation words match without the name

- **GIVEN** an indexed function whose documentation describes its behavior
- **WHEN** `search` is invoked with words drawn from that documentation, none of which appear in the function's name
- **THEN** the function is among the returned rows

#### Scenario: Name words match as natural language

- **GIVEN** an indexed function whose compound name joins several words into one source token
- **WHEN** `search` is invoked with those words as separate natural-language words
- **THEN** the function is among the returned rows

#### Scenario: Content late in a long symbol is findable

- **GIVEN** an indexed symbol with long content, with distinctive content near its end
- **WHEN** `search` is invoked with words drawn from that content
- **THEN** the symbol is among the returned rows

#### Scenario: Rows default to signature detail

- **GIVEN** an indexed workspace
- **WHEN** `search` is invoked with no detail requested
- **THEN** each returned row carries the signature tier of its symbol

#### Scenario: Detail does not change the result set

- **GIVEN** an indexed workspace and a query with several relevant symbols
- **WHEN** the same search is invoked at two different detail levels
- **THEN** both answers return the same symbols in the same order

#### Scenario: A symbol appears at most once

- **GIVEN** an indexed function relevant to a query through both its name and its documentation
- **WHEN** `search` is invoked with that query
- **THEN** the function appears exactly once in the answer

#### Scenario: A multi-chunk symbol appears at most once

- **GIVEN** an indexed symbol with long content, in which more than one region is relevant to a query
- **WHEN** `search` is invoked with that query
- **THEN** the symbol appears exactly once in the answer

#### Scenario: An empty corpus is typed absence

- **GIVEN** a built store whose corpus holds no passages
- **WHEN** `search` is invoked
- **THEN** an empty set is returned as a definite "none", distinct from an unavailable or failed answer

### Requirement: Similar-code lookup

> Previously: similarity was stated through chunks, with a reason.

The system SHALL provide a CLI command `similar` that, given a subject symbol supplied as a symbol reference or a source position — resolved under the symbol-reference resolution contract, a position resolving to the symbol enclosing it — returns other corpus-contributing symbols ordered by estimated similarity of their content to the subject's, most similar first.
Similarity between the subject and a candidate SHALL be judged by the regions of their content that match best, and two symbols that share one region of content SHALL rank as similar.
Among the candidates each ranking method considers, no candidate SHALL rank higher because its content is longer.
An answer MAY be drawn from a bounded set of candidates; like a `search` answer, it states that its rows are candidates and not a complete list.
The subject SHALL NOT appear in its own answer.
Each result row SHALL identify its symbol and location and carry content at the same per-query detail axis as `search`, with signature as the default, and the chosen detail SHALL NOT alter which symbols are returned or their order.
An ambiguous subject reference SHALL yield the typed candidate set, and a corpus containing no symbol other than the subject SHALL yield a typed-empty answer.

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

#### Scenario: Similar rows default to signature detail

- **GIVEN** an indexed workspace and a resolved subject
- **WHEN** `similar` is invoked with no detail requested
- **THEN** each returned row carries the signature tier of its symbol

#### Scenario: Similar detail does not change the result set

- **GIVEN** a subject with several corpus neighbors
- **WHEN** the same `similar` is invoked at two different detail levels
- **THEN** both answers return the same symbols in the same order

### Requirement: Clone certainty in similar answers

> Previously: the markers were defined by shared equivalence keys.

Within a `similar` answer, a returned symbol that is an exact clone of the subject SHALL carry a typed exact-clone marker, and a returned symbol that is a variant clone of the subject SHALL carry a typed variant-clone marker — asserting an identical token structure with only names and literal values substituted and documentation disregarded, never behavioral equivalence.
Two symbols that each contain no other corpus-contributing symbol are exact clones when their token sequences are identical with comments, whitespace, and documentation disregarded, documentation as code-graph's clone-equivalence keys requirement defines it.
They are variant clones when they are not exact clones but their token sequences, with comments, whitespace, and documentation disregarded, are identical under a consistent one-to-one substitution of identifiers and literal values.
Rows carrying a clone marker SHALL precede rows carrying none, exact-clone rows SHALL precede variant-clone rows, and within each certainty class the estimated-similarity order SHALL apply.
The markers derive from deterministic equivalence and SHALL never be assigned from estimated similarity; when the subject contains another corpus-contributing symbol, no row SHALL carry a clone marker.

<!-- modified-removes: A keyless subject yields no markers -->

#### Scenario: A verbatim copy is marked exact and ranks first

- **GIVEN** an indexed function and a copy of it differing only in whitespace and comments
- **WHEN** `similar` is invoked for the function
- **THEN** the copy carries the exact-clone marker and precedes every unmarked row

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

### Requirement: Corpus clone groups

> Previously: groups were defined by shared equivalence keys.

The system SHALL provide a CLI command `clones` that, given no subject, lists every group of two or more corpus-contributing symbols that are clones of one another, and within each group identifies which members are exact clones of each other.
Every symbol that has a clone among the corpus-contributing symbols SHALL appear in exactly one group.
A group SHALL be identified as exact when all its members are exact clones of one another, and as variant otherwise.
Groups SHALL be ordered deterministically, groups of longer token sequences before groups of shorter ones.
The answer SHALL be bounded and resumable, the limit counting groups, and a corpus in which no symbol has a clone SHALL yield a typed-empty answer.

<!-- modified-removes: No shared key is typed absence -->

#### Scenario: Exact copies form an exact group

- **GIVEN** three indexed functions differing only in whitespace, comments, and documentation
- **WHEN** `clones` is invoked with no subject
- **THEN** one exact group holds the three functions

#### Scenario: A variant group shows its exact subsets

- **GIVEN** two exact copies of an indexed function and a consistently renamed third copy
- **WHEN** `clones` is invoked with no subject
- **THEN** one variant group holds all three, and the two exact copies are identified as exact clones of each other

#### Scenario: A symbol with no clone is not listed

- **GIVEN** an indexed function that is a clone of no other symbol
- **WHEN** `clones` is invoked with no subject
- **THEN** the function appears in no group

#### Scenario: Longer clones are listed first

- **GIVEN** a clone group of short functions and a clone group of long functions
- **WHEN** `clones` is invoked with no subject
- **THEN** the group of long functions precedes the group of short functions

#### Scenario: A corpus without clones is typed absence

- **GIVEN** an indexed workspace in which no two symbols are clones of each other
- **WHEN** `clones` is invoked with no subject
- **THEN** an empty set is returned as a definite "none", distinct from a failed answer

#### Scenario: Groups page deterministically

- **GIVEN** a corpus with more clone groups than the result limit
- **WHEN** the answer is paged to the end through its continuation tokens
- **THEN** the concatenated pages equal the unbounded answer

### Requirement: Shared fragments of a subject

> Previously: data tokens, whole-symbol clones, and the comparison limit were stated through internal components.

Given a subject symbol supplied as a symbol reference or a source position, resolved under the symbol-reference resolution contract, `clones` SHALL return the subject's whole-symbol clones and its shared fragments.
A whole-symbol clone is another symbol that is an exact clone or a variant clone of the subject, marked exact or variant as in `similar`.
A shared fragment is a pair of token runs, one in the comparable content of the subject and one in the comparable content of another symbol, as the shared-fragment evidence requirement defines comparable content, reported as a location in each symbol.
A data token is a literal value, a sign directly before a numeric literal, a punctuation token, or, in a language in which the system recognizes record literals, a field or key name of a record literal, or the name or keyword that opens one.
A data stretch is a maximal stretch of consecutive data tokens that the two symbols hold at corresponding positions and that is at least the documented data-stretch length, measured over the whole stretch, not only the part a run includes.
In every reported pair of runs, each token SHALL have the same data role as its counterpart, and the pair SHALL be identical, marked exact, or identical under a consistent one-to-one substitution of identifiers and literal values within the runs, marked variant, after documentation is disregarded, except that every token of a data stretch that a run includes SHALL be identical in both runs.
A language in which the system recognizes no record literals satisfies this requirement with literal values and punctuation as its only data tokens.
No reported run SHALL include the boundary of a contained corpus-contributing symbol.
No reported run SHALL be shorter than the documented guaranteed fragment length.
The system MAY stop comparing the subject with a symbol before the comparison completes.
Every pair of runs that meets that definition and is at least the guaranteed length SHALL be contained in a reported pair, except where the comparison of the two symbols stopped before completing.
A symbol whose comparison with the subject stopped before completing SHALL have no fragment rows, and the answer SHALL name it as not compared completely.
No reported pair SHALL be contained in another reported pair for the same two symbols, and a symbol reported as a whole-symbol clone SHALL have no fragment rows.
The subject SHALL NOT appear in its own answer.
A subject with no comparable content SHALL yield a typed answer stating that the subject has no comparable content, distinct from an answer that found no clone.
An ambiguous subject reference SHALL yield the typed candidate set.
The answer SHALL be bounded and resumable, ordered deterministically with longer runs first.

#### Scenario: Shared lines inside a longer method are found

- **GIVEN** an indexed long method that contains a block of statements copied from a shorter function, the block longer than the guaranteed length
- **WHEN** `clones` is invoked for the shorter function
- **THEN** the answer reports a fragment whose run in the method covers the copied block

#### Scenario: A renamed block is a variant fragment

- **GIVEN** an indexed function containing a block that another function holds with its identifiers consistently renamed
- **WHEN** `clones` is invoked for the first function
- **THEN** the fragment is reported and marked variant

#### Scenario: An inconsistently renamed block is not reported as one run

- **GIVEN** two indexed functions whose shared block merges two distinct identifiers of one into a single name in the other, and no consistent run of the guaranteed length
- **WHEN** `clones` is invoked for one of them
- **THEN** no fragment is reported for that block

#### Scenario: A block shorter than the guaranteed length is not reported

- **GIVEN** two indexed functions whose only shared run is shorter than the guaranteed length
- **WHEN** `clones` is invoked for one of them
- **THEN** no fragment row names the other function

#### Scenario: A whole-symbol clone has no fragment rows

- **GIVEN** an indexed function and an exact copy of it
- **WHEN** `clones` is invoked for the function
- **THEN** the copy is reported as an exact whole-symbol clone and has no fragment rows

#### Scenario: A docstring does not break a run

- **GIVEN** two indexed Python functions that share a block of statements and differ in their docstrings
- **WHEN** `clones` is invoked for one of them
- **THEN** the shared block is reported as an exact fragment

#### Scenario: A container subject has no comparable content

- **GIVEN** an indexed type containing several methods
- **WHEN** `clones` is invoked for the type
- **THEN** the answer states that the subject has no comparable content, distinct from a typed-empty answer

#### Scenario: Shared lines in the own code of a function with a nested function are found

- **GIVEN** an indexed function that defines a nested function, and whose own code outside the nested function contains a block copied from a second function, the block longer than the guaranteed length
- **WHEN** `clones` is invoked for the second function
- **THEN** the answer reports a fragment whose run in the first function covers the copied block

#### Scenario: A run does not include a nested symbol

- **GIVEN** two indexed functions that share the same statements, where one of them defines a nested function between two of those statements
- **WHEN** `clones` is invoked for either function
- **THEN** no reported run in the function with the nested function covers the nested function's tokens

#### Scenario: Different tables of literal values share no fragment

- **GIVEN** two indexed symbols that each hold a long table of distinct literal values, the tables holding different values
- **WHEN** `clones` is invoked for one of them
- **THEN** no fragment row joins the two tables

#### Scenario: Different table values do not extend a fragment

- **GIVEN** two indexed symbols that share one statement shorter than the guaranteed length, each statement placed between two long tables whose values differ between the symbols
- **WHEN** `clones` is invoked for one of them
- **THEN** no fragment row joins the two symbols

#### Scenario: Different tables of negative numbers share no fragment

- **GIVEN** two indexed symbols that each hold a long table of distinct negative numbers, the tables holding different values
- **WHEN** `clones` is invoked for one of them
- **THEN** no fragment row joins the two tables

#### Scenario: A copied table is an exact fragment

- **GIVEN** an indexed function that contains a long table of literal values copied from a second function
- **WHEN** `clones` is invoked for the second function
- **THEN** the answer reports an exact fragment whose run in the first function covers the table

#### Scenario: Different tables of records share no fragment

- **GIVEN** two indexed Rust functions that each hold a long table of struct expressions with the same field names and different values
- **WHEN** `clones` is invoked for one of them
- **THEN** no fragment row joins the two tables

#### Scenario: A changed constant in code remains a variant

- **GIVEN** an indexed function containing a block of statements that another function holds with one numeric constant changed
- **WHEN** `clones` is invoked for the first function
- **THEN** the block is reported as a variant fragment

#### Scenario: A repetitive pair is named, not reported in part

- **GIVEN** an indexed subject and another symbol whose comparison with the subject stops before completing, such as two long tables of distinct literal values
- **WHEN** `clones` is invoked for the subject
- **THEN** the answer names the other symbol as not compared completely, reports no fragment row for it, and reports the rows of every other symbol

#### Scenario: No shared run is typed absence

- **GIVEN** an indexed function that shares no run of the guaranteed length and is a clone of no symbol
- **WHEN** `clones` is invoked for the function
- **THEN** an empty set is returned as a definite "none", distinct from a failed answer

#### Scenario: A position resolves the enclosing symbol

- **GIVEN** a source position inside a method body
- **WHEN** `clones` is invoked for that position
- **THEN** the answer's subject is the method enclosing the position

#### Scenario: Rust fragments are found

- **GIVEN** two indexed Rust functions that share a block of statements longer than the guaranteed length
- **WHEN** `clones` is invoked for one of them
- **THEN** the shared block is reported as a fragment

### Requirement: Semantic answers are structurally labeled

> Previously: two sentences carried their reasons.

Every `search` and `similar` answer — a typed-empty answer included — SHALL carry, in the machine answer and the human rendering alike, a structural marker identifying the ranking as model-derived estimation rather than resolved semantic fact, and SHALL carry the store's recorded semantic-index identity as provenance.
The machine answer SHALL carry the recorded identity whole; the human rendering MAY present the identity in condensed form.
An ambiguous-reference or unresolved-subject answer SHALL NOT carry the marker or the semantic-index provenance.
The human rendering and the commands' self-descriptions SHALL present the results as the nearest candidates the index holds — never as the complete set of relevant code, and an empty or truncated answer never as evidence that no relevant code exists.
A clone-certainty marker derives from deterministic equivalence and SHALL NOT be presented as part of the estimated ranking's heuristic grade.
The marker SHALL accompany, never replace, the provenance, freshness, and staleness labeling every answer carries.

#### Scenario: Machine answer carries the marker and provenance

- **GIVEN** a `search` query with one or more results
- **WHEN** the answer is returned as JSON
- **THEN** it carries a structural field marking the ranking as model-derived estimation and the semantic-index identity as provenance

#### Scenario: Human render frames results as candidates

- **GIVEN** a `search` query with one or more results
- **WHEN** the answer is rendered for a human
- **THEN** the rendering presents the rows as the nearest candidates by estimated relevance, not as the complete set of matches

#### Scenario: An empty answer keeps the marker and scoped absence

- **GIVEN** a `search` against a built store whose corpus holds no passages
- **WHEN** the answer is returned
- **THEN** the typed-empty answer carries the marker, and the human rendering does not present the absence as proof that no relevant code exists

#### Scenario: The marker composes with staleness

- **GIVEN** a `similar` query against an index whose sources changed since indexing
- **WHEN** the answer is returned
- **THEN** it carries both the staleness flag and the estimation marker, each independently

#### Scenario: Clone markers are presented as fact

- **GIVEN** a `similar` answer containing a row with the exact-clone marker
- **WHEN** the answer is rendered for a human
- **THEN** the clone marker is presented as deterministic equivalence, distinct from the estimated ranking

#### Scenario: An ambiguous subject carries no marker

- **GIVEN** a `similar` subject reference that resolves ambiguously to several symbols
- **WHEN** the answer is returned as JSON
- **THEN** the candidate-set answer carries neither the estimation marker nor the semantic-index provenance

#### Scenario: An unresolved subject carries no marker

- **GIVEN** a `similar` subject reference that resolves to no symbol
- **WHEN** the answer is returned as JSON
- **THEN** the typed absence carries neither the estimation marker nor the semantic-index provenance

### Requirement: Answers report locations as line and column

> Previously: a scenario was set up through an internal join discrepancy.

Every location in every answer — a result's location in `get`, `trace`, `find`, `search`, `similar`, and `impact`, a region `impact` could not map, and a discrepancy row in the index status report — SHALL carry its start and end line and column beside its byte offsets in the machine answer, and both forms SHALL denote the same positions.
The line and column of a location drawn from the index SHALL describe the text the index was built from, as its byte offsets do, including when that answer is marked stale.
The line and column of a region `impact` could not map SHALL describe the pre-change text that region's byte offsets describe, and SHALL be absent when that pre-change text could not be read.
For a query that reads no `--at` position, the machine answer SHALL be the same whichever position unit the caller selects.
Under the line position unit, which is the default, the human rendering SHALL name a location's start as `path:line:column`; under the byte position unit, it SHALL name the location as `path:start-end` in byte offsets.

#### Scenario: A result location carries both forms

- **GIVEN** an indexed symbol
- **WHEN** `find` returns it with `--json`
- **THEN** its location carries byte offsets and a start and end line and column, and both denote the same positions

#### Scenario: The default human rendering names line and column

- **GIVEN** an indexed symbol defined at line 12, column 5
- **WHEN** `get` returns it at location detail without `--json`
- **THEN** the rendering names the location as `path:12:5`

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

### Requirement: References answers disclose unconfirmed uses of the subject

> Previously: a scenario was set up through the internal join.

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

### Requirement: Empty answers of reference-derived relations claim no proof

> Previously: the exemption carried its reason.

An empty answer of `references`, `dependents`, `importers`, or `tests`, and an `impact` answer whose seeds have no resolved dependent, assert only that the index recorded no resolved instance of the relation.
Such an answer SHALL keep its typed outcome, distinct from an unavailable or failed answer, and SHALL NOT be described, in its human rendering, in the command's self-description, or in the MCP tool description, as a definite or complete empty set.
Its human rendering SHALL state that no resolved instance was recorded, or for a `tests` answer that no convention-classified test reference was found; for a `references` answer, SHALL state the totals of its unresolved-call and unconfirmed-use groups; and SHALL state that calls made by frameworks, implicit calls such as constructors and operators, and lookups by string are not seen.
The empty answers of `containers`, `contains`, and `implementers`, and an `impact` answer whose change touches no indexed symbol, are outside this requirement.

#### Scenario: An empty references answer states what it cannot see

- **GIVEN** an indexed Python function with no resolved reference, no unresolved call that shares its name, and no refused use, such as a view function registered with a route decorator
- **WHEN** `trace` is invoked for it over the `references` relation and the answer is rendered for a human
- **THEN** the answer has the empty outcome, and the rendering states that no resolved reference was recorded, that no unresolved call and no unconfirmed use was found, and that calls by frameworks, implicit calls, and lookups by string are not seen, and does not call the result definite

#### Scenario: An empty references answer with unresolved calls gives their total

- **GIVEN** an indexed Python method with no resolved reference, whose name is the called name of recorded unresolved calls
- **WHEN** `trace` is invoked for it over the `references` relation and the answer is rendered for a human
- **THEN** the answer has the empty outcome, and the rendering states the total of the unresolved-call group and does not call the result definite

#### Scenario: An empty dependents answer states what it cannot see

- **GIVEN** an indexed function on which no indexed symbol depends
- **WHEN** `trace` is invoked for it over the `dependents` relation and the answer is rendered for a human
- **THEN** the rendering states that no resolved dependent was recorded and that calls by frameworks, implicit calls, and lookups by string are not seen, and does not call the result definite

#### Scenario: An empty importers answer states what it cannot see

- **GIVEN** an indexed module that no indexed module imports
- **WHEN** `trace` is invoked for it over the `importers` relation and the answer is rendered for a human
- **THEN** the rendering states that no resolved importer was recorded and does not call the result definite

#### Scenario: An empty tests answer states what it cannot see

- **GIVEN** an indexed function referenced only from production code
- **WHEN** `trace` is invoked for it over the `tests` relation and the answer is rendered for a human
- **THEN** the rendering states that no convention-classified test reference was found and that calls by frameworks, implicit calls, and lookups by string are not seen, and does not call the result definite

#### Scenario: An impact answer with no dependents states what it cannot see

- **GIVEN** a workspace whose diff changes an indexed function on which no indexed symbol depends
- **WHEN** `impact` is invoked and the answer is rendered for a human
- **THEN** the rendering lists the changed function as a seed, states that no resolved dependent was recorded and that calls by frameworks, implicit calls, and lookups by string are not seen, and does not call the result definite

#### Scenario: An impact answer that touches no indexed symbol stays definite

- **GIVEN** a workspace whose diff touches only comments, blank lines, or files the graph does not track
- **WHEN** `impact` is invoked and the answer is rendered for a human
- **THEN** the rendering states that the change touches nothing the graph tracks, as a definite none

#### Scenario: Structural relations keep the definite wording

- **GIVEN** an indexed function that contains no declaration
- **WHEN** `trace` is invoked for it over the `contains` relation and the answer is rendered for a human
- **THEN** the rendering calls the result a definite empty set
