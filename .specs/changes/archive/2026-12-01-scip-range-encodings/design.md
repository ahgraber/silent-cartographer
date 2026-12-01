# Design: scip-range-encodings

## Context

- c10r reads SCIP through one translation module, `src/semantic/scip.rs`, shared by every backend.
  `read_range` accepts only the legacy `range` field and drops an occurrence whose field is empty or malformed, without a count.
- The pinned `scip` crate (0.10.0) already defines `typed_range` and `typed_enclosing_range`, and marks both choices `#[non_exhaustive]`.
  No crate upgrade is needed.
- Indexer survey (`._scratch/research/scip-range-encodings/declaration-extent-research.md`): scip-go 0.2.8 and later writes only the typed encoding; scip-java, scip-kotlinc, and ty-scip write it; rust-analyzer, scip-python, scip-typescript, scip-dotnet, scip-clang, and scip-ruby write only `range`.
  ty-scip writes both on every occurrence, and they agree on every occurrence in the dogfood repositories.
- Indexers disagree on what an enclosing range covers, and no indexer gives references the parent expression the schema asks for; rust-analyzer gives a reference the referenced symbol's definition body.
- Declaration spans come from the syntax tree (`src/graph/syntax.rs`: declaration kinds per language, name span, full span).
  A persisted definition with no matching declaration is stored with its name as its span.
- Search contribution, corpus containers, and clone keys all follow one predicate (`corpus::row_contributes` and the `contributing` set in `src/graph/mod.rs`).
  Query-time clone comparison (`src/query/clones.rs`) re-evaluates that predicate over stored rows.
- A build runs the backend before it opens the store, so an analysis failure leaves the store unchanged (`src/commands.rs`, `run_build`).
- The member decisions were simulated over five dogfood repositories before sign-off (`._scratch/research/scip-range-encodings/member-span-simulation.md`).
- `impact` maps each changed line range to the stored declarations whose spans it overlaps, keeps those minimal under containment, and drops every declaration whose span covers the whole pre-change file (`src/query/impact.rs`); a pure insertion is mapped to the first column of the line it follows.
  The store records a header end for every declaration and returns it with each overlapping symbol (`src/graph/store.rs`).
  scip-python and ty-scip record Python parameters as stored symbols with name-only spans; rust-analyzer does not.

## Decisions

### Decision: One position reader, typed encoding first

**Chosen:** a single function reads an occurrence's position: the typed choice when it is a variant the crate defines, otherwise the legacy field when it has three or four elements, otherwise none.
The same function, applied to the enclosing-range pair, reads enclosing ranges.
An unrecognized typed variant falls through to the legacy field.
A position with a negative coordinate is unreadable in either encoding.

**Rationale:** the schema tells consumers to prefer the typed form and fall back to the legacy form, and scip's own Go library does the same (`SourceRange()`).
One reader keeps every backend on the same rule.

**Alternatives considered:**

- Read the typed form only when the legacy form is absent: inverts the schema's precedence.
- Treat an unrecognized typed variant as unreadable even when a legacy position exists: discards a position the index provides.

### Decision: Unreadable occurrences travel to the join as a refusal outcome

**Chosen:** translation keeps each occurrence of a global symbol that has no readable position, with its document, symbol, and role, in a separate list on the extracted index.
The join records each one as a discrepancy with outcome `unreadable_position`, its document, the descriptor's terminal name as its expected name, no byte offsets or line and column, and no found text, and counts it in the join accounting.
The human `status` report adds the outcome to its fixed list of refusal counts (`src/commands.rs`), and the unconfirmed-use rendering states that the position is unknown.
A reference among them records the persisted symbol it names, so it appears in that symbol's `references` answer as an unconfirmed use with an unknown position.
An unreadable occurrence of a document-local symbol is dropped, because local occurrences never enter the join.

**Rationale:** reuses the discrepancy table, the accounting, `status --discrepancies`, and the unconfirmed-use group, with no new reporting path.

**Alternatives considered:**

- A separate count in the build summary: no inspectable detail, and inconsistent with other occurrences the join cannot place.
- Fail the build on any unreadable occurrence: one malformed occurrence would block an otherwise good index.

### Decision: An index with no readable position fails in translation

**Chosen:** when the translated index holds at least one occurrence and every occurrence is unreadable, translation returns a typed analysis error naming the analyzer, its version, and the unreadable position encoding.
The error is raised before the store is opened, so the store is unchanged, and it maps to the exit code of other analysis failures.

**Rationale:** the whole-index case is the schema mismatch the story targets; a per-occurrence count alone would let it pass as a successful build.
Raising the error in translation keeps the check backend-neutral.
Offering a structural index after this failure is `retained-utility`'s concern.

**Alternatives considered:**

- A warning with a successful build: a hook-driven or headless build would not show it.

### Decision: Typed-encoding evidence comes from the committed ty-scip fixtures

