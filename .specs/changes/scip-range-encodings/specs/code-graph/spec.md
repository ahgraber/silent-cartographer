# Delta for Code Graph

## ADDED Requirements

### Requirement: Definition spans cover attributes and decorators but not leading documentation

For every persisted in-workspace symbol defined by an in-document declaration, in every supported language, the definition span SHALL start at the first attribute or decorator applied to the declaration when it has any, and otherwise at the start of its declaration form, and SHALL end where the declaration ends.
A comment before the first attribute or decorator, or before the declaration form when there is none, SHALL be outside the definition span; a comment between the first attribute or decorator and the declaration form is inside it.
The signature tier SHALL start where the definition span starts.
The declaration's documentation SHALL remain available through its interface tier.

Serves: a-declaration-reads-as-written

#### Scenario: A Rust function's span starts at its attribute and leaves out its doc comment

- **GIVEN** a Rust function preceded by a doc comment and then an attribute
- **WHEN** the index is built
- **THEN** the function's definition span starts at the attribute, its body tier holds the attribute and the function but not the doc comment, and its interface tier holds the doc comment

#### Scenario: A Rust type's span includes its derive attribute

- **GIVEN** a Rust struct preceded by a `#[derive(...)]` attribute
- **WHEN** the index is built
- **THEN** the struct's definition span starts at the derive attribute

#### Scenario: A Python decorated function's span starts at its first decorator

- **GIVEN** a Python function with two decorators, preceded by a comment
- **WHEN** the index is built
- **THEN** the function's definition span starts at the first decorator and does not include the comment

#### Scenario: A declaration without attributes starts at its declaration form

- **GIVEN** a Rust function with no attribute, preceded by a doc comment
- **WHEN** the index is built
- **THEN** the function's definition span starts at its declaration form

#### Scenario: A doc comment between an attribute and its item is inside the span

- **GIVEN** a Rust function written as `#[cfg(unix)]`, then a doc comment, then `fn`
- **WHEN** the index is built
- **THEN** the function's definition span and its signature tier both start at `#[cfg(unix)]`, and its interface tier carries the doc comment

### Requirement: Fields, enum variants, and scope-level variables are declarations

Each Rust named struct or union field, each Rust enum variant, and each Python assignment to a single name at module scope or class scope, including an annotated assignment and an annotation without a value, SHALL be a declaration: a persisted symbol it defines SHALL have the whole field, variant, or assignment statement as its definition span.
Module scope and class scope SHALL follow Python's scoping: only a function, a lambda, a class body, or a module body bounds a scope, so an assignment inside any other block at module or class scope, such as an `if`, `try`, `with`, `for`, `while`, or `match` block, is at that scope.
A function parameter, a variable assigned inside a function body, and an assignment whose target is not a single name SHALL NOT be declarations; a persisted symbol they define SHALL keep its name as its definition span.
A field of a Rust enum variant SHALL be enclosed by that variant, and the variant by its enum.
The symbol kind of such a declaration SHALL be `field` for a Rust field, `enum_member` for a Rust enum variant, and `variable` for a Python module-level or class-level variable, under every backend of the language.

Serves: a-declaration-reads-as-written, blast-radius-reaches-through-members

#### Scenario: Members carry their own kinds

- **GIVEN** an indexed Rust struct with a field, a Rust enum with a variant, and a Python class with a class-level variable in a module with a module-level variable
- **WHEN** each member is retrieved, once for each Python backend for the Python members
- **THEN** the field's kind is `field`, the variant's kind is `enum_member`, and both Python variables' kind is `variable`

#### Scenario: A Rust constant keeps its kind

- **GIVEN** an indexed Rust `const` item and an indexed Rust `static` item
- **WHEN** each is retrieved
- **THEN** both have kind `constant`

#### Scenario: A Rust field's body is the whole field

- **GIVEN** a Rust struct with a field `items: Arc<Mutex<Vec<String>>>`
- **WHEN** the field's body tier is retrieved
- **THEN** it is `items: Arc<Mutex<Vec<String>>>`

#### Scenario: A Rust tuple variant's body is the whole variant

- **GIVEN** a Rust enum with a variant `Regex(String)`
- **WHEN** the variant's body tier is retrieved
- **THEN** it is `Regex(String)`

#### Scenario: A struct-like variant encloses its fields

