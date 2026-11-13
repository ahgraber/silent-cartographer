# Tasks: scip-range-encodings

## Position reading

- [ ] Add one position reader in `src/semantic/scip.rs` that takes an occurrence's typed range when it is a variant the crate defines, otherwise its legacy range of three or four elements, otherwise none; route every occurrence position read through it.
- [ ] Apply the same reader to the enclosing-range pair (`typed_enclosing_range`, then `enclosing_range`) and carry each definition occurrence's enclosing range on the extracted index.
- [ ] Carry each occurrence of a global symbol with no readable position (document, symbol, role) in a separate list on the extracted index; drop unreadable occurrences of document-local symbols.
- [ ] Test (`A typed-only index yields the same graph as one carrying both encodings`): for each committed ty-scip fixture, clear every legacy `range` at test time, ingest both indexes, and assert identical symbols, occurrences, edges, and spans.
- [ ] Test (`A legacy-only index is read as before`): ingest a committed rust-analyzer fixture and assert every well-formed legacy position is extracted.
- [ ] Test (`A multi-line typed position is read`): build an occurrence whose only position is a typed multi-line range and assert its extracted start and end lines.
- [ ] Test (`An unrecognized typed encoding falls back to the legacy encoding`): add an unknown length-delimited field to an occurrence that also carries a legacy range, through the protobuf unknown-field API, and assert extraction at the legacy position.

## Unreadable index refusal

- [ ] Return a typed analysis error from translation when the index holds at least one occurrence and every occurrence is unreadable; name the analyzer, its version, and the unreadable position encoding.
- [ ] Test (`An index whose positions are all unreadable is refused`): run a build over an index whose occurrences carry no position and assert the error names the analyzer and version.
- [ ] Test (`A refused build leaves the existing store unchanged`): build a store, then run a build over an all-unreadable index into it, and assert the store is byte-identical.
- [ ] Test (`Some unreadable occurrences do not refuse the build`): build from an index with one unreadable occurrence and assert success.
- [ ] Test (`An index with no occurrences is not refused for its encoding`): build from an index with no occurrences and assert no unreadable-encoding error.

## Conformance agreement check

- [ ] Add an encoding-agreement check to `src/semantic/conformance.rs` that reads each adapter's raw conformance index and reports every occurrence whose typed and legacy positions differ.
- [ ] Test (`Agreeing encodings pass`): run the check on the ty-scip conformance index and assert no disagreement.
- [ ] Test (`Disagreeing encodings fail the adapter`): alter one occurrence's typed range in a copy of that index and assert the adapter is reported non-conformant, naming the occurrence.
- [ ] Test (`An adapter with one encoding is not checked for agreement`): run the check on a rust-analyzer conformance index and assert it reports nothing to compare.

## Unreadable-position discrepancies

- [ ] Add the `unreadable_position` refusal outcome to the join: record each unreadable occurrence as a discrepancy with the descriptor's terminal name, no location, and no found text, and link a refused reference to the persisted symbol it names.
- [ ] Add the outcome to the join accounting so that the per-rule and refusal counts still sum to the occurrences processed.
- [ ] Test (`An unreadable occurrence is counted` and `Counts conserve the occurrence total`): build from an index with one unreadable occurrence and assert the count is one and the sum holds.
- [ ] Add `unreadable_position` to the human `status` report's list of refusal counts, and make the unconfirmed-use rendering of an unreadable-position use state that its position could not be read, without the word "here".
- [ ] Test (`An unreadable reference is a discrepancy without a location`): assert the discrepancy row's outcome, document, expected name, absent offsets, line and column, and found text, and its linked symbol.
- [ ] Test (`A use whose position could not be read is disclosed`): assert that symbol's `references` answer lists the use in its unconfirmed-use group with its document, the unreadable-position refusal kind, and typed-absent location and source text, and that the human rendering states that its position could not be read.
- [ ] Test (`The human status report names the unreadable count`).

## Declaration spans

- [ ] Add one function in `src/graph/syntax.rs` that finds a Rust declaration's start: the first `attribute_item` of the contiguous run of attribute items and comments directly before it, leaving out comments before the first attribute item; use it for the full span and for the signature tier in place of `rust_attribute_extended_start`, and start the interface tier at the earlier of the doc-comment run and that start.
- [ ] Test (`A doc comment between an attribute and its item is inside the span`).
- [ ] Test (`A Rust function's span starts at its attribute and leaves out its doc comment`): assert span start, body tier, and interface tier.
- [ ] Test (`A Rust type's span includes its derive attribute`).
- [ ] Test (`A Python decorated function's span starts at its first decorator`): include a comment before the first decorator.
- [ ] Test (`A declaration without attributes starts at its declaration form`).