**Chosen:** tests derive a typed-only index at test time by clearing the legacy `range` of every occurrence in a committed ty-scip fixture, and compare the resulting store with the store built from the original fixture.
A test builds an unrecognized typed variant by adding an unknown length-delimited field to an occurrence through the protobuf unknown-field API.

**Rationale:** no indexer that c10r runs writes typed-only output; the ty-scip fixtures already carry both encodings, so a derived copy is a faithful typed-only index without a new committed binary.

**Alternatives considered:**

- Commit a scip-go index: adds a language c10r does not support to the fixtures.

### Decision: The conformance suite checks encoding agreement

**Chosen:** the backend conformance suite reads the raw SCIP index of each adapter's conformance project and checks, for every occurrence carrying both encodings, that they denote the same position; a difference is a named conformance failure.

**Rationale:** the schema requires producers that write both to keep them equivalent; checking at conformance time catches a disagreeing indexer when its fixture is regenerated, without runtime cost.

### Decision: Members are declaration kinds

**Chosen:** Rust gains `field_declaration` (named fields) and `enum_variant`; Python gains assignment statements whose target is a single identifier, at module or class scope.
Python scope is found by walking outward from the statement: a module body or a class body ends the walk with a match, a function or lambda ends it with no match, and every other block (`if`, `try`, `with`, `for`, `while`, `match`, and any compound statement added later) is transparent.
Annotated assignments and bare annotations qualify; tuple, list, attribute, and subscript targets and chained assignments do not.
The full span is the field or variant node, or the Python expression statement.

**Rationale:** these are the shapes developers and their tools treat as fields and variables.
Each exclusion keeps today's behavior where including the shape would need a new rule with no user gain:

- A multiple-target assignment defines several symbols with one source text; a whole-statement span would duplicate search passages and leave no owner for a reference in the value.
- A Rust tuple-struct field has no name in source, so there is nothing to align the indexer's definition to; today it is stored with no span, and its struct already shows it and already carries the edges its type produces.
- Parameters and locals would take references away from their function.
- Nested blocks at module or class scope are included because Python scoping puts them there; the simulation skipped them (3 in flask, 12 in httpx2, 15 in Faker).

**Alternatives considered:**

- Include only direct children of the module or class body, as the simulation did: those variables would behave differently from their neighbors in a way an agent cannot predict.

### Decision: Spans start at the first attribute or decorator

**Chosen:** a Rust declaration's full span starts at the first `attribute_item` of the contiguous run of attribute items and comments directly before it; a comment before the first attribute item stays outside, and a comment between attribute items, or between the last attribute and the item, is inside.
Python already starts at the first decorator through `decorated_definition`.
One function computes this start, and both the full span and the signature tier use it; today the signature tier's own walk (`rust_attribute_extended_start`) stops at the first comment.
The interface tier starts at the earlier of the doc-comment run and the span start, so it carries both the attributes and the documentation.

**Rationale:** decided with the user (2026-10-22): every language's tooling and every SCIP indexer that writes definition ranges treat attributes, decorators, and annotations as part of the declaration; leading documentation is outside the declaration in the compilers of Rust, Go, C#, TypeScript, and Java (`declaration-extent-research.md`).

**Alternatives considered:**

- Include leading doc comments: rejected by the user, because the interface tier already carries documentation for search and retrieval.

### Decision: References inside attributes and decorators belong to the declaration they apply to

**Chosen:** the enclosing-declaration chain for an offset inside a Rust attribute item, or inside a Python decorator, starts with the declaration the attribute or decorator applies to.
The additive edge rule then also records the edge of the next enclosing declaration outward.

**Rationale:** decided with the user (2026-10-23): a decorator changes the behavior of the function it wraps, so `impact` on a decorator should reach the decorated functions and their callers; the span already contains the decorator, and the baseline attributes a reference to the nearest declaration that encloses it.

**Alternatives considered:**

- Keep attributing to the surrounding scope, following Python's evaluation scope for decorator expressions: `impact` on a decorator would miss the decorated functions' callers.

### Decision: Indexer-supplied extent for declarations the syntax tree cannot see

**Chosen:** translation keeps each definition occurrence's enclosing range (typed form first).
For an in-workspace function, method, or type with no syntax declaration at its name, the build uses that range as the definition span when all of these hold: the range contains the occurrence's range; no other persisted definition in the document has the same range; and the leading comments at the range's start, found with the syntax tree, are skipped.
Tier text is the span text for all three tiers, because no declaration form is distinguishable inside a macro invocation.
Any other kind keeps its name span: ty-scip supplies enclosing ranges for Python instance attributes (`self.argv = ...`), which have no syntax declaration, and using them would give the same code different spans under ty-scip and scip-python.
In the supported languages, only Rust macros produce a function, method, or type without a syntax declaration.
Attribution treats such a span as a declaration narrower than any syntax declaration that contains it, and the additive edge rule applies.

**Rationale:** decided with the user (2026-10-22, gates refined 2026-10-23 from the simulation): rust-analyzer reports the extent of macro-generated functions that the syntax tree sees only as macro invocations (706 test functions in ripgrep).
The containment gate rejects ranges that break the schema's rule, which several indexers do.
The shared-range gate rejects ranges that name no single declaration: one fd `owner_tests!` invocation generates 70 tests, and rust-analyzer gives each the whole invocation.