- **GIVEN** a Rust enum with a variant `Suffix { suffix: String }`
- **WHEN** the enclosure of the field `suffix` and of the variant `Suffix` is queried
- **THEN** the field's enclosing construct is the variant, and the variant's enclosing construct is the enum

#### Scenario: A Python module-level variable's body is its statement

- **GIVEN** a Python module holding `TIMEOUT = 30`
- **WHEN** the variable's body tier is retrieved
- **THEN** it is `TIMEOUT = 30`

#### Scenario: A Python class-level variable's body is its statement

- **GIVEN** a Python class holding `request_class: type[Request] = Request`
- **WHEN** the class variable's body tier is retrieved
- **THEN** it is `request_class: type[Request] = Request`

#### Scenario: An assignment in a module-level block is at module scope

- **GIVEN** a Python module holding `try:` with `import x` and `except ImportError:` with `x = None`
- **WHEN** the index is built
- **THEN** the definition of `x` at `x = None` has that assignment statement as its definition span

#### Scenario: An assignment in a module-level match case is at module scope

- **GIVEN** a Python module holding a `match` statement whose `case _:` block assigns `mode = "default"`
- **WHEN** the index is built
- **THEN** the definition of `mode` has that assignment statement as its definition span

#### Scenario: Parameters and locals keep their names as spans

- **GIVEN** a Python function with a parameter `request` that assigns `result = compute()` in its body
- **WHEN** the index is built
- **THEN** any persisted symbol for `request` or `result` has its name as its definition span

#### Scenario: A multiple-target assignment is not a declaration

- **GIVEN** a Python module holding `a, b = load()`
- **WHEN** the index is built
- **THEN** any persisted symbol for `a` or `b` has its name as its definition span

### Requirement: A declaration the syntax tree cannot see takes its extent from the indexer

For a persisted in-workspace function, method, or type whose definition location holds no declaration in the syntax tree, such as a function a macro generates, the system SHALL use the enclosing range the backend supplies for the definition occurrence as the definition span, when that range contains the occurrence's own range and no other persisted definition has the same range, with any comment at the range's start left out.
Any other definition without a syntax declaration, such as a Python instance attribute assigned through `self`, SHALL keep its name as its definition span, whatever range the backend supplies.
A definition for which the backend supplies no such range SHALL keep its name as its definition span.
A definition whose span the backend supplied SHALL have signature, interface, and body tiers equal to the span's source text, because no declaration form is distinguishable within it.
Where the syntax tree holds a declaration at the definition's location, the declaration's span SHALL be the definition span, whatever enclosing range the backend supplies.
A reference located within a definition span taken from the backend SHALL be enclosed by that definition for attribution.

Serves: a-declaration-reads-as-written, blast-radius-reaches-through-members

#### Scenario: A macro-generated test function gets its full span

- **GIVEN** a Rust test function generated by a macro invocation, for which the backend supplies an enclosing range covering the invocation's body
- **WHEN** the index is built
- **THEN** the function's body tier is the source text of that range

#### Scenario: A macro-generated function's tiers are its span

- **GIVEN** a macro-generated function whose span the backend supplied
- **WHEN** its signature tier is retrieved
- **THEN** it equals its body tier, the source text of that span

#### Scenario: An instance attribute keeps its name span under every Python indexer

- **GIVEN** a Python class whose `__init__` assigns `self.argv = argv`, indexed once through each Python adapter, where the ty-scip adapter supplies an enclosing range for the attribute's definition
- **WHEN** the index is built
- **THEN** the attribute `argv` has its name as its definition span in both stores

#### Scenario: A reference inside a macro-generated function is attributed to it

- **GIVEN** a call located inside the body of a macro-generated function whose definition span came from the backend
- **WHEN** the attribution is recorded
- **THEN** the call is attributed to the macro-generated function, not to the module

#### Scenario: An enclosing range that does not contain its occurrence is ignored

- **GIVEN** a definition with no declaration in the syntax tree, whose backend enclosing range does not contain the definition occurrence's range
- **WHEN** the index is built
- **THEN** the definition keeps its name as its definition span

#### Scenario: A range shared by several definitions is ignored

- **GIVEN** one macro invocation that generates several test functions, for each of which the backend supplies the whole invocation as the enclosing range
- **WHEN** the index is built
- **THEN** each generated function keeps its name as its definition span, and a reference inside the invocation is attributed as though the functions had no span

#### Scenario: The syntax tree's declaration wins over the backend's range