## Members

- [ ] Add Rust `field_declaration` (named fields only) and `enum_variant` to the Rust declaration kinds, with their name spans and full spans.
- [ ] Add Python single-name assignment statements at module or class scope to the Python declaration kinds: walk outward from the statement, match at a module or class body, fail at a function or lambda, and pass through every other block; accept annotated assignments and bare annotations; reject tuple, list, attribute, and subscript targets and chained assignments.
- [ ] Mark each symbol aligned to a field, a variant, or a class-scope variable as a non-contributing member, and carry the mark from the join to the build.
- [ ] Test (`A Rust field's body is the whole field`).
- [ ] Test (`A Rust tuple variant's body is the whole variant`).
- [ ] Test (`A struct-like variant encloses its fields`): assert the field's container is the variant and the variant's container is the enum.
- [ ] Test (`A Python module-level variable's body is its statement`), once through each Python adapter.
- [ ] Test (`A Python class-level variable's body is its statement`), once through each Python adapter.
- [ ] Test (`An assignment in a module-level block is at module scope`), once through each Python adapter.
- [ ] Test (`An assignment in a module-level match case is at module scope`), once through each Python adapter.
- [ ] Test (`Parameters and locals keep their names as spans`), once through each Python adapter.
- [ ] Test (`A multiple-target assignment is not a declaration`), once through each Python adapter.

## Member kinds and value signatures

- [ ] Set the symbol kind of each member from its syntax node: `field` for a Rust field, `enum_member` for a Rust enum variant (a new kind), and `variable` for a Python module-level or class-level variable (a new kind); keep `constant` for Rust `const` and `static` items.
- [ ] Test (`Members carry their own kinds`), with the Python members once through each Python adapter.
- [ ] Test (`A Rust constant keeps its kind`).
- [ ] End the signature tier of a Rust `const` or `static` item and of a Python module-level or class-level variable before its value, keeping its name and written type or annotation.
- [ ] Test (`A Rust constant's signature ends before its value`).
- [ ] Test (`A Python variable's signature ends before its value`), once through each Python adapter.
- [ ] Test (`Declaration without a distinct body`) with a Rust field.

## Indexer-supplied extent

- [ ] For an in-workspace function, method, or type with no syntax declaration at its name, use its enclosing range as the definition span when the range contains the occurrence's range and no other persisted definition in the document has the same range; skip leading comment tokens at the range's start using the syntax tree; derive all three tiers from the span text; mark the symbol as having an indexer-supplied span.
- [ ] Treat an indexer-supplied span as a declaration narrower than any syntax declaration containing it when resolving attribution.
- [ ] Test (`A macro-generated test function gets its full span`): use a fixture with a macro that generates one test function per invocation.
- [ ] Test (`A macro-generated function's tiers are its span`).
- [ ] Test (`An instance attribute keeps its name span under every Python indexer`), through both Python adapters.
- [ ] Test (`A reference inside a macro-generated function is attributed to it`).
- [ ] Test (`An enclosing range that does not contain its occurrence is ignored`).
- [ ] Test (`A range shared by several definitions is ignored`): use a macro invocation that generates several functions.
- [ ] Test (`The syntax tree's declaration wins over the backend's range`).
- [ ] Test (`A leading doc comment is left out of a backend range`).
- [ ] Test (`A backend that supplies no enclosing range leaves the name span`).
- [ ] Regenerate the Rust fixtures that the new tests need through the adapter's fixture path, and commit them.

## Attribution

- [ ] Start the enclosing-declaration chain of an offset inside a Rust attribute item, or inside a Python decorator, with the declaration the attribute or decorator applies to.
- [ ] Test (`Reference inside a field's type attributes to the field`).
- [ ] Test (`Reference inside a module-level variable's value attributes to the variable`).
- [ ] Test (`Reference inside a decorator attributes to the decorated function`).
- [ ] Test (`Reference inside an attribute attributes to the attributed item`).

## Additive edges

- [ ] When a reference is attributed to a member, to a declaration through its attributes or decorators, or to a definition with an indexer-supplied span, also resolve the enclosing chain without that declaration and member kinds, and record that declaration's `uses` edge, or the module's `imports` edge.
- [ ] Test (`A field's type keeps its struct's edge`).
- [ ] Test (`A variant's payload keeps its enum's edge`).
- [ ] Test (`A class variable's value keeps its class's edge`).
- [ ] Test (`A module variable's value keeps its module's import edge`).
- [ ] Test (`A decorator keeps its scope's edge`).
- [ ] Test (`A method's decorator keeps its class's edge`).
- [ ] Test (`A Rust attribute keeps its scope's edge`).
- [ ] Test (`A call inside a macro-generated function keeps its module's edge`).