**Alternatives considered:**

- Use the indexer's range wherever it is present: spans would depend on the indexer for the same language, which the contract floor rules out.
- Replace the syntax-tree encloser's edge for references inside such a span: the simulation lost 182 `imports` edges in ripgrep.

### Decision: Members other than module-level variables do not contribute

**Chosen:** the join marks each symbol aligned to a field, a variant, or a class-scope variable as non-contributing; the build excludes those symbols from the `contributing` set and from the corpus sources, so containers, passages, and clone keys follow without further change.
Query-time clone comparison takes contribution from the build's verdict, a symbol that has a corpus passage, in place of re-evaluating the content predicate over stored rows.

**Rationale:** the simulation showed this keeps every Rust passage and clone key byte-identical; the query-time change keeps fingerprints computed at query time equal to those computed at build time.

**Alternatives considered:**

- Persist a contribution column: duplicates what the corpus already records.

### Decision: Duplicate detection disregards attributes and decorators

**Chosen:** the spelled-token sequence that clone keys and shared-fragment fingerprints read drops every token of a Rust attribute item and a Python decorator, the way it already drops comments and docstrings.
A definition whose span the indexer supplied gets no clone keys and no fingerprints, and still contributes its search passage.
The build and the query-time comparison use the same token rule.

**Rationale:** decided with the user (2026-10-23): duplicate detection finds copied logic, and a copy that differs only in `#[inline]`, a `#[cfg]`, or a decorator is still a copy.
With attributes in spans, the simulation lost Rust duplicate groups that differed only in an attribute (ripgrep: 4 by the formatting key, 24 by the substitution key).
Macro-generated test functions are rows of a macro table: ripgrep's one-line `toregex!(name, r"...", r"...")` tests formed 85 new substitution groups that are not copied code.

**Alternatives considered:**

- Keep attributes and decorators in the key, as Python does today: loses the attribute-only Rust copies.
- Disregard Rust attributes only: keeps both languages' answers unchanged, with a rule that differs between languages.

### Decision: Additive edges for references inside members, attributes, decorators, and indexer-supplied spans

**Chosen:** when a reference is attributed to a member, to a declaration through its attributes or decorators, or to a definition with an indexer-supplied span, the edge pass also resolves the enclosing chain without that declaration (and without member kinds) and records the resulting declaration's edge: `uses` from a declaration, or `imports` from the module.
The occurrence's attribution stays on the narrower declaration.

**Rationale:** decided with the user (2026-10-23): a member's type or value is part of its container's definition text, and an `impact` answer that silently drops containing types reads as complete.
The simulation confirmed that every edge recorded today is still recorded.
Because the chain is resolved without member kinds, a reference inside a field of a Rust struct-like enum variant gives the additional edge to the enum and gives the variant no edge.
The requirement first gave the variant a `uses` edge for a type named in its fields; that guarantee is given up (decided with the user, 2026-11-30).

**Alternatives considered:**

- Replace the container's edge with the member's: narrows `impact` silently and drops `importers` edges.

### Decision: Impact seeds for a change inside a member depend on the member kind

**Chosen:** a change inside a member seeds the member.
A change inside a Rust field's or enum variant's attributes also seeds each enclosing declaration up to and including the first that is not a field or variant.
A change inside a Python class-level variable also seeds its class.
A Python module-level variable's change seeds only the variable, because a document's own module is never a seed.
The attribute extent is found from the change's pre-change text by the syntax function that finds the span start, so the store gains no column.
An inserted line is a change inside the attributes when it is one of the member's attributes after the change, so adding an attribute line seeds what editing one seeds (decided with the user, 2026-11-25).

**Rationale:** decided with the user (2026-10-23) from a measurement over fd, ripgrep, flask, httpx2, and Faker with both Python backends: about 450 edits to sampled members, and 30 commits that changed a member together with other code (`._scratch/research/scip-range-encodings/seed-rule-measurement.md`).
A Rust field's or variant's readers name it, so its dependents hold the code its type change can break.
In ripgrep, every edit where this rule reported less than today was a doc comment inside a struct-like variant, or a private field whose uses were all in its own methods, which the answer contains.
A Python class-level variable is read through `self`, often from a base-class method that the backends resolve to the base class's attribute: flask's `App.make_config` reads `self.default_config` as `App.default_config`.
Seeding the variable alone reported 1 to 4 dependents where its class has 507 to 622, so its class is seeded too.
On the commits, the Rust rule found 0.667 of the co-changed symbols against 0.637 today.

**Alternatives considered:**

- Always seed the container chain: Rust recall 0.772, at 2.2 times the answer size, and a median of 1,008 dependents for an edit on a ripgrep member's name line, against 46.
- Seed the member only: misses the struct's users on every fd attribute edit.
- Also seed the container when the change misses the line of the member's name, which keeps every seed chosen today: the answer then depends on line wrapping, and it equaled the chosen Rust rule on all 30 commits.
- Store the end of each member's attributes: one offset cannot describe metadata after the type, as Go struct tags are, and the pre-change text is already read for seeding.