- **GIVEN** a Rust function whose backend enclosing range starts at its doc comment
- **WHEN** the index is built
- **THEN** the function's definition span is the syntax tree's declaration span, which starts after the doc comment

#### Scenario: A leading doc comment is left out of a backend range

- **GIVEN** a macro-generated function whose backend enclosing range starts at a doc comment
- **WHEN** the index is built
- **THEN** the function's definition span starts after the doc comment

#### Scenario: A backend that supplies no enclosing range leaves the name span

- **GIVEN** a definition with no declaration in the syntax tree, indexed by a backend that supplies no enclosing range for it
- **WHEN** the index is built
- **THEN** the definition keeps its name as its definition span

### Requirement: References inside members, attributes, decorators, and indexer-supplied spans keep their enclosing declaration's edge

When an aligned reference occurrence is attributed to a Rust field or enum variant, to a Python variable declared at module or class scope, to a declaration because it lies within that declaration's attributes or decorators, or to a definition whose span the backend supplied, the system SHALL persist, in addition to the edge from that declaration, the dependency edge the occurrence's nearest enclosing declaration outside that member, attribute, decorator, or supplied span produces: a `uses` edge from that declaration, or an `imports` edge from the module when no narrower declaration encloses it.

Serves: blast-radius-reaches-through-members

#### Scenario: A field's type keeps its struct's edge

- **GIVEN** a Rust struct `Candidate` with a field `basename: Cow<'a, [u8]>`
- **WHEN** the index is built
- **THEN** `uses` edges to `Cow` are persisted from both the field `basename` and the struct `Candidate`

#### Scenario: A variant's payload keeps its enum's edge

- **GIVEN** a Rust enum `Token` with a variant `Literal(String)`
- **WHEN** the index is built
- **THEN** `uses` edges to `String` are persisted from both the variant `Literal` and the enum `Token`

#### Scenario: A class variable's value keeps its class's edge

- **GIVEN** a Python class `SessionInterface` holding `null_session_class = NullSession`
- **WHEN** the index is built
- **THEN** `uses` edges to `NullSession` are persisted from both the class variable and the class

#### Scenario: A module variable's value keeps its module's import edge

- **GIVEN** a Python module holding `bp = Blueprint("auth", __name__)`
- **WHEN** the index is built
- **THEN** a `uses` edge from `bp` and an `imports` edge from the module to the `Blueprint` symbol the call resolves to are persisted

#### Scenario: A decorator keeps its scope's edge

- **GIVEN** a Python module-level function decorated with `@pytest.fixture`
- **WHEN** the index is built
- **THEN** a `uses` edge from the function and an `imports` edge from the module to `pytest.fixture` are persisted

#### Scenario: A method's decorator keeps its class's edge

- **GIVEN** a Python method decorated with `@property` in a class
- **WHEN** the index is built
- **THEN** `uses` edges to `property` are persisted from both the method and the class

#### Scenario: A Rust attribute keeps its scope's edge

- **GIVEN** a Rust struct at module scope with an attribute that names a symbol of the workspace
- **WHEN** the index is built
- **THEN** a `uses` edge from the struct and an `imports` edge from the module to that symbol are persisted

#### Scenario: A call inside a macro-generated function keeps its module's edge

- **GIVEN** a module-level macro invocation that generates one test function whose span the backend supplied, and a call inside it to a workspace function
- **WHEN** the index is built
- **THEN** a `uses` edge from the generated function and an `imports` edge from the module to the called function are persisted

## MODIFIED Requirements

### Requirement: Reference occurrences carry enclosing-declaration attribution

> Previously: a reference within a declaration's attributes or decorators was attributed to the declaration's surrounding scope, and a reference within a field, enum variant, or scope-level variable to the declaration around it.

The system SHALL attribute every aligned reference occurrence to the nearest persisted declaration that encloses it in the indexed source, and SHALL attribute an occurrence enclosed by no narrower declaration to its module — never to a fabricated declaration.
A reference located within the attributes or decorators applied to a declaration SHALL be enclosed by that declaration.
Where more than one persisted definition shares a location, the system SHALL NOT attribute an occurrence to any of them, and SHALL attribute it as though no persisted declaration enclosed it.
The work performed to resolve one occurrence's attribution SHALL be bounded by that occurrence's enclosing-declaration chain, and SHALL NOT grow with the number of definitions the build persists.

