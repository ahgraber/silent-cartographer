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

## Decisions

### Decision: One position reader, typed encoding first

**Chosen:** a single function reads an occurrence's position: the typed choice when it is a variant the crate defines, otherwise the legacy field when it has three or four elements, otherwise none.
The same function, applied to the enclosing-range pair, reads enclosing ranges.
An unrecognized typed variant falls through to the legacy field.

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

**Alternatives considered:**

- Replace the container's edge with the member's: narrows `impact` silently and drops `importers` edges.

### Decision: Impact seeds for a change inside a member depend on the member kind

**Chosen:** a change inside a member seeds the member.
A change inside a Rust field's or enum variant's attributes also seeds each enclosing declaration up to and including the first that is not a field or variant.
A change inside a Python class-level variable also seeds its class.
A Python module-level variable's change seeds only the variable, because its module is a whole-file span, which seed selection already excludes.
The attribute extent is found from the change's pre-change text by the syntax function that finds the span start, so the store gains no column.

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
Two rules treat kind `type` specially: matching an `impl` block to its type by name (`src/graph/mod.rs`) and resolving `Self` (`src/graph/join.rs`); neither applies to a variant, and a variant that shares a struct's name can no longer take the struct's `impl` match.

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

### Decision: Store and surface versions

**Chosen:** bump `SCHEMA_VERSION` from 21 to 22, because stored spans, edges, passages, and discrepancy outcomes change meaning and a store built by the previous binary must be rebuilt.
Bump `SURFACE_VERSION` only if the surface manifest snapshot changes; the new outcome value appears in existing accounting and discrepancy fields.
`RANK_VERSION` is unchanged: the ranking computation does not change, only the edges it reads.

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
- **Same-name assignments in two branches**: become two definitions of one descriptor, handled by the existing duplicate rules.
- **Search ranking shifts for attributed items**: a Rust item's search passage now holds its attributes, as a Python item's already holds its decorators; in a three-symbol test fixture, `#[test]` changed which symbols are each other's nearest neighbors.
  Attributes such as `#[test]` and `#[derive(...)]` are meaningful search content; the affected tests are listed for the user's approval before they change.
- **`impact` answers shrink for some Rust edits**: a change on a line of a field or variant other than its attributes seeds the member instead of its struct or enum, so a doc-comment edit inside a struct-like variant reports the variant's dependents, not the enum's.
- **`impact` answers grow for Python class-level variables**: a one-line class attribute edit in flask reports a median of 518 dependents against 2 today, because `Flask` is used almost everywhere.
- **Python constructor calls by position**: a class-level variable's dependents do not include `Cls(1)`, which names only the class; the class seed covers them.
- **Metadata in later languages**: Go struct tags follow the type on the field's line, so an attribute-overlap rule for Go would seed the struct on nearly every tagged-field edit; Go's rule is decided when Go is added.
- **Machine consumers of `kind` and locations**: `kind` gains the values `enum_member` and `variable` and stops labeling fields and Python variables `constant`; every symbol location gains the name's position, and a span now starts at the first attribute or decorator.
  The MCP package does not enumerate kinds; the surface manifest snapshot decides whether `SURFACE_VERSION` moves.
- **Search passages change for members and constants**: a passage carries the symbol's kind and signature, so module-level variables and Rust constants embed differently after the rebuild.
- **Fixture regeneration**: a ty-scip release that changes how it writes both encodings fails the conformance agreement check when its fixture is regenerated.

## Rationale Moved From Specs

- code-graph, "A declaration the syntax tree cannot see takes its extent from the indexer": a definition whose span the backend supplied has signature, interface, and body tiers equal to the span's source text because no declaration form is distinguishable within it.