### Decision: Seeds follow the touched header

**Chosen:** for each changed range that removes or replaces lines, `src/query/impact.rs` takes the candidates whose definition span overlaps the range, as today, and then:

1. A candidate's header is touched when the range intersects the span start to the header end; a row with no header end, such as a document's own module, is never header-touched.
2. A candidate that lies inside another candidate's touched header is dropped.
   This removes a Python parameter when its function's signature changed.
3. A remaining candidate is kept when its header is touched, or when it is minimal under containment among the remaining candidates.
4. The member chain from the decision above applies to the kept members.
   A range that only inserts lines is resolved by the next decision instead.
5. The document's own module is dropped.
   It is the only row with a definition span and no header end, under code-graph's "Recorded declarations carry their header end", so the test reads the missing header end and not the span.
   This replaces the filter that drops every declaration whose span covers the whole file.
   That filter also drops a declaration that is the only content of its file, so an edit to it returns an `exact` answer with no seeds.
   This change makes that case more frequent, because a span now starts at the first attribute or decorator, which can be the first byte of the file.

The rule reads only the span and the header end, which code-graph's "Recorded declarations carry their header end" requires for every stored declaration; it names no kind and no backend.
A struct-like enum variant's header ends before its field list, under the same requirement, so a change to the variant's field keeps the field as a seed.
Python parameters stay stored symbols (decided with the user, 2026-11-24), so this rule, and not a change to what is stored, removes them from the seeds.

**Rationale:** decided with the user (2026-11-23) from the assessment `._scratch/research/scip-range-encodings/signature-seeding.md`.
The existing rule keeps the narrowest overlapping declaration, which is correct for a body edit and wrong when the narrower symbol sits on the declaration's own line: a Python `def` line seeds its parameters, and a one-line Rust type seeds its fields.
The rule for body edits is unchanged, because a body line is in no header, so the original reason for minimality (a body edit does not seed its type or module) still holds.
`get --at path:line` already resolves a header line to the declaration and not to a parameter.
The replay on this change's member spans (`signature-replay.md`, 2026-11-24, scip-python 0.6.6, ty-scip 0.1.0, rust-analyzer 1.95.0) changed these answers and no others:

- Python, the same under both backends: every signature edit (an added parameter, a default, a return annotation, a decorated or nested `def` line, a parameter line of a multi-line list) seeds the function instead of its parameters, and positional callers that were missing appear at distance 1; a deleted class seeds the class and its methods.
- Rust: a one-line `struct`, `enum`, or struct-like variant edit and a deleted `struct`, `enum`, or `trait` also seed the type or variant.
- Body edits, member edits, straddling hunks, and comment-only edits seed what they seed today.

The module rule in step 5 changes one more answer, decided with the user (2026-11-24): an edit to a declaration that is the only content of its file seeds that declaration, for a header edit and for a body edit.

**Alternatives considered:**

- Keep parameters as seeds beside their function: the seed list for one signature edit names every parameter, and a deleted class lists every parameter of every method.
- Stop storing Python parameters: fixes only the Python signature case, loses `trace --relation references` on a parameter and the keyword-argument link, and changes stored identities.
- Never seed a symbol of a parameter kind: the store does not distinguish a parameter from other `other` symbols, and the rule would name a kind only some backends emit.
- Drop only the symbols inside a touched header and keep today's minimality: a deleted type still seeds only its members.
- Parse the pre-change text at query time: repeats work the build stores as the header end.
- Keep the filter that drops every span covering the whole file: a declaration that is the only content of its file stays unseeded, and its callers are missing from an `exact` answer.

### Decision: An insertion seeds the declaration that contains it after the change

**Chosen:** for a range that only inserts lines, `impact` parses the file's post-change content with the syntax tree and finds the innermost declaration whose span contains the inserted text's first and last non-blank bytes.
A declaration that lies wholly inside the inserted text is new and has no stored row, so the next enclosing declaration is used.
The declaration's part outside the inserted text is mapped back to pre-change offsets: a byte before the insertion point keeps its offset, a byte after it moves back by the inserted length, and the whitespace that borders the insertion point is skipped.
The seed is the innermost stored declaration whose span contains that pre-change part, unless it is the document's own module.
The member chain of the member decision applies; an inserted line that is one of a member's attributes after the change counts as a change inside them.

The command boundary reads the post-change content with the pre-change content: the working tree for the working-tree mode, the index for the staged mode, and the range's end revision for a revision range.
The patch parser keeps each hunk's post-change start line and line count, so that the inserted lines are found when a file has several hunks.
A post-change offset is mapped back across every hunk of the file, not only across the insertion being resolved: an offset after a hunk moves by what the earlier hunks added or removed, and an offset inside a hunk's changed text maps to the edge of that hunk's pre-change region.
With one hunk this is the mapping described above.
An insertion in a file whose post-change content cannot be read, or whose post-change syntax tree has an error node that overlaps the inserted text, is reported as an unmappable region, as a file whose pre-change content cannot be read is today.