Serves: blast-radius-reaches-through-members

#### Scenario: Reference inside a method attributes to the method

- **GIVEN** an aligned reference occurrence located inside a method body
- **WHEN** the attribution is recorded
- **THEN** the occurrence is attributed to that method

#### Scenario: Reference inside a closure attributes to the declaring function

- **GIVEN** an aligned reference occurrence inside a closure defined within a function
- **WHEN** the attribution is recorded
- **THEN** the occurrence is attributed to the enclosing function, since the closure is not a persisted symbol

#### Scenario: Module-level reference attributes to the module

- **GIVEN** an aligned reference occurrence at module scope, enclosed by no narrower declaration
- **WHEN** the attribution is recorded
- **THEN** the occurrence is attributed to the module

#### Scenario: An ambiguous enclosing location attributes to no declaration

- **GIVEN** an aligned reference occurrence whose nearest enclosing declaration's location holds the definitions of two distinct persisted symbols
- **WHEN** the attribution is recorded
- **THEN** the occurrence is attributed to its module rather than to either symbol

#### Scenario: A larger workspace does not cost more per attribution

- **GIVEN** two workspaces with the same enclosing-declaration chains, one persisting many times as many definitions as the other
- **WHEN** references are attributed in each
- **THEN** the work performed per attribution is the same in both

#### Scenario: Reference inside a field's type attributes to the field

- **GIVEN** an aligned reference occurrence of a type located in a Rust struct field's type
- **WHEN** the attribution is recorded
- **THEN** the occurrence is attributed to the field

#### Scenario: Reference inside a module-level variable's value attributes to the variable

- **GIVEN** an aligned reference occurrence located in the value of a Python module-level variable
- **WHEN** the attribution is recorded
- **THEN** the occurrence is attributed to the variable

#### Scenario: Reference inside a decorator attributes to the decorated function

- **GIVEN** an aligned reference occurrence located in a decorator applied to a Python function
- **WHEN** the attribution is recorded
- **THEN** the occurrence is attributed to the decorated function

#### Scenario: Reference inside an attribute attributes to the attributed item

- **GIVEN** an aligned reference occurrence located in an attribute applied to a Rust struct
- **WHEN** the attribution is recorded
- **THEN** the occurrence is attributed to the struct

### Requirement: Semantic corpus

> Previously: a field, an enum variant, and a scope-level variable contributed no passage because their persisted content was only their name; no rule addressed them once they carried content.

The system SHALL derive, at build time, a semantic corpus of passages over the in-workspace symbols whose tier content is persisted: a symbol that contains no other corpus-contributing symbol contributes one passage derived from its own source content together with its identity, and a symbol that contains other corpus-contributing symbols contributes one passage derived from its interface tier together with its identity.
A symbol whose every persisted content tier is exactly its own name token SHALL contribute no passage: such content carries nothing beyond the symbol's identity, and name-only passages would displace content-bearing candidates in every answer.
A Rust field, a Rust enum variant, and a Python variable declared at class scope SHALL contribute no passage, whatever their content; a Python variable declared at module scope contributes on the same terms as any other symbol.
Containment counts contributing symbols only, so a symbol enclosing nothing but name-only or non-contributing symbols is a leaf: no nested passage exists whose content its body could double-count.
No passage SHALL derive from the full body of a symbol that contains other corpus-contributing symbols, and every corpus-contributing symbol SHALL appear in the corpus exactly once.
Corpus derivation SHALL be deterministic: identical build inputs yield identical passages.

Serves: module-values-are-findable

#### Scenario: Leaf declaration contributes its own content

- **GIVEN** an indexed function that contains no other corpus-contributing symbol
- **WHEN** the index is built
- **THEN** the corpus holds exactly one passage for the function, derived from its own source content and identity

#### Scenario: Container contributes its interface only

- **GIVEN** an indexed type containing several methods
- **WHEN** the index is built
- **THEN** the type's passage derives from its interface tier, and no passage carries the methods' bodies through the type

#### Scenario: Module passage excludes member bodies

- **GIVEN** an indexed module whose document opens with module documentation and contains several declarations
- **WHEN** the index is built
- **THEN** the module's passage derives from its interface tier, not from the whole document

#### Scenario: Every contributor appears exactly once

- **GIVEN** an indexed workspace whose modules, types, and members are all corpus-eligible
- **WHEN** the index is built
- **THEN** the corpus holds exactly one passage per contributing symbol