## Impact seeding

- [ ] In `src/query/impact.rs`, when a seed is a member, also seed its enclosing declarations up to and including the first non-member when the member is a Rust field or variant and a hunk overlaps its attributes, and seed its class when the member is a Python class-level variable; find the attribute extent from the pre-change text with the span-start function in `src/graph/syntax.rs`.
- [ ] Test (`A change to a Rust field's type seeds the field`).
- [ ] Test (`A change inside a Rust field's attribute also seeds its struct`).
- [ ] Test (`A change inside an attribute of a variant's field seeds up to the enum`).
- [ ] Test (`A change to a class-level variable's value also seeds its class`), once through each Python adapter.
- [ ] Test (`A change to a module-level variable seeds the variable only`), once through each Python adapter.

## Corpus contribution

- [ ] Exclude non-contributing members from the `contributing` set and from the corpus sources in `src/graph/mod.rs`.
- [ ] Test (`A struct with fields stays a leaf`): assert no field passage and a full-body struct passage.
- [ ] Test (`A Python class's attributes contribute nothing`).
- [ ] Test (`A module-level variable contributes its statement`).
- [ ] Test (`A module holding only variables contributes its interface`).

## Duplicate detection

- [ ] Drop the tokens of every Rust attribute item and Python decorator from the spelled-token sequence used for clone keys and shared-fragment fingerprints.
- [ ] Give definitions with an indexer-supplied span no clone keys and no fingerprints, while they keep their search passage and are still cut as contained symbols.
- [ ] Make query-time clone comparison in `src/query/clones.rs` take contribution from whether a symbol has a corpus passage.
- [ ] Test (`A Rust attribute present in only one copy is disregarded`).
- [ ] Test (`Python decorators that differ are disregarded`).
- [ ] Test (`A macro-generated function carries no key`).
- [ ] Test (`Shared fragments are found across attributed copies`).
- [ ] Test (`A macro-generated function contributes no evidence`).
- [ ] Test (`A copy that differs only in an attribute or decorator is marked exact`): run `similar` on a Rust function and on a Python function, each with a copy that adds one attribute or decorator, and assert the exact-clone marker.
- [ ] Test: for a function that contains a local struct with fields, assert that the fingerprints computed by the query-time comparison equal those persisted by the build.

## Symbol locations

- [ ] Add the name's position (byte offsets and line and column, from the symbol's definition occurrence) to every symbol location in `src/query/output.rs`, and render a symbol location's `path:line:column` from it under the line position unit.
- [ ] Test (`An attributed symbol's location covers its span and names its name`).
- [ ] Test (`A decorated function's location names its name`), once through each Python adapter.
- [ ] Test (`The default human rendering names line and column`) with a symbol whose name starts after column 1.

## Similar on members

- [ ] Make `similar` return the `not_comparable` outcome when its subject has no corpus passage, and render it as a subject that is not compared and whose container can be.
- [ ] Test (`A member subject has no comparable content`), with the Python variable once through each Python adapter.

## Existing tests changed by design

- [ ] Present to the user, for approval before any edit, the existing tests whose expectations this change alters, with the decision each follows: `rust_build_persists_signature_and_interface_tiers` in `tests/code_graph.rs` (a constant's signature ends before its value), `graph::syntax::tests::python_enclosing_declarations_innermost_first` (module-level variables are declarations), `declaration_less_symbol_persists_name_token_tiers` (fields have full spans), `a_rust_attribute_line_returns_the_enclosing_module` (an attribute line belongs to its item), and the three `relations::mutual` tests (a test function's search passage now holds its `#[test]` attribute, which changes nearest-neighbor ranking in their three-symbol fixture).
- [ ] Apply the approved test changes.

## Versions and documentation

- [ ] Bump `SCHEMA_VERSION` from 21 to 22 in `src/graph/schema.rs` and update the schema comments for the new outcome value and the span rules.
- [ ] Run the surface manifest snapshot test; if it changes, regenerate the fixture, bump `SURFACE_VERSION`, and update the MCP package's pinned surface version.
- [ ] Update the README and `docs/commands/` pages that describe a symbol's source span, join outcomes, or duplicate detection.

## Verification

- [ ] Rebuild the five dogfood repositories (fd, ripgrep, flask, httpx2, Faker; both Python indexers) and compare against the simulation results in `._scratch/research/scip-range-encodings/member-span-simulation.md` and the seed measurement in `seed-rule-measurement.md` (rerun its Part 1 sample with the built binary); record any difference.
- [ ] Run the full test suite and every hook in `.pre-commit-config.yaml` on the changed files.