**Rationale:** decided with the user (2026-11-25) after a replay of 32 insertion cases in both languages on all three backends (`signature-replay.md`, section "Seeding an insertion from the post-change text").
A unified diff states only the line an insertion follows, so a rule that reads pre-change positions cannot tell a decorator added above a function from an import added above it: both follow the same line.
The post-change text shows which declaration the inserted lines are part of.
Every answer of the replay matched the seed written down before the run, and scip-python and ty-scip gave the same seeds.
Against the end-of-line anchor below, it changes these answers:

- A statement appended to a Python method body seeds the method; a Rust statement after a nested function's closing brace seeds the outer function; both seed nothing under the anchor.
- A decorator or attribute line added above an existing one seeds its declaration: a Python method instead of its class, and a Python or Rust top-level function, a Rust `impl` method, and a Rust field with its struct instead of nothing.
- An attribute line added above a declaration that starts on line 1 seeds that declaration, and an import added above it seeds nothing.

It matches the anchor on the other 20 cases: first body lines, lines added inside a signature or a multi-line member, new members, new top-level declarations, and an import above line 1.
The cost is one more syntax-tree parse per changed file that has an insertion, and one more content read; neither is measured yet.

**Alternatives considered:**

- The end of the line the insertion follows, keeping the first-column position when the innermost declaration around that column ends on that line: decided on 2026-11-23 and replaced by this decision, because the replay showed the nine gaps listed above.
- The first column of the line the insertion follows, as today: an insertion as the first line of a Python method body seeds the class, and of a Rust `impl` method seeds nothing.
- The first non-blank byte of the line: an insertion after a field, variant, class-level variable, trait item, or parameter line seeds nothing.
- Fall back to the end-of-line anchor when the post-change content cannot be read or parsed: keeps a second rule whose answers differ from the first, and a file in the middle of an edit often has a syntax error.

### Decision: A symbol's location carries its span and its name's position

**Chosen:** a symbol's location keeps the whole definition span as its byte offsets and line and column, and gains the position of the symbol's name, taken from its definition occurrence, which the store already holds.
The human `path:line:column` names the name's position; `--position byte` still names the span.

**Rationale:** decided with the user (2026-11-11) after running every query command on today's store and the prototype store (`._scratch/research/scip-range-encodings/surface-walk.md`).
With spans starting at attributes, every location moved up: fd's `Opts` from `src/cli.rs:32:1` to the `#[derive(Parser)]` line 11 lines above, and each test function to its `#[test]` line.
LSP separates the same two positions as `range` and `selectionRange`.
Keeping the span in the location keeps the line range that agents read to fetch a whole symbol.

**Alternatives considered:**

- The name's range only: no answer would report a symbol's line range.
- A region from the name to the end of the span: its start and end would mean different things, and it would cut off the attributes the body includes.
- The span's start only, as the prototype did: every location lands on an attribute line.

### Decision: The signature of a value-binding declaration ends before its value

**Chosen:** the signature tier of a Rust `const` or `static` item and of a Python module-level or class-level variable holds its name and its written type or annotation, and ends before the value; the value is part of the body tier.

**Rationale:** decided with the user (2026-11-11): the signature tier is for reading what a symbol is without its body, and for these declarations the value is the body.
Today a Rust constant's signature is its whole value (19 constants in fd and 78 in ripgrep carry a value in their signature; 4 and 31 of them span several lines), and this change would give Python variables the same shape: flask's `default_config` signature was 33 lines.
A leaf symbol's search passage takes its content from the body tier (`src/graph/corpus.rs`), so a module-level variable's value stays searchable.
The header end of these declarations stays at the end of the definition span, because code-graph's "Recorded declarations carry their header end" gives a constant a header equal to its whole span; only the signature tier ends before the value.

**Alternatives considered:**

- The first line of the statement: depends on formatting, and cuts expressions such as `default_config = ImmutableDict(` in half.
- The whole statement: a module or class of settings reads as every value in full.

### Decision: Member kinds come from the syntax tree

**Chosen:** a Rust field has kind `field`, a Rust enum variant `enum_member`, and a Python module-level or class-level variable `variable`; Rust `const` and `static` items keep `constant`.
The kind is set from the syntax node that declares the member, under every backend.

**Rationale:** decided with the user (2026-11-11).
Today the kind comes from the SCIP descriptor suffix (`src/semantic/scip.rs`), which labels every term `constant` and every variant `type`.
The backends do not agree on a kind of their own: rust-analyzer records `Field` and `EnumMember`, ty-scip records `Field` and `Variable`, and scip-python records no kind, so only the syntax tree gives one answer per language.
The names follow LSP's symbol kinds, so C#, Go, and JS/TS map onto them: C# enum members and TS enum members are `enum_member`, Go package-level `var` is `variable`, and a declaration is `constant` when its language marks it constant with a keyword.
A `property` kind for C# properties and accessors belongs to the change that adds C#.
Two rules treat kind `type` specially: matching an `impl` block to its type (`src/graph/mod.rs`) and resolving `Self` (`src/graph/join.rs`); neither applies to a variant, and a variant that shares a struct's name cannot take the struct's `impl` match.