#### Scenario: Corpus derivation is deterministic

- **GIVEN** the same sources built into the same store twice
- **WHEN** the passages are retrieved after each build
- **THEN** the two corpora are identical

#### Scenario: A name-only symbol contributes nothing

- **GIVEN** an indexed symbol (a function parameter) whose persisted content tiers all hold only its own name token
- **WHEN** the index is built
- **THEN** the corpus holds no passage for that symbol

#### Scenario: A struct with fields stays a leaf

- **GIVEN** an indexed Rust struct with several fields and no other contained symbol
- **WHEN** the index is built
- **THEN** the corpus holds no passage for any field, and the struct's passage derives from its own source content, fields included

#### Scenario: A Python class's attributes contribute nothing

- **GIVEN** an indexed Python class holding only class-level variables
- **WHEN** the index is built
- **THEN** the corpus holds no passage for any class-level variable, and the class's passage derives from its own source content

#### Scenario: A module-level variable contributes its statement

- **GIVEN** an indexed Python module-level variable `DEFAULT_PORTS = {"http": 80, "https": 443}`
- **WHEN** the index is built
- **THEN** the corpus holds one passage for the variable, derived from that statement and its identity

#### Scenario: A module holding only variables contributes its interface

- **GIVEN** an indexed Python module that holds module-level variables and no function or class
- **WHEN** the index is built
- **THEN** the module's passage derives from its interface tier, and each variable has its own passage

### Requirement: Clone-equivalence keys

> Previously: the token sequences the keys read kept attributes and decorators, and no rule addressed definitions whose span the backend supplied.

For every corpus-contributing symbol that contains no other corpus-contributing symbol, the system SHALL persist two equivalence keys over the symbol's source: a formatting-insensitive key that two symbols share exactly when their token sequences are identical after comments, whitespace, documentation, attributes, and decorators are disregarded, and a substitution-insensitive key that two symbols share exactly when their token sequences are additionally identical under a consistent one-to-one substitution of identifiers and literal values.
Documentation here is the text the system reads as a symbol's own documentation for its interface tier: a Rust doc comment, and a Python docstring, which is the leading string statement of a function, class, or module body that Python reads as its docstring.
Attributes here are Rust attributes, and decorators are Python decorators, wherever they appear in the symbol's source.
A string statement that is not in a docstring position SHALL remain in the token sequence as a literal value.
A symbol that contains other corpus-contributing symbols SHALL carry no equivalence key, and neither SHALL a definition whose span the backend supplied.
Keys SHALL be persisted with the build and wholly superseded by each subsequent build.

Serves: a-declaration-reads-as-written

#### Scenario: Formatting variants share the formatting-insensitive key

- **GIVEN** two indexed functions whose sources differ only in whitespace and comments
- **WHEN** the index is built
- **THEN** the two functions carry the same formatting-insensitive key

#### Scenario: A consistently renamed copy shares only the substitution-insensitive key

- **GIVEN** two indexed functions identical except that one consistently renames the other's identifiers
- **WHEN** the index is built
- **THEN** the two functions carry the same substitution-insensitive key and different formatting-insensitive keys

#### Scenario: A literal-substituted copy shares only the substitution-insensitive key

- **GIVEN** two indexed functions identical except that one consistently replaces the other's literal values
- **WHEN** the index is built
- **THEN** the two functions carry the same substitution-insensitive key and different formatting-insensitive keys

#### Scenario: An inconsistent renaming shares neither key

- **GIVEN** two indexed functions alike except that one merges two distinct identifiers of the other into a single name
- **WHEN** the index is built
- **THEN** the two functions share neither equivalence key

#### Scenario: Unrelated code shares neither key

- **GIVEN** two indexed functions with different token sequences under every normalization
- **WHEN** the index is built
- **THEN** the two functions share neither equivalence key

#### Scenario: A container carries no equivalence key

- **GIVEN** an indexed type containing several methods
- **WHEN** the index is built
- **THEN** the type carries no equivalence key

#### Scenario: Keys are superseded by each build

- **GIVEN** an indexed leaf whose source then changes
- **WHEN** the store is rebuilt
- **THEN** the leaf's persisted keys are those of the new source and the prior build's keys are gone

#### Scenario: Python docstrings that differ share the formatting-insensitive key

- **GIVEN** two indexed Python functions identical except for the text of their docstrings
- **WHEN** the index is built
- **THEN** the two functions carry the same formatting-insensitive key

#### Scenario: A Python docstring present in only one copy is disregarded

- **GIVEN** two indexed Python functions identical except that only one has a docstring
- **WHEN** the index is built
- **THEN** the two functions carry the same formatting-insensitive key

#### Scenario: A renamed Python copy with a different docstring shares the substitution-insensitive key

- **GIVEN** two indexed Python test functions identical except for consistently renamed identifiers and a docstring present in only one
- **WHEN** the index is built
- **THEN** the two functions carry the same substitution-insensitive key and different formatting-insensitive keys

#### Scenario: Rust doc comments that differ share the formatting-insensitive key

- **GIVEN** two indexed Rust functions identical except for the text of their doc comments
- **WHEN** the index is built
- **THEN** the two functions carry the same formatting-insensitive key

#### Scenario: A string statement outside a docstring position stays a literal

- **GIVEN** two indexed Python functions identical except for the text of a bare string statement that follows the first statement of the body
- **WHEN** the index is built
- **THEN** the two functions carry the same substitution-insensitive key and different formatting-insensitive keys

#### Scenario: A Rust attribute present in only one copy is disregarded

- **GIVEN** two indexed Rust functions identical except that only one carries `#[inline]`
- **WHEN** the index is built
- **THEN** the two functions carry the same formatting-insensitive key

#### Scenario: Python decorators that differ are disregarded

- **GIVEN** two indexed Python functions identical except for their decorators
- **WHEN** the index is built
- **THEN** the two functions carry the same formatting-insensitive key

#### Scenario: A macro-generated function carries no key

- **GIVEN** two macro-generated test functions whose spans the backend supplied, each from its own invocation of the same macro
- **WHEN** the index is built
- **THEN** neither function carries an equivalence key

### Requirement: Shared-fragment evidence persisted per build

> Previously: comparable content disregarded documentation but kept attributes and decorators, and no rule addressed definitions whose span the backend supplied.

For every corpus-contributing symbol with comparable content, the system SHALL persist with the build the evidence that the shared-fragment answer reads, derived from that comparable content.
A symbol that carries equivalence keys has as comparable content the token sequence the keys read, with documentation, attributes, and decorators disregarded.
A function or method that contains other corpus-contributing symbols has as comparable content the same token sequence over its own span, with the tokens of each contained corpus-contributing symbol replaced by one boundary that no run of shared tokens can include.
Any other symbol, such as a type or module that contains other corpus-contributing symbols, or a definition whose span the backend supplied, has no comparable content and SHALL contribute no evidence.
The evidence SHALL be wholly superseded by each subsequent build, a build that fails SHALL leave the prior build's evidence intact and authoritative, and a rebuild over unchanged sources SHALL yield identical evidence.
The build SHALL record with the evidence the guaranteed fragment length and the data-stretch length it was derived under, and the shared-fragment answer SHALL apply that recorded data-stretch length and apply and report that recorded guaranteed length.

Serves: a-declaration-reads-as-written

#### Scenario: A leaf contributes evidence

- **GIVEN** an indexed function longer than the guaranteed fragment length
- **WHEN** the index is built
- **THEN** the store holds shared-fragment evidence for the function

#### Scenario: A container contributes no evidence

- **GIVEN** an indexed type containing several methods
- **WHEN** the index is built
- **THEN** the store holds no shared-fragment evidence for the type itself

#### Scenario: A function that contains a nested function contributes evidence for its own code

- **GIVEN** an indexed function that defines a nested function, and whose own code outside the nested function is longer than the guaranteed fragment length
- **WHEN** the index is built
- **THEN** the store holds shared-fragment evidence for the function derived from its own code, and separate evidence for the nested function

#### Scenario: Rebuild over unchanged sources is idempotent

- **GIVEN** a store built from a set of sources
- **WHEN** the same sources are built into the same store again
- **THEN** the persisted shared-fragment evidence is identical to the first build's

#### Scenario: Evidence of a changed leaf is replaced

- **GIVEN** an indexed leaf whose source then changes
- **WHEN** the store is rebuilt
- **THEN** the leaf's evidence derives from the new source and no evidence from the prior source remains

#### Scenario: A failed build leaves prior evidence authoritative