**Alternatives considered:**

- Take the backend's kind where it records one: the same Python code would carry different kinds under the two Python backends.
- Keep today's labels: a field reads as a constant in every answer that names it.

### Decision: `similar` on a symbol without a passage is not comparable

**Chosen:** `similar` returns the `not_comparable` outcome, which `clones` already returns, when its subject contributes no passage to the corpus; the human rendering says the subject is not compared and that its container can be.

**Rationale:** decided with the user (2026-11-11).
Fields, enum members, and class-level variables contribute no passage, so `similar` on one of them compares nothing.
Today it returns `empty` with the wording used when a comparison ran and found nothing, so an agent reads it as "no similar code exists".
No added field names the container, because the `containers` relation answers that.

**Alternatives considered:**

- Change only the human wording: the machine answer stays `empty`.

### Decision: An `impl` block's type comes from the indexer

**Chosen:** the type that encloses the members of a Rust `impl` block is the symbol the indexer references at the name token of the block's self type, when that is exactly one workspace type or trait.
A self type the indexer resolves to anything else, and a self type with no name token such as `&T` or a tuple, names no type, and the members are enclosed by the declaration around the block.
When the indexer records no reference at the name token, the block resolves by name only if exactly one workspace type or trait has that name.

**Rationale:** decided with the user (2026-11-27).
The build matched an `impl` block to the first stored type whose name equaled the self type's source text.
On ripgrep that enclosed 69 workspace methods in types outside the workspace (26 in `anyhow::Error`), attached every `impl Error` to one of 21 workspace types named `Error`, and left every method of a generic `impl` with no enclosing type, because `GlobBuilder<'a>` is not a type name.
The trait name in the same header is already resolved through the indexer's reference, for override edges.
The name rule for an unrecorded reference keeps a block enclosed when the join refuses the header occurrence, and it refuses when the name is ambiguous.

Measured on rebuilt stores:

| Measure                                                    | fd before | fd after | ripgrep before | ripgrep after |
| ---------------------------------------------------------- | --------- | -------- | -------------- | ------------- |
| Workspace methods enclosed by a type outside the workspace | 0         | 0        | 69             | 0             |
| Workspace methods with no enclosing symbol                 | 11        | 1        | 354            | 48            |
| `contains` edges                                           | 459       | 469      | 3535           | 3846          |
| `uses` edges                                               | 4520      | 4524     | 29930          | 30066         |
| `imports` edges                                            | 509       | 506      | 1732           | 1669          |
| `overrides` edges                                          | 0         | 0        | 862            | 860           |

The methods that still have no enclosing symbol belong to `impl` blocks for types outside the workspace, primitives, and references.
The two `overrides` edges that ripgrep lost pointed from a method to itself: the methods of `impl Hasher for Hasher` in `globset::fnv` were enclosed by the trait `core::hash::Hasher`.
Join accounting is unchanged.

**Alternatives considered:**

- Prefer a same-named type in the same document or crate: still a guess, and wrong for a block that implements a workspace trait for a type outside the workspace.
- No name rule when the indexer records nothing: a block whose header occurrence the join refuses would lose its enclosure.

### Decision: A Python reference read before its name is bound means the earlier binding

**Chosen:** a Python reference to duplicates that lies in the decorators of a duplicate, or in an assignment that is a duplicate, is never attributed to that duplicate.
It is attributed to the nearest duplicate defined before it in the same file when both are statements of one block, with the locality `preceding_binding`, and is otherwise duplicate-ambiguous.
The check runs before every other locality rule.
Rust is unchanged, because a Rust item is visible throughout its module whatever the order of items.

**Rationale:** decided with the user (2026-11-27), after a trial in an isolated copy of the tree.
ty-scip does not say which duplicate such a reference names.
Before this change the declaration-scope rule refused these references, because the enclosing class or module held several duplicates.
Putting a decorator inside its declaration, and making an assignment a declaration, made the declaration that holds the reference the first one to hold a duplicate, so the rule selected it.
The `debug` in `@debug.setter` was attributed to the setter, and the right-hand `x` of `x = tuple(x)` to the new `x`.
Python binds a name when its statement ends, so both mean the binding before.
The same-block condition refuses a binding that may not have run: one inside an `if`, `for`, `while`, `with`, or `try` body relative to the other.

Measured on rebuilt ty-scip stores: `uses` edges from a symbol to itself went from 10 to 3 in flask, 15 to 2 in httpx2, and 16 to 10 in Faker, the counts before this change.
Of the 26 references concerned, 24 are attributed to the earlier binding and 2 are duplicate-ambiguous.
No other reference changed, and the scip-python and Rust stores are identical, because scip-python names the intended duplicate itself.