- **GIVEN** a store holding a completed build's shared-fragment evidence
- **WHEN** a subsequent build fails before completing
- **THEN** the prior build's evidence remains retrievable, unchanged

#### Scenario: The answer applies the length the store records

- **GIVEN** a store whose recorded guaranteed fragment length differs from the length the binary builds with
- **WHEN** a shared-fragment answer is computed from that store
- **THEN** the answer applies and reports the recorded length

#### Scenario: Shared fragments are found across attributed copies

- **GIVEN** two indexed Rust functions longer than the guaranteed fragment length, identical except that one carries an attribute
- **WHEN** a shared-fragment answer is computed for one of them
- **THEN** the other is reported as sharing a fragment of the guaranteed length or longer

#### Scenario: A macro-generated function contributes no evidence

- **GIVEN** a macro-generated function whose span the backend supplied
- **WHEN** the index is built
- **THEN** the store holds no shared-fragment evidence for it

### Requirement: Join alignment accounting

> Previously: the refusal outcomes were text-mismatch, semantic-only, and duplicate-ambiguous.

The system SHALL record, for every build, the number of semantic occurrences accepted under each named alignment rule and the number in each refusal outcome — text-mismatch, semantic-only, duplicate-ambiguous, and unreadable-position — plus the number of unresolved syntax-only constructs, and SHALL make these counts retrievable; the per-rule acceptance counts and the refusal counts together SHALL sum to the total semantic occurrences the build processed.
An occurrence whose source position cannot be read in any position encoding SHALL be counted in the unreadable-position outcome.

Serves: an-unreadable-position-is-not-silent

#### Scenario: Outcome counts recorded

- **GIVEN** a build over sources that produce occurrences in more than one join outcome
- **WHEN** the build completes
- **THEN** each per-rule acceptance count and each refusal count is recorded and retrievable alongside the index's provenance

#### Scenario: Counts conserve the occurrence total

- **GIVEN** a completed build
- **WHEN** the per-rule acceptance counts and the text-mismatch, semantic-only, duplicate-ambiguous, and unreadable-position counts are summed
- **THEN** the sum equals the total number of semantic occurrences the build processed

#### Scenario: An unreadable occurrence is counted

- **GIVEN** an index in which one occurrence carries no readable position and the rest carry readable positions
- **WHEN** the build completes
- **THEN** the unreadable-position count is one

#### Scenario: The human status report names the unreadable count

- **GIVEN** a completed build with one unreadable occurrence
- **WHEN** `status` is rendered for a human
- **THEN** the report states the unreadable-position count alongside the other refusal counts

### Requirement: Join discrepancies are inspectable

> Previously: no refusal outcome described an occurrence whose position could not be read.

For every semantic occurrence whose join outcome is not aligned, the system SHALL persist the discrepancy's location, outcome kind, expected symbol name, and the source text found at that location, wholly superseded by each subsequent build; SHALL make that detail retrievable through the CLI; the default listing SHALL be a bounded summary whose aggregation covers the full discrepancy set and SHALL state when entries are withheld by the bound; and an explicit request SHALL return the complete detail.
A discrepancy for an occurrence whose position cannot be read SHALL carry its document but no byte offsets, no line and column, and no found source text.
For a refused reference occurrence, the system SHALL also persist the persisted symbols it may denote: every duplicate of its descriptor when it was recorded duplicate-ambiguous, and otherwise the one persisted symbol the occurrence names, if there is one.

Serves: an-unreadable-position-is-not-silent

#### Scenario: Discrepancy detail persisted and retrievable

- **GIVEN** a build that produces at least one non-aligned occurrence
- **WHEN** the build completes
- **THEN** the occurrence's location, outcome kind, expected symbol name, and found source text are retrievable

#### Scenario: A duplicate-ambiguous reference records every duplicate

- **GIVEN** a reference recorded duplicate-ambiguous between three definitions that share one descriptor
- **WHEN** the build completes
- **THEN** its discrepancy records all three definitions as the symbols it may denote

#### Scenario: A text-mismatch reference records the symbol it names

- **GIVEN** a reference occurrence of a persisted symbol, refused because the source text at its position is not the symbol's name
- **WHEN** the build completes
- **THEN** its discrepancy records that symbol as the one it may denote

#### Scenario: A refused occurrence of no persisted symbol records none

- **GIVEN** a refused reference occurrence whose symbol is not persisted
- **WHEN** the build completes
- **THEN** its discrepancy records no symbol it may denote

#### Scenario: Truncation is typed and the summary covers the full set

- **GIVEN** more persisted discrepancies than the bounded listing displays
- **WHEN** the default listing is requested
- **THEN** the listing states that it is truncated and its aggregate summary reflects every persisted discrepancy, not only the displayed entries

#### Scenario: Explicit request returns everything

- **GIVEN** more persisted discrepancies than the bounded listing displays
- **WHEN** the complete detail is explicitly requested
- **THEN** every persisted discrepancy is returned

#### Scenario: Discrepancies are superseded per build

- **GIVEN** discrepancies persisted by a prior build
- **WHEN** a new build completes
- **THEN** only the new build's discrepancies are retrievable

#### Scenario: An unreadable reference is a discrepancy without a location

- **GIVEN** a reference occurrence of a persisted symbol that carries no readable position in any encoding
- **WHEN** the build completes
- **THEN** its discrepancy has the unreadable-position outcome, its document, the symbol's name as its expected name, no byte offsets or line and column, and no found source text, and records that symbol as the one it may denote

### Requirement: Per-symbol tier content

> Previously: a declaration that binds a value had no distinct body, so its signature tier was the whole declaration, value included.

The system SHALL persist, for every in-workspace symbol whose definition span is persisted, content at three fixed tiers over the symbol's own source: a signature tier — the declaration form without its body — an interface tier — the signature together with the symbol's own documentation — and a body tier — the definition span's source text.
The signature and interface tiers are derived from the source; the body tier is the source, verbatim.
A symbol carrying no documentation SHALL have an interface tier equal to its signature tier, and a declaration with no distinct body SHALL have a signature tier equal to its full declaration.
The value a declaration binds SHALL count as its body: the signature tier of a Rust `const` or `static` item, and of a Python module-level or class-level variable, SHALL end before its value, and SHALL hold its name and, when one is written, its type or annotation.
A module defined by a document rather than an in-document declaration carries no declaration form in source, so its signature tier SHALL be its qualified name.
Tier content SHALL be taken from the sources as they were when the build ran, SHALL be persisted with the build, and SHALL be wholly superseded by each subsequent build.

Serves: a-declaration-reads-as-written

#### Scenario: Documented Rust function tiers

- **GIVEN** an indexed Rust function carrying a doc comment and a body
- **WHEN** its tier content is retrieved
- **THEN** the signature tier is the function's declaration without its body, and the interface tier carries both the doc comment and the signature and not the body

#### Scenario: The body tier is the definition span verbatim

- **GIVEN** an indexed symbol whose definition span is persisted
- **WHEN** its body tier is retrieved
- **THEN** it is the source text of that span, unaltered

#### Scenario: Undocumented symbol falls back to signature

- **GIVEN** an indexed symbol with no documentation of its own
- **WHEN** its interface tier is retrieved
- **THEN** it equals the symbol's signature tier

#### Scenario: Python function tiers carry the docstring

- **GIVEN** an indexed Python function with a docstring
- **WHEN** its tier content is retrieved
- **THEN** the signature tier is the function's header, and the interface tier carries the header together with the docstring

#### Scenario: Rust module interface carries its module documentation

- **GIVEN** an indexed Rust module whose document opens with inner doc comments
- **WHEN** the module's interface tier is retrieved
- **THEN** it carries the module documentation

#### Scenario: Python module interface carries its module docstring

- **GIVEN** an indexed Python module whose document opens with a module docstring
- **WHEN** the module's interface tier is retrieved
- **THEN** it carries the module docstring

#### Scenario: Declaration without a distinct body

- **GIVEN** an indexed Rust struct field `pub hidden: bool` with no attributes
- **WHEN** its signature tier is retrieved
- **THEN** it equals the full declaration

#### Scenario: A Rust constant's signature ends before its value

- **GIVEN** an indexed Rust item `pub const LIMIT: u8 = 10;`
- **WHEN** its signature tier and body tier are retrieved
- **THEN** the signature tier is `pub const LIMIT: u8`, and the body tier is the whole item

#### Scenario: A Python variable's signature ends before its value

- **GIVEN** an indexed Python module-level variable `TIMEOUT: float = 5.0` and an indexed Python class-level variable `retries = 3`
- **WHEN** their signature tiers are retrieved, once for each Python backend
- **THEN** the signature tiers are `TIMEOUT: float` and `retries`