Known limit: in `x = lambda: x` Python reads `x` when the lambda is called, which is the new binding, and this rule attributes it to the earlier one.

**Alternatives considered:**

- Refuse these references: restores the behavior before this change, and loses the link from a setter to its getter.
- Reuse the `declaration_scope` locality: its meaning is a duplicate inside the declaration that encloses the reference, and the selected duplicate is outside it.
- Cover the header of a `def` or `class` (base classes, default values, annotations): no such reference exists in flask, httpx2, or Faker, and an annotation is read later under `from __future__ import annotations` and in Python 3.14, where the rule would be wrong.

### Decision: The attribution work bound is unchanged for indexer-supplied spans

**Chosen:** the clause "SHALL NOT grow with the number of definitions the build persists" of "Reference occurrences carry enclosing-declaration attribution" keeps its text, and the lookup of the indexer-supplied span that contains a reference stays a binary search over the supplied spans of the reference's own document.
The user decided this on 2026-11-29 and ruled the difference a missing-evidence finding, not a defect.

**Rationale:** the clause was added to replace a scan of every persisted definition for each reference.
The lookup does not scan: definitions in other documents add no work, and the work grows with the logarithm of the number of indexer-supplied definitions in one document.
A test now counts the comparisons on this path and shows that definitions in other documents do not change the count.

**Limit:** on its literal reading the clause is not met within one document that holds many indexer-supplied definitions.

### Decision: Store and surface versions

**Chosen:** bump `SCHEMA_VERSION` from 21 to 22, because stored spans, edges, passages, and discrepancy outcomes change meaning and a store built by the previous binary must be rebuilt.
Bump `SURFACE_VERSION` only if the surface manifest snapshot changes; the new outcome value appears in existing accounting and discrepancy fields.
`RANK_VERSION` is unchanged: the ranking computation does not change, only the edges it reads.
Bump `CORPUS_DEFINITION_VERSION` from 3 to 4 in `src/graph/corpus.rs`, because the symbols that contribute a passage change.

Outcome: the surface manifest snapshot did not change, so `SURFACE_VERSION` stays at 16.
The manifest records commands and flags; the added `name` object of a symbol location and the `not_comparable` outcome of `similar` are answer content, which the manifest does not record.
The MCP package passes answers through and models neither.

**Rationale:** rebuild is the migration for derived stores, under the existing replace-or-refuse contract.

## Architecture

```text
SCIP index
  │  read_position(typed, legacy)  ──────────────► unreadable list ──► join: unreadable_position discrepancy + count
  │  read_position(typed_enclosing, enclosing) ──► definition enclosing range
  ▼                                                (all unreadable → typed analysis error, store untouched)
extracted index ──► join ◄── syntax tree: declaration kinds (+ fields, variants, scope-level variables)
                     │        span = attributes/decorators .. end of declaration
                     ▼
              persisted symbols (spans, tiers, member flag)
                     │
        ┌────────────┼──────────────────────┐
        ▼            ▼                      ▼
  attribution   edges: member edge     corpus/clones: members excluded
  (nearest      + container edge       except module-level variables
   declaration)  (additive)
```

## Risks

- **`impact` answers grow for Python on central types**: the simulation shows new reach through class attributes and module objects such as `app = Flask(...)`; it is correct reach, and existing ranking and depth bounds keep answers bounded.
- **Indexers that break the containment rule**: the enclosing range is used only when it contains the occurrence's range, and only where the syntax tree has no declaration.
- **An indexer-supplied span that contains a syntax declaration**: attribution prefers the supplied span without checking that no syntax declaration lies inside it, so such a span would take that declaration's references.
  Measured on 2026-11-30 with builds of this change: no indexer-supplied span contains a syntax declaration in ripgrep (761 candidate spans) or fd (110); the only declarations inside one are constants written inside a test macro's arguments, which the syntax tree does not see.
- **Same-name assignments in two branches**: become two definitions of one descriptor, handled by the existing duplicate rules.
- **Search ranking shifts for attributed items**: a Rust item's search passage now holds its attributes, as a Python item's already holds its decorators; in a three-symbol test fixture, `#[test]` changed which symbols are each other's nearest neighbors.
  Attributes such as `#[test]` and `#[derive(...)]` are meaningful search content; the affected tests are listed for the user's approval before they change.
- **`impact` answers shrink for some Rust edits**: a change on a line of a field or variant other than its attributes seeds the member instead of its struct or enum, so a doc-comment edit inside a struct-like variant reports the variant's dependents, not the enum's.
- **`impact` answers grow for Python class-level variables**: a one-line class attribute edit in flask reports a median of 518 dependents against 2 today, because `Flask` is used almost everywhere.
- **A closure that reads a parameter**: when a signature edit seeds the function, code nested inside the function that reads one of its parameters is not reported as its own dependent; it lies inside the seed's span.
- **A file in the middle of an edit**: an insertion in a file whose post-change text has a syntax error around the inserted lines is reported unmappable, so a working-tree answer for such a file lists the region instead of a seed.
- **Query cost of insertions**: each changed file with an insertion is read and parsed once more.
  Measured on 2026-11-26 with a three-line change in each of six files, median of seven runs: ripgrep 0.863 s with insertions against 0.822 s with modifications only, and Faker 1.086 s against 1.082 s (`._scratch/research/scip-range-encodings/apply-verification.md`).
- **A new method in a Rust `impl` block**: it seeds nothing, because an `impl` block is not a stored declaration, while a new method in a Python class seeds the class; both follow from the rule, and whether a Rust `impl` member should seed the type it implements is its own question.
- **Edits inside a `macro_rules!` body**: a macro definition keeps its name as its span, so such an edit seeds nothing; queued as its own change.
- **Python constructor calls by position**: a class-level variable's dependents do not include `Cls(1)`, which names only the class; the class seed covers them.
- **Metadata in later languages**: Go struct tags follow the type on the field's line, so an attribute-overlap rule for Go would seed the struct on nearly every tagged-field edit; Go's rule is decided when Go is added.
- **Machine consumers of `kind` and locations**: `kind` gains the values `enum_member` and `variable` and stops labeling fields and Python variables `constant`; every symbol location gains the name's position, and a span now starts at the first attribute or decorator.
  The MCP package does not enumerate kinds; the surface manifest snapshot decides whether `SURFACE_VERSION` moves.
- **Search passages change for members and constants**: a passage carries the symbol's kind and signature, so module-level variables and Rust constants embed differently after the rebuild.
- **Fixture regeneration**: a ty-scip release that changes how it writes both encodings fails the conformance agreement check when its fixture is regenerated.

## Test Runs

Final run on 2026-11-27, on the uncommitted tree:

- `cargo test --no-fail-fast`: 1642 passed, 0 failed, 8 ignored.
- `cd mcp && uv run --frozen pytest`: 187 passed, 2 skipped.
- `cd evals && uv run --frozen pytest`: 355 passed, 2 skipped.
  The user ran this suite, because the sandbox of the implementing session blocks `uv` from extracting a dependency of the evals package.
- `cargo clippy --all-targets --all-features -- -D warnings` and every hook in `.pre-commit-config.yaml` on the changed files: pass.

Run on 2026-11-29, after the tests that close the gaps found by verification:

- `cargo test`: 1646 passed, 0 failed, 8 ignored.
- `cargo clippy --all-targets --all-features -- -D warnings` and every hook in `.pre-commit-config.yaml` on the changed files: pass.
- The MCP and evals suites were not rerun, because no file under `mcp/` or `evals/` changed and neither suite reads the Rust tests.

Each new test was run against a deliberately broken build and failed there.
No Rust test was added for the Python-only condition of the preceding-binding rule: with that condition removed in both places, a Rust syntax tree still cannot satisfy the rule, because it has no decorator wrapper node and its duplicated items are not assignment statements, so no Rust test can fail on it.

## Spec Changes

- **Change:** code-graph: reword the scenario "Shared fragments are found across attributed copies" so its two functions are not clones of each other and share a block in which one statement carries an attribute in one function only.
  **Source:** the requirement "Shared-fragment evidence persisted per build" and the scenario "A copy that differs only in an attribute or decorator is marked exact".
  **Rationale:** two functions that are identical apart from an attribute are an exact clone, which the other scenario covers, and an exact clone is not reported as a shared fragment; the guarantee to state is that an attribute inside a shared block does not split or hide the fragment.
  The scenario is Rust only, because a Python decorator applies to a nested definition, and a nested definition is outside the code its enclosing function contributes.
  **Approved by user:** 2026-11-27
- **Change:** code-graph: add the `impl` rule and six scenarios to the requirement "Enclosure is persisted".
  **Source:** the decision "An `impl` block's type comes from the indexer".
  **Rationale:** stated in that decision.
  **Approved by user:** 2026-11-27
- **Change:** code-graph: add the rule for a Python reference read before its name is bound, and seven scenarios, to the requirement "Occurrences of duplicated descriptors are never arbitrarily attributed".
  **Source:** the decision "A Python reference read before its name is bound means the earlier binding".
  **Rationale:** stated in that decision.
  **Approved by user:** 2026-11-27
- **Change:** code-graph: in the requirement "References inside members, attributes, decorators, and indexer-supplied spans keep their enclosing declaration's edge", the additional edge comes from the nearest enclosing declaration that is not itself a Rust field or enum variant; add the scenario "A field of a struct-like variant keeps its enum's edge".
  **Source:** the decision "Additive edges for references inside members, attributes, decorators, and indexer-supplied spans".
  **Rationale:** that decision resolves the chain without member kinds so that `impact` reaches the containing type; the earlier wording named the variant for a field of a struct-like variant.
  **Approved by user:** 2026-11-30

## Rationale Moved From Specs

- code-graph, "A declaration the syntax tree cannot see takes its extent from the indexer": a definition whose span the backend supplied has signature, interface, and body tiers equal to the span's source text because no declaration form is distinguishable within it.
