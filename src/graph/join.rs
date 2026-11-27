//! The guarded positional join between the semantic index and the syntax tree.
//!
//! For each semantic occurrence, the join normalizes its range onto byte offsets and dispatches it
//! to a **named alignment rule**: an attribution persists as aligned if and only if one rule's exact
//! expectation is satisfied, and the accepting rule is carried on the attribution as provenance.
//! The default rule is name-token equality — the source bytes at the matched name node equal the
//! symbol's expected name token, the terminal segment of its descriptor, since a SCIP range covers
//! the name token, not the qualified path. Three kind-scoped rules extend it: crate-root (a crate
//! root's token is the package name or the `crate` keyword), operator-desugar (a closed
//! method-to-construct correspondence, matched on the syntax-tree construct rather than raw bytes),
//! and module-span (a module definition spanning its whole document). An occurrence satisfying no
//! rule is surfaced and never persisted as a confident attribution.
//!
//! Every occurrence lands in exactly one per-rule acceptance bucket or one refusal outcome —
//! text-mismatch, semantic-only, or duplicate-ambiguous — and the join separately counts syntax-only
//! constructs the backend did not resolve. Acceptances plus refusals sum to the total occurrences
//! processed.
//!
//! Duplicate-ambiguous is the calibration guard against the semantic backend's true-duplicate defect:
//! when more than one distinct definition shares an identical resolved descriptor, the backend cannot
//! say which twin a reference means. Each definition occurrence still attaches to the definition at
//! its own location (co-location); a non-definition occurrence of such a descriptor is attributed to a
//! twin only when a locality rule selects it uniquely — the occurrence sits in that twin's own
//! defining document, or in a document reachable only through that twin's module tree — and it still
//! passes the ordinary alignment rules; an occurrence no locality rule settles is typed
//! duplicate-ambiguous and attributed to no twin, rather than silently misassigned.

use std::collections::{HashMap, HashSet};

use strum::{EnumCount as _, VariantArray as _};

use crate::identity::{CanonicalId, Descriptor, SegmentKind};
use crate::semantic::model::{ExtractedIndex, ExtractedOccurrence, ExtractedSymbol, OccurrenceRole, SymbolKind};

use super::prepared::{PreparedCorpus, PreparedDocument};
use super::range::{ByteSpan, range_to_span};
use super::syntax::{ConstructAt, Language, RangeShape, SyntaxDeclaration, SyntaxTree};
use super::units::Unit;

/// The named alignment rule that accepted an attribution. Stored as provenance on every aligned
/// occurrence; each rule also carries its own acceptance bucket in the accounting.
///
/// The variant list is derived ([`strum::VariantArray`] supplies `VARIANTS`, [`strum::EnumCount`]
/// supplies `COUNT`), so a rule added here reaches the accounting, the persisted counts, and every
/// render site without a second edit. Variant order is the order every one of those presents its
/// buckets in.
///
/// [`AlignmentRule::tag`] is deliberately *not* derived. The tags are persisted values and appear in
/// `--json` answers, so renaming a Rust variant must not silently rewrite what is in the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::VariantArray, strum::EnumCount)]
pub enum AlignmentRule {
    /// The default rule: the source text at the matched name node equals the expected name token.
    Exact,
    /// A crate-root occurrence whose source token is the descriptor's package name or `crate`.
    CrateRoot,
    /// A reference to a desugared-operator method, located at the operator construct it desugars
    /// from, per the closed correspondence.
    OperatorDesugar,
    /// A module definition whose range spans the module's whole document.
    ModuleSpan,
    /// A reference resolving to a type — or to an implementation of one — at a `Self` keyword
    /// token whose nearest enclosing impl's self type shares the expected base name (generic
    /// arguments stripped from both).
    SelfKeyword,
    /// A Python occurrence resolving to a module-kind symbol, at a name-node token spelling the
    /// terminal dotted component of the module's namespace name.
    ModuleName,
    /// A Python module occurrence at a `__name__`/`__file__` token whose resolved module is the
    /// containing document's own module.
    SelfName,
    /// A Python module definition occurrence whose range is the empty span at its document's
    /// origin — scip-python's module origin marker.
    ModuleMarker,
    /// A reference occurrence at a token spelling a name its containing document binds to the
    /// occurrence's resolved symbol through a declared alias-binding form.
    ImportAlias,
    /// A reference resolving to a range type at a range operator token whose shape matches the
    /// type under the closed range correspondence.
    RangeLiteral,
    /// A module-kind occurrence at a use-list `self` token whose enclosing path terminal spells the
    /// module's expected name.
    UseListSelf,
    /// A module-kind occurrence at a `super` token whose chain depth resolves to the expected
    /// module as the document's own module's ancestor.
    SuperKeyword,
}

impl AlignmentRule {
    /// The stored tag for this rule.
    pub fn tag(&self) -> &'static str {
        match self {
            AlignmentRule::Exact => "exact",
            AlignmentRule::CrateRoot => "crate_root",
            AlignmentRule::OperatorDesugar => "operator_desugar",
            AlignmentRule::ModuleSpan => "module_span",
            AlignmentRule::SelfKeyword => "self_keyword",
            AlignmentRule::ModuleName => "module_name",
            AlignmentRule::SelfName => "self_name",
            AlignmentRule::ModuleMarker => "module_marker",
            AlignmentRule::ImportAlias => "import_alias",
            AlignmentRule::RangeLiteral => "range_literal",
            AlignmentRule::UseListSelf => "use_list_self",
            AlignmentRule::SuperKeyword => "super_keyword",
        }
    }

    /// Read a stored tag as a rule, refusing anything outside the closed vocabulary.
    ///
    /// The inverse of [`AlignmentRule::tag`], used when reading persisted counts back. A tag this
    /// refuses names a rule the binary does not have, which is a store the binary cannot describe —
    /// surfaced rather than dropped, because dropping it would under-report the build's alignment.
    pub fn from_tag(tag: &str) -> Option<Self> {
        AlignmentRule::VARIANTS.iter().copied().find(|rule| rule.tag() == tag)
    }

    /// This rule's position in [`AlignmentRule::VARIANTS`] — its bucket index in the accounting.
    ///
    /// The cast is the declaration index of a fieldless enum, which is exactly the order
    /// `VARIANTS` is generated in; `every_rule_indexes_its_own_slot` holds the two together.
    fn index(self) -> usize {
        self as usize
    }
}

/// The locality rule that selected a duplicated descriptor's twin for a group reference occurrence.
/// Stored as additional provenance alongside the [`AlignmentRule`] on an attribution derived from a
/// duplicate group; `None` for an attribution not derived from a duplicate group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalityRule {
    /// The occurrence's document is the definition document of exactly one twin.
    DefiningDocument,
    /// The occurrence's document belongs to exactly one twin's module tree.
    ModuleChain,
    /// The occurrence's source token spells the package's own name, which denotes the package's
    /// library target regardless of the containing document; the twin defined at the library
    /// target's root — per the build system's authoritative target description — is selected.
    TargetMetadata,
    /// The occurrence's document is compiled by exactly one build target, and exactly one twin belongs
    /// to that target's unit.
    UnitMembership,
    /// The innermost declaration enclosing the occurrence that contains any same-document twin's
    /// definition contains exactly one of them; that twin is selected.
    DeclarationScope,
    /// A Python occurrence evaluated before a twin's own name is bound (inside its decorators, or
    /// inside it when it is a variable assignment): the nearest preceding same-document twin that is
    /// a statement of the same block is selected, and the twin itself never is.
    PrecedingBinding,
}

impl LocalityRule {
    /// The stored tag for this rule.
    pub fn tag(&self) -> &'static str {
        match self {
            LocalityRule::DefiningDocument => "defining_document",
            LocalityRule::ModuleChain => "module_chain",
            LocalityRule::TargetMetadata => "target_metadata",
            LocalityRule::UnitMembership => "unit_membership",
            LocalityRule::DeclarationScope => "declaration_scope",
            LocalityRule::PrecedingBinding => "preceding_binding",
        }
    }
}

/// The outcome of joining one semantic occurrence against the syntax tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinOutcome {
    /// The occurrence's location holds syntax naming the same symbol (guard passed).
    Aligned,
    /// The location holds a name node whose text is not the expected name token (guard failed).
    TextMismatch,
    /// No syntactic construct exists at the location (e.g. macro expansion, coordinate drift).
    SemanticOnly,
    /// A non-definition occurrence of a descriptor shared by more than one distinct definition: the
    /// backend cannot say which twin it means, so it is attributed to none.
    DuplicateAmbiguous,
    /// The backend supplied no position for the occurrence that could be read in any encoding.
    UnreadablePosition,
}

impl JoinOutcome {
    /// The stored tag for this outcome, used in the discrepancy detail table.
    pub fn tag(&self) -> &'static str {
        match self {
            JoinOutcome::Aligned => "aligned",
            JoinOutcome::TextMismatch => "text_mismatch",
            JoinOutcome::SemanticOnly => "semantic_only",
            JoinOutcome::DuplicateAmbiguous => "duplicate_ambiguous",
            JoinOutcome::UnreadablePosition => "unreadable_position",
        }
    }
}

/// An occurrence that aligned: it is attributed to a syntactic construct and, for a reference, to
/// its nearest enclosing persisted declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignedOccurrence {
    /// The canonical identity of the symbol the occurrence belongs to.
    pub symbol: CanonicalId,
    /// The document the occurrence sits in.
    pub document_path: String,
    /// The byte span of the matched construct: the name node for the exact and crate-root rules,
    /// the operator construct for the operator-desugar rule, the whole document for module-span.
    pub name_span: ByteSpan,
    /// The occurrence role.
    pub role: OccurrenceRole,
    /// The alignment rule that accepted this attribution (its provenance).
    pub rule: AlignmentRule,
    /// The locality rule that selected this attribution's twin, for an occurrence resolved from a
    /// duplicated descriptor's group; `None` for an ordinary (non-duplicated) attribution.
    pub locality: Option<LocalityRule>,
    /// For a reference occurrence, the enclosing declaration chain (innermost first); empty means
    /// the enclosing construct is the module/file itself (the outermost attribution).
    pub enclosing: Vec<SyntaxDeclaration>,
}

/// An occurrence whose location did not reconcile with the syntax at that location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnalignedOccurrence {
    /// The canonical identity of the symbol the occurrence belongs to. Absent for an
    /// unreadable-position occurrence whose descriptor names no single persisted symbol.
    pub symbol: Option<CanonicalId>,
    /// The document the occurrence sits in.
    pub document_path: String,
    /// The occurrence role.
    pub role: OccurrenceRole,
    /// Why it did not align.
    pub outcome: JoinOutcome,
    /// The byte span at the occurrence's location, when the coordinate normalized onto the source.
    /// Absent when the range could not be reconciled onto the document (e.g. coordinate drift).
    pub span: Option<ByteSpan>,
    /// The expected name token (the descriptor's terminal segment).
    pub expected_name: String,
    /// The source bytes actually found at the location, if any syntax was there.
    pub found_text: Option<String>,
    /// For a duplicate-ambiguous refusal, the descriptor of the duplicate group it belongs to; `None` for
    /// every other refusal.
    pub duplicate_group: Option<Descriptor>,
}

/// Per-build counts of join outcomes: one acceptance bucket per alignment rule, plus the refusal
/// outcomes.
///
/// The per-rule acceptance counts and the refusal counts (`text_mismatch + semantic_only +
/// duplicate_ambiguous + unreadable_position`) together equal the total semantic occurrences processed; `syntax_only`
/// counts unresolved syntactic constructs separately.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JoinAccounting {
    /// One acceptance count per alignment rule, indexed by the rule's position in
    /// [`AlignmentRule::VARIANTS`]. Private so every reader goes through
    /// [`JoinAccounting::by_rule`] or [`JoinAccounting::accepted`] and sees the whole closed set.
    aligned: [u64; AlignmentRule::COUNT],
    /// Occurrences whose location satisfied no alignment rule's expectation.
    pub text_mismatch: u64,
    /// Occurrences with no syntactic construct at their location.
    pub semantic_only: u64,
    /// Non-definition occurrences of a descriptor shared by more than one distinct definition.
    pub duplicate_ambiguous: u64,
    /// Occurrences whose position the backend supplied in no readable form.
    pub unreadable_position: u64,
    /// Syntactic declarations the backend did not resolve to any symbol.
    pub syntax_only: u64,
}

impl JoinAccounting {
    /// An accounting carrying the given per-rule acceptance counts, in
    /// [`AlignmentRule::VARIANTS`] order, alongside the refusal counts.
    ///
    /// The array length is the rule count, so a literal written against one vocabulary fails to
    /// compile against a larger one — which is how a test stating "every bucket" keeps meaning it.
    pub fn with_counts(
        aligned: [u64; AlignmentRule::COUNT],
        text_mismatch: u64,
        semantic_only: u64,
        duplicate_ambiguous: u64,
        unreadable_position: u64,
        syntax_only: u64,
    ) -> Self {
        Self {
            aligned,
            text_mismatch,
            semantic_only,
            duplicate_ambiguous,
            unreadable_position,
            syntax_only,
        }
    }

    /// An accounting built from `(rule, count)` pairs — the shape a keyed store reads back.
    ///
    /// A rule absent from `counts` carries zero. Keeping this here rather than exposing the bucket
    /// array means the rule vocabulary's ordering and width stay inside this module, and a reader
    /// only has to name rules.
    pub fn from_rule_counts(
        counts: impl IntoIterator<Item = (AlignmentRule, u64)>,
        text_mismatch: u64,
        semantic_only: u64,
        duplicate_ambiguous: u64,
        unreadable_position: u64,
        syntax_only: u64,
    ) -> Self {
        let mut aligned = [0u64; AlignmentRule::COUNT];
        for (rule, count) in counts {
            aligned[rule.index()] = count;
        }
        Self {
            aligned,
            text_mismatch,
            semantic_only,
            duplicate_ambiguous,
            unreadable_position,
            syntax_only,
        }
    }

    /// Count one acceptance under `rule`.
    fn accept(&mut self, rule: AlignmentRule) {
        self.aligned[rule.index()] += 1;
    }

    /// The occurrences accepted under one rule.
    pub fn accepted(&self, rule: AlignmentRule) -> u64 {
        self.aligned[rule.index()]
    }

    /// Every rule paired with its acceptance count, in [`AlignmentRule::VARIANTS`] order.
    ///
    /// The single reading order every presentation of the accounting follows — the build line, the
    /// `--json build` projection, `status`, and the persisted counts — so none of them can omit a
    /// rule the vocabulary holds.
    pub fn by_rule(&self) -> impl Iterator<Item = (AlignmentRule, u64)> + '_ {
        AlignmentRule::VARIANTS.iter().map(|rule| (*rule, self.accepted(*rule)))
    }

    /// The total occurrences accepted across all alignment rules.
    pub fn aligned_total(&self) -> u64 {
        self.aligned.iter().sum()
    }

    /// The total semantic occurrences processed (all acceptance buckets plus all refusal outcomes).
    pub fn total_semantic(&self) -> u64 {
        self.aligned_total()
            + self.text_mismatch
            + self.semantic_only
            + self.duplicate_ambiguous
            + self.unreadable_position
    }
}

/// The result of joining an index against its source documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinResult {
    /// Occurrences that aligned.
    pub aligned: Vec<AlignedOccurrence>,
    /// Occurrences that did not align (surfaced discrepancies).
    pub unaligned: Vec<UnalignedOccurrence>,
    /// Per-build outcome counts.
    pub accounting: JoinAccounting,
}

/// The inputs a join needs beyond the semantic index: the source text of each referenced document.
pub struct SourceCorpus<'a> {
    texts: HashMap<&'a str, &'a str>,
}

impl<'a> SourceCorpus<'a> {
    /// Build a corpus from `(document_path, source_text)` pairs.
    pub fn new(entries: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        Self {
            texts: entries.into_iter().collect(),
        }
    }

    /// Iterate the corpus's `(document_path, source_text)` pairs.
    pub fn entries(&self) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        self.texts.iter().map(|(path, text)| (*path, *text))
    }
}

/// The join's working view over the prepared corpus: the prepared documents the index actually
/// references. Restricting to the index's documents keeps the join's outcomes — which document an
/// occurrence reconciles against, and which documents the syntax-only accounting visits — a
/// function of the index, not of whatever else the workspace happens to contain.
type PreparedView<'a> = HashMap<&'a str, &'a PreparedDocument>;

/// The position (into `index.symbols`) of the module symbol each document defines, dispatched by
/// language on each definition occurrence's structural shape: Python's zero-width origin marker (a
/// definition-role occurrence of a module-kind symbol whose range is the empty span at the document
/// origin), or Rust's whole-document module definition (a definition-role occurrence of a
/// module-kind symbol whose range spans the entire document from byte 0 — the same shape the join's
/// module-span rule accepts).
///
/// Derived from index symbols before the join runs, so the join's self-name and super-keyword rules
/// and ingest's module bookkeeping (`imports`-edge sourcing) read one derivation. Only persisted
/// symbols (those with an identity) participate; a document whose module definition does not
/// normalize onto its source (no prepared document for its path, or coordinates that don't
/// reconcile) contributes no entry for that document — refusal over a guessed module.
pub fn module_by_document(
    index: &ExtractedIndex,
    identities: &[Option<CanonicalId>],
    prepared: &PreparedCorpus,
    language: Language,
) -> HashMap<String, usize> {
    use crate::semantic::model::SourceRange;

    let mut by_doc: HashMap<String, usize> = HashMap::new();
    for (idx, sym) in index.symbols.iter().enumerate() {
        let Some(Some(_)) = identities.get(idx) else {
            continue;
        };
        if sym.kind != SymbolKind::Module {
            continue;
        }
        let Some(def) = sym.definition() else {
            continue;
        };
        let is_module_def = match language {
            Language::Python => def.range == SourceRange::new(0, 0, 0, 0),
            Language::Rust => {
                let Some(doc) = prepared.get(&def.document_path) else {
                    continue;
                };
                let Some(encoding) = index.encoding_for(&def.document_path) else {
                    continue;
                };
                let source = doc.tree.source();
                let Some(span) = range_to_span(source, &doc.line_index, def.range, encoding) else {
                    continue;
                };
                span.start == 0 && span.end == source.len()
            }
        };
        if is_module_def {
            by_doc.entry(def.document_path.clone()).or_insert(idx);
        }
    }
    by_doc
}

/// Run the guarded positional join over `index` and its `corpus`, resolving each occurrence's
/// symbol identity through `identities` (the canonical identity per index-symbol position).
///
/// `identities[i]` is the canonical identity of `index.symbols[i]`. Symbols without an identity
/// (e.g. those the caller chose not to persist) are skipped. `doc_module` is the document→module
/// derivation from [`module_by_document`], computed by the caller before the join so the self-name
/// and super-keyword rules can compare an occurrence's resolved module against its containing
/// document's own module. `parent_of` maps a document to the one document declaring it (see
/// [`super::units::single_parent_map`]), `units[i]` is the unit of `index.symbols[i]`, and
/// `document_unit` gives the unit of each document that exactly one target compiles (see
/// [`super::units::document_units`]).
#[allow(clippy::too_many_arguments)] // the join's derived inputs (modules, parents, units) travel together
pub fn join(
    index: &ExtractedIndex,
    corpus: &PreparedCorpus,
    identities: &[Option<CanonicalId>],
    language: Language,
    doc_module: &HashMap<String, usize>,
    parent_of: &HashMap<String, String>,
    units: &[Unit],
    document_unit: &HashMap<String, Unit>,
) -> JoinResult {
    // The prepared documents the index references — the join reads syntax through the corpus's
    // one-parse-per-document map rather than parsing anything itself.
    let prepared: PreparedView<'_> = index
        .documents
        .iter()
        .filter_map(|doc| corpus.get(&doc.path).map(|prepared| (doc.path.as_str(), prepared)))
        .collect();

    let mut aligned = Vec::new();
    let mut unaligned = Vec::new();
    let mut accounting = JoinAccounting::default();

    // Symbols whose resolved descriptor is shared by more than one distinct definition. A reference
    // to such a descriptor is genuinely unattributable between the twins, so it is typed
    // duplicate-ambiguous rather than assigned to one; each definition still aligns at its own site.
    let duplicated = duplicated_descriptor_symbols(index, identities);

    // Track name spans the join aligned to, per document, to compute syntax-only declarations.
    let mut aligned_name_spans: HashMap<String, Vec<ByteSpan>> = HashMap::new();

    for (sym_idx, symbol) in index.symbols.iter().enumerate() {
        let Some(Some(identity)) = identities.get(sym_idx) else {
            continue;
        };
        let expected_name = match symbol.terminal_name() {
            Some(n) => n.to_string(),
            None => continue,
        };
        let is_duplicated = duplicated.contains(&sym_idx);

        for occ in &symbol.occurrences {
            // A non-definition occurrence of a duplicated descriptor is attributed to no twin. Its
            // location is still recorded (normalized when the source is available) so the ambiguity
            // is inspectable.
            if is_duplicated && occ.role != OccurrenceRole::Definition {
                accounting.duplicate_ambiguous += 1;
                let span = prepared.get(occ.document_path.as_str()).and_then(|doc| {
                    let encoding = index
                        .encoding_for(&occ.document_path)
                        .expect("document has an encoding");
                    range_to_span(doc.tree.source(), &doc.line_index, occ.range, encoding)
                });
                unaligned.push(UnalignedOccurrence {
                    symbol: Some(identity.clone()),
                    document_path: occ.document_path.clone(),
                    role: occ.role,
                    outcome: JoinOutcome::DuplicateAmbiguous,
                    span,
                    expected_name: expected_name.clone(),
                    found_text: None,
                    duplicate_group: symbol.descriptor.clone(),
                });
                continue;
            }
            let Some(doc) = prepared.get(occ.document_path.as_str()) else {
                // No source for the document: cannot reconcile, count as semantic-only.
                accounting.semantic_only += 1;
                unaligned.push(UnalignedOccurrence {
                    symbol: Some(identity.clone()),
                    document_path: occ.document_path.clone(),
                    role: occ.role,
                    outcome: JoinOutcome::SemanticOnly,
                    span: None,
                    expected_name: expected_name.clone(),
                    found_text: None,
                    duplicate_group: None,
                });
                continue;
            };
            let encoding = index
                .encoding_for(&occ.document_path)
                .expect("document has an encoding");
            let source = doc.tree.source();

            let Some(span) = range_to_span(source, &doc.line_index, occ.range, encoding) else {
                accounting.semantic_only += 1;
                unaligned.push(UnalignedOccurrence {
                    symbol: Some(identity.clone()),
                    document_path: occ.document_path.clone(),
                    role: occ.role,
                    outcome: JoinOutcome::SemanticOnly,
                    span: None,
                    expected_name: expected_name.clone(),
                    found_text: None,
                    duplicate_group: None,
                });
                continue;
            };

            let document_module = doc_module.get(&occ.document_path).and_then(|&i| index.symbols.get(i));
            match evaluate_rules(symbol, occ.role, span, &expected_name, doc, language, document_module) {
                Some((rule, matched_span)) => {
                    accounting.accept(rule);
                    let enclosing = if occ.role == OccurrenceRole::Reference {
                        doc.tree.enclosing_declarations(span.start)
                    } else {
                        Vec::new()
                    };
                    aligned_name_spans
                        .entry(occ.document_path.clone())
                        .or_default()
                        .push(matched_span);
                    aligned.push(AlignedOccurrence {
                        symbol: identity.clone(),
                        document_path: occ.document_path.clone(),
                        name_span: matched_span,
                        role: occ.role,
                        rule,
                        locality: None,
                        enclosing,
                    });
                }
                // No rule's expectation is satisfied: surface the refusal. A name node at the
                // location yields its text as the found evidence; other syntax yields the raw span
                // text; no construct at all is a semantic-only occurrence.
                None => match doc.tree.name_node_containing(span) {
                    Some(name_span) => {
                        accounting.text_mismatch += 1;
                        unaligned.push(UnalignedOccurrence {
                            symbol: Some(identity.clone()),
                            document_path: occ.document_path.clone(),
                            role: occ.role,
                            outcome: JoinOutcome::TextMismatch,
                            span: Some(name_span),
                            expected_name: expected_name.clone(),
                            found_text: doc.tree.text_at(name_span).map(str::to_string),
                            duplicate_group: None,
                        });
                    }
                    None if doc.tree.has_construct_at(span) => {
                        accounting.text_mismatch += 1;
                        unaligned.push(UnalignedOccurrence {
                            symbol: Some(identity.clone()),
                            document_path: occ.document_path.clone(),
                            role: occ.role,
                            outcome: JoinOutcome::TextMismatch,
                            span: Some(span),
                            expected_name: expected_name.clone(),
                            found_text: doc.tree.text_at(span).map(str::to_string),
                            duplicate_group: None,
                        });
                    }
                    None => {
                        accounting.semantic_only += 1;
                        unaligned.push(UnalignedOccurrence {
                            symbol: Some(identity.clone()),
                            document_path: occ.document_path.clone(),
                            role: occ.role,
                            outcome: JoinOutcome::SemanticOnly,
                            span: Some(span),
                            expected_name: expected_name.clone(),
                            found_text: None,
                            duplicate_group: None,
                        });
                    }
                },
            }
        }
    }

    // Group-addressed occurrences of duplicated descriptors: locality selects a unique twin, then the
    // occurrence still runs the ordinary alignment rules against that twin's expected name.
    let twins_by_descriptor = twin_symbols_by_descriptor(index, identities);
    let unit_of_identity: HashMap<&CanonicalId, &Unit> = units
        .iter()
        .zip(identities)
        .filter_map(|(unit, identity)| Some((identity.as_ref()?, unit)))
        .collect();
    for group in &index.duplicate_groups {
        // The identity the group's own discrepancies are surfaced under: the twins' shared base
        // (their identity with the `#<rank>` disambiguator stripped), so inspection sees which
        // descriptor group an ambiguity belongs to.
        let group_identity = group_base_identity(
            &group.descriptor,
            twins_by_descriptor.get(&group.descriptor).map(Vec::as_slice),
            index,
            identities,
        );
        let Some(twins) = twins_by_descriptor.get(&group.descriptor) else {
            // No persisted twins for this descriptor (e.g. the caller chose not to persist them):
            // nothing to attribute to, so every occurrence is duplicate-ambiguous.
            for occ in &group.occurrences {
                record_group_ambiguous(
                    occ,
                    group,
                    &group_identity,
                    &prepared,
                    index,
                    &mut accounting,
                    &mut unaligned,
                );
            }
            continue;
        };
        let expected_name = group.descriptor.terminal_name().unwrap_or_default();

        for occ in &group.occurrences {
            // Normalize the occurrence's location up front: the package-name check must read the
            // source token, and the alignment rules need the byte span.
            let doc = prepared.get(occ.document_path.as_str()).copied();
            let span = doc.and_then(|d| {
                let encoding = index
                    .encoding_for(&occ.document_path)
                    .expect("document has an encoding");
                range_to_span(d.tree.source(), &d.line_index, occ.range, encoding)
            });

            // Package-name resolution via build-target metadata: a token spelling the package's own
            // name, or the final component of a path whose first component spells it
            // (`libbin::util::load`), denotes the package's library target no matter which document
            // it sits in, so containing-document locality is never consulted for it. The library
            // twin is the one twin belonging to the package's default unit, which the build system's
            // target description decides; when that is unavailable, or leaves no single such twin,
            // the occurrence degrades to the typed duplicate-ambiguous refusal — honesty, never a
            // guess. The token comparison reuses the crate-root rule's normalization; the
            // terminal-name guard keeps the bare-token trigger off groups whose own name spells the
            // package name. Scoped to duplicated groups only — a unique crate root's package-name
            // reference still aligns through the ordinary join. A path reached through a `use`
            // import is not recognized.
            if let Some(d) = doc
                && let Some(span) = span
                && let Some(name_span) = d.tree.name_node_containing(span)
                && (d
                    .tree
                    .text_at(name_span)
                    .is_some_and(|token| token != expected_name && package_matches(token, &group.descriptor.package))
                    || d.tree
                        .rust_path_first_component(name_span)
                        .and_then(|first| d.tree.text_at(first))
                        .is_some_and(|first| package_matches(first, &group.descriptor.package)))
            {
                let library_twin = super::exactly_one(twins.iter().filter(|(_, identity, _)| {
                    unit_of_identity
                        .get(identity)
                        .is_some_and(|unit| **unit == Unit::Default)
                }));
                match library_twin {
                    Some((twin_symbol, identity, _)) => join_group_occurrence(
                        occ,
                        twin_symbol,
                        identity,
                        LocalityRule::TargetMetadata,
                        span,
                        d,
                        expected_name,
                        language,
                        doc_module.get(&occ.document_path).and_then(|&i| index.symbols.get(i)),
                        &mut accounting,
                        &mut aligned,
                        &mut unaligned,
                        &mut aligned_name_spans,
                    ),
                    None => record_group_ambiguous(
                        occ,
                        group,
                        &group_identity,
                        &prepared,
                        index,
                        &mut accounting,
                        &mut unaligned,
                    ),
                }
                continue;
            }

            // A Python occurrence evaluated before a twin's own name is bound is decided first, so no
            // later rule can settle it to that twin. Otherwise document-grained locality runs
            // (defining-document, module-chain, then target membership); when all decline,
            // declaration-scope locality tries to settle a same-document twin group from the
            // occurrence's enclosing-declaration chain.
            let located = doc.zip(span).zip(index.encoding_for(&occ.document_path));
            let preceding = located
                .filter(|_| language == Language::Python)
                .and_then(|((d, span), encoding)| {
                    select_twin_by_preceding_binding(&occ.document_path, span, twins, d, encoding)
                });
            let selection = preceding.unwrap_or_else(|| {
                select_twin(&occ.document_path, twins, parent_of)
                    .or_else(|| select_twin_by_unit(&occ.document_path, twins, document_unit, &unit_of_identity))
                    .or_else(|| {
                        let ((d, span), encoding) = located?;
                        select_twin_by_scope(&occ.document_path, span, twins, d, encoding)
                    })
            });
            let Some((twin_symbol, identity, locality)) = selection else {
                record_group_ambiguous(
                    occ,
                    group,
                    &group_identity,
                    &prepared,
                    index,
                    &mut accounting,
                    &mut unaligned,
                );
                continue;
            };

            let (Some(d), Some(span)) = (doc, span) else {
                // No source for the document, or coordinates that could not normalize onto it:
                // semantic-only, keyed to the locality-selected twin.
                accounting.semantic_only += 1;
                unaligned.push(UnalignedOccurrence {
                    symbol: Some(identity.clone()),
                    document_path: occ.document_path.clone(),
                    role: occ.role,
                    outcome: JoinOutcome::SemanticOnly,
                    span: None,
                    expected_name: expected_name.to_string(),
                    found_text: None,
                    duplicate_group: None,
                });
                continue;
            };

            join_group_occurrence(
                occ,
                twin_symbol,
                identity,
                locality,
                span,
                d,
                expected_name,
                language,
                doc_module.get(&occ.document_path).and_then(|&i| index.symbols.get(i)),
                &mut accounting,
                &mut aligned,
                &mut unaligned,
                &mut aligned_name_spans,
            );
        }
    }

    // Pass 2: the import-alias rule over first-pass refusals. The whole first pass has completed,
    // so every document's aligned occurrences are known — the per-document barrier the binding
    // verification needs. A reference refusal at an identifier token spelling a declared alias's
    // name is accepted iff the binding verifies: a first-pass aligned occurrence of the refused
    // occurrence's own symbol sits at the binding's target token span or at its whole binding span
    // (the narrowed binding-site acceptance). Verification reads pass-1 alignments only, so a
    // binding whose target token itself aligned only through this pass contributes nothing
    // (alias-of-alias stays refused). Accepted occurrences leave their refusal buckets before
    // accounting is finalized — conservation holds.
    let pass1_aligned_by_doc: HashMap<String, Vec<(ByteSpan, CanonicalId)>> = {
        let mut by_doc: HashMap<String, Vec<(ByteSpan, CanonicalId)>> = HashMap::new();
        for a in &aligned {
            by_doc
                .entry(a.document_path.clone())
                .or_default()
                .push((a.name_span, a.symbol.clone()));
        }
        by_doc
    };
    let mut still_unaligned = Vec::with_capacity(unaligned.len());
    for refusal in unaligned {
        let Some(name_span) = alias_acceptance(&refusal, &prepared, &pass1_aligned_by_doc) else {
            still_unaligned.push(refusal);
            continue;
        };
        match refusal.outcome {
            JoinOutcome::TextMismatch => accounting.text_mismatch -= 1,
            JoinOutcome::SemanticOnly => accounting.semantic_only -= 1,
            JoinOutcome::DuplicateAmbiguous => accounting.duplicate_ambiguous -= 1,
            // Neither is a span-bearing refusal, so neither reaches the alias rule.
            JoinOutcome::Aligned | JoinOutcome::UnreadablePosition => {}
        }
        accounting.accept(AlignmentRule::ImportAlias);
        let enclosing = prepared
            .get(refusal.document_path.as_str())
            .map(|d| d.tree.enclosing_declarations(name_span.start))
            .unwrap_or_default();
        aligned_name_spans
            .entry(refusal.document_path.clone())
            .or_default()
            .push(name_span);
        aligned.push(AlignedOccurrence {
            symbol: refusal.symbol.expect("an alias-accepted refusal names its symbol"),
            document_path: refusal.document_path,
            name_span,
            role: refusal.role,
            rule: AlignmentRule::ImportAlias,
            locality: None,
            enclosing,
        });
    }
    let mut unaligned = still_unaligned;

    // Occurrences the backend gave no readable position: each is refused on its own outcome and
    // carries no location. A reference links to its symbol only when its descriptor names exactly
    // one persisted symbol.
    for occ in &index.unreadable_occurrences {
        let mut named = index
            .symbols
            .iter()
            .zip(identities)
            .filter(|(symbol, _)| symbol.descriptor.as_ref() == Some(&occ.descriptor));
        let symbol = match (named.next(), named.next()) {
            (Some((_, Some(identity))), None) => Some(identity.clone()),
            _ => None,
        };
        accounting.unreadable_position += 1;
        unaligned.push(UnalignedOccurrence {
            symbol,
            document_path: occ.document_path.clone(),
            role: occ.role,
            outcome: JoinOutcome::UnreadablePosition,
            span: None,
            expected_name: occ.descriptor.terminal_name().unwrap_or_default().to_string(),
            found_text: None,
            duplicate_group: None,
        });
    }

    // Syntax-only: declarations in a parsed document whose name node no aligned occurrence matched.
    for (path, doc) in &prepared {
        let matched = aligned_name_spans.get(*path).cloned().unwrap_or_default();
        for decl in doc.declarations() {
            if !matched.contains(&decl.name_span) {
                accounting.syntax_only += 1;
            }
        }
    }

    JoinResult {
        aligned,
        unaligned,
        accounting,
    }
}

/// One first-pass refusal against its containing document's declared alias bindings: the accepted
/// token's name-node span when a binding verifies, else `None`.
///
/// A binding verifies iff a first-pass aligned occurrence whose symbol equals the refused
/// occurrence's symbol sits at the binding's target token span or at its whole binding span, and
/// the refused token spells the binding's alias name. Only reference occurrences participate, and
/// bindings come from the refusal's own document — a binding declared elsewhere is never evidence.
fn alias_acceptance(
    refusal: &UnalignedOccurrence,
    prepared: &PreparedView<'_>,
    pass1_aligned_by_doc: &HashMap<String, Vec<(ByteSpan, CanonicalId)>>,
) -> Option<ByteSpan> {
    if refusal.role != OccurrenceRole::Reference {
        return None;
    }
    let span = refusal.span?;
    let doc = prepared.get(refusal.document_path.as_str())?;
    let name_span = doc.tree.name_node_containing(span)?;
    let token = doc.tree.text_at(name_span)?;
    let aligned_here = pass1_aligned_by_doc.get(&refusal.document_path)?;
    for binding in &doc.alias_bindings {
        if doc.tree.text_at(binding.alias_name_span) != Some(token) {
            continue;
        }
        let verified = aligned_here.iter().any(|(sp, id)| {
            refusal.symbol.as_ref() == Some(id) && (*sp == binding.target_token_span || *sp == binding.binding_span)
        });
        if verified {
            return Some(name_span);
        }
    }
    None
}

/// Run one group-addressed occurrence, its twin already selected by a locality rule, through the
/// ordinary alignment rules: locality selects the target, it never overrides a text refusal — the
/// occurrence is accepted or refused exactly as it would be for a non-duplicated symbol, with the
/// selecting locality rule recorded as provenance on an acceptance.
#[allow(clippy::too_many_arguments)] // the join's shared sinks (accounting, aligned, unaligned, span map) travel together
fn join_group_occurrence(
    occ: &ExtractedOccurrence,
    twin_symbol: &ExtractedSymbol,
    identity: &CanonicalId,
    locality: LocalityRule,
    span: ByteSpan,
    doc: &PreparedDocument,
    expected_name: &str,
    language: Language,
    document_module: Option<&ExtractedSymbol>,
    accounting: &mut JoinAccounting,
    aligned: &mut Vec<AlignedOccurrence>,
    unaligned: &mut Vec<UnalignedOccurrence>,
    aligned_name_spans: &mut HashMap<String, Vec<ByteSpan>>,
) {
    match evaluate_rules(
        twin_symbol,
        occ.role,
        span,
        expected_name,
        doc,
        language,
        document_module,
    ) {
        Some((rule, matched_span)) => {
            accounting.accept(rule);
            let enclosing = doc.tree.enclosing_declarations(span.start);
            aligned_name_spans
                .entry(occ.document_path.clone())
                .or_default()
                .push(matched_span);
            aligned.push(AlignedOccurrence {
                symbol: identity.clone(),
                document_path: occ.document_path.clone(),
                name_span: matched_span,
                role: occ.role,
                rule,
                locality: Some(locality),
                enclosing,
            });
        }
        None => match doc.tree.name_node_containing(span) {
            Some(name_span) => {
                accounting.text_mismatch += 1;
                unaligned.push(UnalignedOccurrence {
                    symbol: Some(identity.clone()),
                    document_path: occ.document_path.clone(),
                    role: occ.role,
                    outcome: JoinOutcome::TextMismatch,
                    span: Some(name_span),
                    expected_name: expected_name.to_string(),
                    found_text: doc.tree.text_at(name_span).map(str::to_string),
                    duplicate_group: None,
                });
            }
            None if doc.tree.has_construct_at(span) => {
                accounting.text_mismatch += 1;
                unaligned.push(UnalignedOccurrence {
                    symbol: Some(identity.clone()),
                    document_path: occ.document_path.clone(),
                    role: occ.role,
                    outcome: JoinOutcome::TextMismatch,
                    span: Some(span),
                    expected_name: expected_name.to_string(),
                    found_text: doc.tree.text_at(span).map(str::to_string),
                    duplicate_group: None,
                });
            }
            None => {
                accounting.semantic_only += 1;
                unaligned.push(UnalignedOccurrence {
                    symbol: Some(identity.clone()),
                    document_path: occ.document_path.clone(),
                    role: occ.role,
                    outcome: JoinOutcome::SemanticOnly,
                    span: Some(span),
                    expected_name: expected_name.to_string(),
                    found_text: None,
                    duplicate_group: None,
                });
            }
        },
    }
}

/// Record one group occurrence as duplicate-ambiguous: no locality rule selected a unique twin. The
/// occurrence's location is still recorded (normalized when the source is available) so the ambiguity
/// is inspectable.
fn record_group_ambiguous(
    occ: &ExtractedOccurrence,
    group: &crate::semantic::model::DuplicateGroup,
    group_identity: &CanonicalId,
    prepared: &PreparedView<'_>,
    index: &ExtractedIndex,
    accounting: &mut JoinAccounting,
    unaligned: &mut Vec<UnalignedOccurrence>,
) {
    accounting.duplicate_ambiguous += 1;
    let span = prepared.get(occ.document_path.as_str()).and_then(|doc| {
        let encoding = index
            .encoding_for(&occ.document_path)
            .expect("document has an encoding");
        range_to_span(doc.tree.source(), &doc.line_index, occ.range, encoding)
    });
    // No single twin owns the occurrence, so the discrepancy is surfaced under the group's shared
    // identity base. Groups whose descriptors differ only in segment kind share that base, so the
    // descriptor itself is recorded to tell them apart.
    unaligned.push(UnalignedOccurrence {
        symbol: Some(group_identity.clone()),
        document_path: occ.document_path.clone(),
        role: occ.role,
        outcome: JoinOutcome::DuplicateAmbiguous,
        span,
        expected_name: group.descriptor.terminal_name().unwrap_or_default().to_string(),
        found_text: None,
        duplicate_group: Some(group.descriptor.clone()),
    });
}

/// The identity a duplicate group's own discrepancies are surfaced under: the shared base of the
/// twins' identities (the `#<rank>` disambiguator stripped from any twin — the base is common to the
/// whole collision group by construction).
///
/// When the group has no persisted twins, any persisted symbol carrying the same descriptor names
/// the group; failing that, the descriptor's terminal name keeps the discrepancy non-empty and
/// inspectable.
fn group_base_identity(
    descriptor: &Descriptor,
    twins: Option<&[(&ExtractedSymbol, &CanonicalId, &str)]>,
    index: &ExtractedIndex,
    identities: &[Option<CanonicalId>],
) -> CanonicalId {
    if let Some(twins) = twins
        && let Some((_, identity, _)) = twins.first()
    {
        return strip_disambiguator(identity);
    }
    for (idx, symbol) in index.symbols.iter().enumerate() {
        if symbol.descriptor.as_ref() == Some(descriptor)
            && let Some(Some(identity)) = identities.get(idx)
        {
            return strip_disambiguator(identity);
        }
    }
    CanonicalId::from_raw(descriptor.terminal_name().unwrap_or_default().to_string())
}

/// An identity with a trailing `#<digits>` collision disambiguator stripped; an identity carrying no
/// disambiguator is returned unchanged.
fn strip_disambiguator(identity: &CanonicalId) -> CanonicalId {
    match identity.as_str().rsplit_once('#') {
        Some((base, rank)) if !rank.is_empty() && rank.bytes().all(|b| b.is_ascii_digit()) => {
            CanonicalId::from_raw(base.to_string())
        }
        _ => identity.clone(),
    }
}

/// The persisted twin symbols sharing each duplicated descriptor: `(symbol, identity, definition
/// document)`, keyed by the shared descriptor.
///
/// Only symbols with an assigned identity (the caller chose to persist them) and a definition
/// occurrence participate; a descriptor with fewer than two such symbols has no group to resolve
/// against (its occurrences, if any duplicate group still names it, are typed ambiguous).
fn twin_symbols_by_descriptor<'a>(
    index: &'a ExtractedIndex,
    identities: &'a [Option<CanonicalId>],
) -> HashMap<&'a Descriptor, Vec<(&'a ExtractedSymbol, &'a CanonicalId, &'a str)>> {
    let mut by_descriptor: HashMap<&Descriptor, Vec<(&ExtractedSymbol, &CanonicalId, &str)>> = HashMap::new();
    for (idx, symbol) in index.symbols.iter().enumerate() {
        let Some(Some(identity)) = identities.get(idx) else {
            continue;
        };
        let Some(descriptor) = &symbol.descriptor else {
            continue;
        };
        let Some(def) = symbol.definition() else {
            continue;
        };
        by_descriptor
            .entry(descriptor)
            .or_default()
            .push((symbol, identity, def.document_path.as_str()));
    }
    by_descriptor.retain(|_, twins| twins.len() > 1);
    by_descriptor
}

/// Select the unique twin a group occurrence's document is associated with, in evidence order:
/// defining-document, then module-chain. Returns `None` when no twin or more than one twin is
/// associated — the occurrence is then typed duplicate-ambiguous.
fn select_twin<'a>(
    document_path: &str,
    twins: &[(&'a ExtractedSymbol, &'a CanonicalId, &'a str)],
    parent_of: &HashMap<String, String>,
) -> Option<(&'a ExtractedSymbol, &'a CanonicalId, LocalityRule)> {
    // Walk the occurrence's document up through the parent-of-document map (each hop moving from a
    // module's definition document to the document declaring it) until a document that is a twin's
    // own definition document is reached, or the chain runs out. The occurrence's own document is
    // the first step: a twin defined there is the defining-document hit, any later step the
    // module-chain hit. A cycle terminates the walk (via the visited set) rather than looping
    // forever on malformed input.
    let mut current = document_path.to_string();
    let mut visited: HashSet<String> = HashSet::new();
    loop {
        if !visited.insert(current.clone()) {
            return None;
        }
        let reached: Vec<_> = twins.iter().filter(|(_, _, doc)| *doc == current).collect();
        if reached.len() == 1 {
            let (symbol, identity, _) = reached[0];
            let rule = if current == document_path {
                LocalityRule::DefiningDocument
            } else {
                LocalityRule::ModuleChain
            };
            return Some((symbol, identity, rule));
        }
        if reached.len() > 1 {
            return None;
        }
        current = parent_of.get(&current)?.clone();
    }
}

/// Select the twin belonging to the one target that compiles the occurrence's document.
///
/// Declines when the document belongs to no target or to several, or when that unit holds
/// none or more than one twin.
fn select_twin_by_unit<'a>(
    document_path: &str,
    twins: &[(&'a ExtractedSymbol, &'a CanonicalId, &'a str)],
    document_unit: &HashMap<String, Unit>,
    unit_of_identity: &HashMap<&CanonicalId, &Unit>,
) -> Option<(&'a ExtractedSymbol, &'a CanonicalId, LocalityRule)> {
    let unit = document_unit.get(document_path)?;
    let belonging = twins.iter().filter(|(_, identity, _)| {
        unit_of_identity
            .get(identity)
            .is_some_and(|twin_unit| *twin_unit == unit)
    });
    super::exactly_one(belonging).map(|(symbol, identity, _)| (*symbol, *identity, LocalityRule::UnitMembership))
}

/// The twins defined in `document_path`, each with its definition byte span. `None` when any such
/// twin's definition does not normalize onto the source.
fn same_document_twins<'a>(
    document_path: &str,
    twins: &[(&'a ExtractedSymbol, &'a CanonicalId, &'a str)],
    doc: &PreparedDocument,
    encoding: crate::semantic::model::PositionEncoding,
) -> Option<Vec<(ByteSpan, &'a ExtractedSymbol, &'a CanonicalId)>> {
    let mut local_twins = Vec::new();
    for (symbol, identity, def_doc) in twins {
        if *def_doc != document_path {
            continue;
        }
        let def = symbol.definition()?;
        let def_span = range_to_span(doc.tree.source(), &doc.line_index, def.range, encoding)?;
        local_twins.push((def_span, *symbol, *identity));
    }
    Some(local_twins)
}

/// Decide a Python occurrence that Python evaluates before it binds the name of one of its own twins
/// D (inside D's decorators, or anywhere inside D when D is a variable assignment). D is never
/// selected: the nearest same-document twin whose definition precedes the occurrence is selected when
/// its declaration is a direct statement of the same block as D's, otherwise the occurrence is
/// refused.
///
/// The outer `None` means the occurrence is in no such position and the other locality rules apply;
/// `Some(None)` is a refusal.
fn select_twin_by_preceding_binding<'a>(
    document_path: &str,
    span: ByteSpan,
    twins: &[(&'a ExtractedSymbol, &'a CanonicalId, &'a str)],
    doc: &PreparedDocument,
    encoding: crate::semantic::model::PositionEncoding,
) -> Option<Option<(&'a ExtractedSymbol, &'a CanonicalId, LocalityRule)>> {
    let local_twins = same_document_twins(document_path, twins, doc, encoding)?;
    let (bound_span, _, _) = local_twins
        .iter()
        .find(|(def_span, _, _)| doc.tree.precedes_binding(span.start, *def_span))?;
    let preceding = local_twins
        .iter()
        .filter(|(def_span, _, _)| def_span.start < span.start && def_span != bound_span)
        .max_by_key(|(def_span, _, _)| def_span.start);
    Some(preceding.and_then(|(def_span, symbol, identity)| {
        doc.tree.same_statement_block(*bound_span, *def_span).then_some((
            *symbol,
            *identity,
            LocalityRule::PrecedingBinding,
        ))
    }))
}

/// Select the unique twin by declaration scope: the innermost declaration enclosing the occurrence
/// whose full span contains at least one same-document twin's definition decides; exactly one twin
/// inside it is selected, more than one declines, and a chain with no twin-bearing declaration
/// declines. The document itself is not a deciding scope — it holds every same-document twin and
/// discriminates nothing — and it never appears in the declaration chain.
///
/// Only twins defined in the occurrence's own document participate. Every participating twin's
/// definition range must normalize onto the source: an unnormalizable definition makes containment
/// undecidable, so the whole rule declines (refusal, never a guess over partial evidence).
fn select_twin_by_scope<'a>(
    document_path: &str,
    span: ByteSpan,
    twins: &[(&'a ExtractedSymbol, &'a CanonicalId, &'a str)],
    doc: &PreparedDocument,
    encoding: crate::semantic::model::PositionEncoding,
) -> Option<(&'a ExtractedSymbol, &'a CanonicalId, LocalityRule)> {
    let local_twins = same_document_twins(document_path, twins, doc, encoding)?;
    if local_twins.is_empty() {
        return None;
    }

    // Innermost-outward: the first declaration containing any twin definition decides.
    for decl in doc.tree.enclosing_declarations(span.start) {
        let contained: Vec<_> = local_twins
            .iter()
            .filter(|(def_span, _, _)| decl.full_span.start <= def_span.start && def_span.end <= decl.full_span.end)
            .collect();
        match contained.len() {
            0 => continue,
            1 => {
                let (_, symbol, identity) = contained[0];
                return Some((symbol, identity, LocalityRule::DeclarationScope));
            }
            _ => return None,
        }
    }
    None
}

/// Dispatch one occurrence to the alignment rules at its own span; when every rule refuses and the
/// span covers a whole alias-binding statement (`target as alias`), re-evaluate at the binding's
/// target token — the shape scip-python emits at from-import binding sites, whose target token
/// genuinely spells the symbol's name. A narrowed acceptance keeps the rule the narrowed evidence
/// satisfies as provenance.
fn evaluate_rules(
    symbol: &ExtractedSymbol,
    role: OccurrenceRole,
    span: ByteSpan,
    expected_name: &str,
    doc: &PreparedDocument,
    language: Language,
    document_module: Option<&ExtractedSymbol>,
) -> Option<(AlignmentRule, ByteSpan)> {
    if let Some(hit) = evaluate_rules_at(symbol, role, span, expected_name, &doc.tree, language, document_module) {
        return Some(hit);
    }
    for binding in &doc.alias_bindings {
        if binding.binding_span == span {
            return evaluate_rules_at(
                symbol,
                role,
                binding.target_token_span,
                expected_name,
                &doc.tree,
                language,
                document_module,
            );
        }
    }
    None
}

/// The alignment rules at one span, in order: exact (the default), the Rust kind-scoped rules
/// (crate-root, operator-desugar, module-span, self-keyword), the Python kind-scoped rules
/// (module-name with dotted completion, self-name, module-marker).
///
/// Returns the accepting rule and the matched construct's span, or `None` when no rule's exact
/// expectation is satisfied.
fn evaluate_rules_at(
    symbol: &ExtractedSymbol,
    role: OccurrenceRole,
    span: ByteSpan,
    expected_name: &str,
    tree: &SyntaxTree,
    language: Language,
    document_module: Option<&ExtractedSymbol>,
) -> Option<(AlignmentRule, ByteSpan)> {
    let name_span = tree.name_node_containing(span);

    // Default rule: name-token equality at the matched name node. A Python module reference is the
    // module-name rule's alone: its bare terminal is one of the trailing component-runs that rule
    // accepts, and the rule is the provenance such a reference is persisted under.
    let python_module = language == Language::Python && symbol.kind == SymbolKind::Module;
    if !python_module
        && let Some(ns) = name_span
        && tree.text_at(ns) == Some(expected_name)
    {
        return Some((AlignmentRule::Exact, ns));
    }

    // The kind-scoped rules are language-gated: each evaluates only for the language whose
    // constructs it reconciles. Ungated, the Rust module-span rule accepted zero-width Python
    // module markers on empty documents (a zero-width span vacuously spans an empty document) —
    // the cross-language leak the gate closes.
    if language == Language::Rust {
        // Crate-root rule: a descriptor whose terminal segment is `crate` (a keyword, so it can never
        // name a user symbol) is a crate root; its source token is the crate's own package name at
        // external use-sites, or the `crate` path keyword (its own node kind, not an identifier).
        if expected_name == "crate"
            && let Some(descriptor) = &symbol.descriptor
        {
            if let Some(ns) = name_span
                && let Some(found) = tree.text_at(ns)
                && package_matches(found, &descriptor.package)
            {
                return Some((AlignmentRule::CrateRoot, ns));
            }
            if let Some(construct) = tree.construct_at(span)
                && construct.kind == "crate"
            {
                return Some((AlignmentRule::CrateRoot, construct.span));
            }
        }

        // Operator-desugar rule: a reference to a method in the closed correspondence, located at the
        // construct it desugars from. The match is on the syntax-tree construct, never raw bytes: live
        // operator spans are observed sitting adjacent to the sigil (single-byte spans on whitespace
        // beside `==` and `+`), where byte-equality would false-refuse.
        if role == OccurrenceRole::Reference
            && let Some(expectation) = desugar_construct(expected_name)
            && let Some(construct) = tree.construct_at(span)
            && expectation.matches(&construct)
        {
            return Some((AlignmentRule::OperatorDesugar, construct.span));
        }

        // Module-span rule: a module definition whose range spans the module's whole document (the
        // shape rust-analyzer emits for file modules). The module kind gate keeps whole-document spans
        // on non-modules refused.
        if role == OccurrenceRole::Definition
            && symbol.kind == SymbolKind::Module
            && span.start == 0
            && span.end == tree.source().len()
        {
            return Some((AlignmentRule::ModuleSpan, span));
        }

        // Self-keyword rule: a reference resolving to a type — or to an implementation of one — at a
        // `Self` keyword token (type position and `Self::` path segments are both name nodes spelling
        // `Self`) accepts when the nearest enclosing impl's self type OR trait name shares the
        // expected base name, generic arguments stripped from both sides. The trait side covers the
        // shape rust-analyzer actually emits at `Self` inside a trait impl (a synthetic impl-block
        // symbol whose trailing identity segment is the trait's name) and a direct trait reference
        // alike. The impl cross-check is what keeps the rule exact: token presence alone would accept
        // coordinate drift landing on any `Self`. Lowercase `self` never matches the token check, and
        // `Self` in a trait body has no enclosing impl, so both stay refused.
        if role == OccurrenceRole::Reference
            && is_self_target(symbol)
            && let Some(ns) = name_span
            && tree.text_at(ns) == Some("Self")
        {
            let expected_base = base_type_name(expected_name);
            let self_type_matches = tree
                .enclosing_impl_self_type(span.start)
                .is_some_and(|t| base_type_name(&t) == expected_base);
            let trait_name_matches = tree
                .enclosing_impl_trait_name(span.start)
                .is_some_and(|t| base_type_name(&t) == expected_base);
            if self_type_matches || trait_name_matches {
                return Some((AlignmentRule::SelfKeyword, ns));
            }
        }

        // Range-literal rule: a reference resolving to a range type at a range operator token (`..`
        // or `..=`) accepts when the operator's shape — which ends are present, and inclusivity —
        // matches the expected type under the closed correspondence, base name compared (generic
        // arguments stripped, the same convention as the self-keyword rule).
        if role == OccurrenceRole::Reference
            && let Some(shape) = tree.range_shape(span)
            && let Some(expectation) = range_type_name(shape)
            && base_type_name(expected_name) == expectation
        {
            return Some((AlignmentRule::RangeLiteral, span));
        }

        // Use-list-self rule: a module-kind occurrence at a use-list `self` token is accepted when
        // the enclosing use path's terminal segment (per `use_list_self_context`) spells the
        // occurrence's expected module name — `use crate::walk::{self};` resolves `self` to `walk`.
        // The accepted span is the `self` token itself (where the occurrence sits), so an aliased
        // self-import's binding target (`{self as w}`) holds a pass-1 alignment the import-alias
        // pass can verify against.
        if role == OccurrenceRole::Reference
            && symbol.kind == SymbolKind::Module
            && let Some(path_terminal) = tree.use_list_self_context(span)
            && tree.text_at(path_terminal) == Some(expected_name)
        {
            return Some((AlignmentRule::UseListSelf, span));
        }

        // Path-start-self rule (rides the self-name bucket): a module-kind occurrence at a
        // path-start `self` token (`use self::x;`, `self::helper()`) is accepted when the expected
        // module IS the containing module — the document's own module extended by any inline `mod`
        // blocks enclosing the token. The same meaning as Python's `__name__` acceptance: a token
        // that denotes "this module", verified against the document's own module identity.
        if role == OccurrenceRole::Reference
            && symbol.kind == SymbolKind::Module
            && tree.path_start_self(span)
            && let Some(doc_symbol) = document_module
            && let Some(expected_descriptor) = &symbol.descriptor
            && let Some(doc_descriptor) = &doc_symbol.descriptor
            && expected_descriptor.package == doc_descriptor.package
            && containing_module_ancestor_matches(
                expected_descriptor,
                doc_descriptor,
                &inline_module_chain(tree, span.start),
                0,
            )
        {
            return Some((AlignmentRule::SelfName, span));
        }

        // Super-keyword rule: a module-kind occurrence at a `super` token is accepted when the
        // expected module is the CONTAINING module's ancestor at the token's chain depth. The
        // containing module is the document's own module extended by any inline `mod` blocks
        // enclosing the token (a `use super::…` inside `mod tests { … }` resolves from
        // `doc_module::tests`, not from the document module itself). No doc module for the
        // document, a different package, a chain deeper than the containing module's nesting, or
        // any segment mismatch all stay refused: an ancestry result that would land on the crate
        // root (an empty segment chain) never matches the crate root module's own identity, since
        // the crate root's descriptor carries its own segment rather than an empty prefix — so that
        // case is correctly refused too, never guessed.
        if role == OccurrenceRole::Reference
            && symbol.kind == SymbolKind::Module
            && let Some(depth) = tree.super_chain_depth(span)
            && let Some(doc_symbol) = document_module
            && let Some(expected_descriptor) = &symbol.descriptor
            && let Some(doc_descriptor) = &doc_symbol.descriptor
            && expected_descriptor.package == doc_descriptor.package
            && containing_module_ancestor_matches(
                expected_descriptor,
                doc_descriptor,
                &inline_module_chain(tree, span.start),
                depth,
            )
        {
            return Some((AlignmentRule::SuperKeyword, span));
        }
    }

    // Module-name rule (Python only): an occurrence resolving to a module-kind symbol whose span
    // text — after stripping any leading relative-import dots — equals a trailing component-run of
    // the module's dotted namespace name at a component boundary. The bare terminal (`shapes`), the
    // full dotted name (`pkg.shapes`), and relative forms (`.shapes`) are all instances of the one
    // condition; a token spelling only leading components is not evidence for the module and stays
    // refused.
    //
    // Structural gates: a span inside an identifier name node uses the identifier's text (the bare-
    // terminal case, same gate as the default rule); any other span uses its raw source bytes, which
    // must be exactly leading dots plus a dotted identifier path. Zero-width module definition
    // markers yield empty text and never match — no special case needed.
    if language == Language::Python
        && symbol.kind == SymbolKind::Module
        && let Some(dotted_name) = module_dotted_name(symbol)
    {
        let candidate = match name_span {
            Some(ns) => tree.text_at(ns).map(|text| (text, ns)),
            None => tree
                .text_at(span)
                .filter(|text| is_relative_module_path(text))
                .map(|text| (text, span)),
        };
        if let Some((text, matched_span)) = candidate
            && trailing_component_run_matches(text, &dotted_name)
        {
            return Some((AlignmentRule::ModuleName, matched_span));
        }

        // Dotted completion: an occurrence whose span covers only a leading token of a dotted
        // expression (`h2` inside `h2.connection.H2Connection`) retries the same trailing-run
        // condition against each enclosing dotted construct's text, innermost first — the construct
        // the parser sees is the evidence the span quirk hid. A prefix token with no enclosing
        // dotted construct spelling the module stays refused.
        for construct_span in tree.enclosing_dotted_constructs(span) {
            if let Some(text) = tree.text_at(construct_span)
                && is_relative_module_path(text)
                && trailing_component_run_matches(text, &dotted_name)
            {
                return Some((AlignmentRule::ModuleName, construct_span));
            }
        }
    }

    // Self-name rule (Python only): a module occurrence at a token spelling exactly `__name__` or
    // `__file__` is accepted iff the resolved module is the containing document's own module. The
    // occurrence's symbol and the document's module (per the zero-width-marker derivation) are
    // compared by (package, dotted module name). A `__name__` token resolving to any other module,
    // or any non-module symbol, fails and stays refused.
    if language == Language::Python
        && symbol.kind == SymbolKind::Module
        && let Some(ns) = name_span
        && matches!(tree.text_at(ns), Some("__name__") | Some("__file__"))
        && let Some(occurrence_module) = module_identity_parts(symbol)
        && document_module.and_then(module_identity_parts) == Some(occurrence_module)
    {
        return Some((AlignmentRule::SelfName, ns));
    }

    // Module-marker rule (Python only): scip-python emits each module's definition as a zero-width
    // occurrence at its document's origin; that structural shape is the module's definition
    // attribution. The module-kind gate keeps zero-width occurrences of non-modules refused.
    if language == Language::Python
        && role == OccurrenceRole::Definition
        && symbol.kind == SymbolKind::Module
        && span.start == 0
        && span.end == 0
    {
        return Some((AlignmentRule::ModuleMarker, span));
    }

    None
}

/// Whether `text` — after any leading relative-import dots — equals a trailing component-run of
/// `dotted_name` at a component boundary: the full name, or a suffix starting right after a dot.
fn trailing_component_run_matches(text: &str, dotted_name: &str) -> bool {
    let run = text.trim_start_matches('.');
    !run.is_empty() && (run == dotted_name || dotted_name.ends_with(&format!(".{run}")))
}

/// The (package, dotted namespace name) a module symbol's descriptor spells: its package and its
/// run of module segments joined with `.`. Returns `None` for any other descriptor shape: refusal
/// over reading the wrong segment.
fn module_identity_parts(symbol: &ExtractedSymbol) -> Option<(&str, String)> {
    let descriptor = symbol.descriptor.as_ref()?;
    Some((descriptor.package.as_str(), module_dotted_name(symbol)?))
}

/// Whether a span's raw text has the shape of a (possibly relative) Python module path: zero or
/// more leading dots followed by a non-empty dotted identifier path — every component non-empty and
/// made of identifier characters only. No whitespace, operators, or any other character.
fn is_relative_module_path(text: &str) -> bool {
    let rest = text.trim_start_matches('.');
    !rest.is_empty()
        && rest
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_'))
}

/// Whether a symbol is a legitimate target for the self-keyword rule: a plain type, or the impl
/// symbol rust-analyzer actually resolves `Self` to — kind `Other` with an `impl` path segment in
/// its descriptor (`impl` is a keyword, so the segment name can never collide with a user symbol).
/// The impl-header base-name cross-check carries the rule's exactness either way. A type nested in a
/// type is an enum variant, which no `impl` names, so it is not a target.
fn is_self_target(symbol: &ExtractedSymbol) -> bool {
    match symbol.kind {
        SymbolKind::Type => !symbol.descriptor.as_ref().is_some_and(|d| {
            d.segments
                .iter()
                .rev()
                .nth(1)
                .is_some_and(|parent| parent.kind == SegmentKind::Type)
        }),
        SymbolKind::Other => symbol
            .descriptor
            .as_ref()
            .is_some_and(|d| d.segments.iter().any(|seg| seg.name == "impl")),
        _ => false,
    }
}

/// The base name of a type spelling: generic arguments stripped (`Answer<T>` → `Answer`) and any
/// path qualifier dropped (`module::Answer` → `Answer`), so an impl header and an expected name
/// compare on the same footing.
fn base_type_name(name: &str) -> &str {
    let no_generics = name.split('<').next().unwrap_or(name).trim();
    no_generics.rsplit("::").next().unwrap_or(no_generics).trim()
}

/// The `std::ops` range type name a range operator's shape corresponds to, under the closed
/// range-literal correspondence. Any other combination of ends/inclusivity has no
/// corresponding type and yields `None` — refusal, not a guess.
fn range_type_name(shape: RangeShape) -> Option<&'static str> {
    Some(match (shape.has_start, shape.has_end, shape.inclusive) {
        (true, true, false) => "Range",
        (true, false, false) => "RangeFrom",
        (false, true, false) => "RangeTo",
        (false, false, false) => "RangeFull",
        (true, true, true) => "RangeInclusive",
        (false, true, true) => "RangeToInclusive",
        // `has_start && !has_end && inclusive` has no `std::ops` type at all; `!has_start &&
        // !has_end && inclusive` has no valid grammar shape either — both refuse.
        (true, false, true) | (false, false, true) => return None,
    })
}

/// The inline `mod` block names enclosing `offset`, outermost first — syntax facts of the
/// document itself, extending the document module's identity chain the same way the module-chain
/// locality anchors on declaring documents.
fn inline_module_chain(tree: &SyntaxTree, offset: usize) -> Vec<String> {
    let mut names: Vec<String> = tree
        .enclosing_declarations(offset)
        .into_iter()
        .filter(|d| d.node_kind == "mod_item")
        .filter_map(|d| tree.text_at(d.name_span).map(str::to_string))
        .collect();
    names.reverse();
    names
}

/// Whether `expected` is the ancestor of the containing module — the document module's descriptor
/// extended by the inline `mod` names enclosing the occurrence — at `depth` `super` hops; depth 0
/// is the containing module itself.
///
/// The containing chain peels its innermost `depth` segments; the remainder must equal `expected`'s
/// segments exactly. The remainder's identity part compares as full segments against the document
/// module's descriptor; any part still inside the inline extension compares by name against the
/// inline `mod` names, which must be module-kind segments on the expected side. An empty remainder
/// (the crate root) never matches, and a `depth` beyond the chain refuses.
fn containing_module_ancestor_matches(
    expected: &Descriptor,
    doc: &Descriptor,
    inline_modules: &[String],
    depth: usize,
) -> bool {
    let total = doc.segments.len() + inline_modules.len();
    if depth >= total {
        return false;
    }
    let ancestor_len = total - depth;
    if expected.segments.len() != ancestor_len {
        return false;
    }
    let identity_len = ancestor_len.min(doc.segments.len());
    if expected.segments[..identity_len] != doc.segments[..identity_len] {
        return false;
    }
    expected.segments[identity_len..]
        .iter()
        .zip(&inline_modules[..ancestor_len - identity_len])
        .all(|(seg, name)| seg.kind == SegmentKind::Module && seg.name == *name)
}

/// The dotted namespace name of a module symbol (e.g. `pkg.shapes`): its module segments joined with `.`.
/// Returns `None` for a descriptor of any other shape.
fn module_dotted_name(symbol: &ExtractedSymbol) -> Option<String> {
    let names: Vec<&str> = symbol.descriptor.as_ref()?.module_names()?.collect();
    Some(names.join("."))
}

/// Whether a source token names the descriptor's package.
///
/// Cargo package names may use `-` where source identifiers must use `_` (e.g. package
/// `silent-cartographer`, source `silent_cartographer`); crates.io treats the two as equivalent,
/// so the comparison normalizes them.
fn package_matches(found: &str, package: &str) -> bool {
    found.replace('-', "_") == package.replace('-', "_")
}

/// The construct expectation for one method in the closed operator-desugar correspondence.
enum DesugarExpectation {
    /// A try expression (`?`).
    Try,
    /// A binary expression carrying exactly this operator token.
    Binary(&'static str),
    /// A compound assignment carrying exactly this operator token.
    CompoundAssign(&'static str),
    /// A unary expression carrying exactly this leading sigil.
    Unary(&'static str),
    /// An index expression.
    Index,
    /// A call expression on a callable value.
    Call,
    /// A `for` expression (only when the occurrence lands on the loop construct itself).
    ForLoop,
}

impl DesugarExpectation {
    /// Whether the construct at the occurrence's location satisfies this expectation exactly.
    fn matches(&self, construct: &ConstructAt) -> bool {
        match self {
            DesugarExpectation::Try => construct.kind == "try_expression",
            DesugarExpectation::Binary(op) => {
                construct.kind == "binary_expression" && construct.operator.as_deref() == Some(*op)
            }
            DesugarExpectation::CompoundAssign(op) => {
                construct.kind == "compound_assignment_expr" && construct.operator.as_deref() == Some(*op)
            }
            DesugarExpectation::Unary(op) => {
                construct.kind == "unary_expression" && construct.operator.as_deref() == Some(*op)
            }
            DesugarExpectation::Index => construct.kind == "index_expression",
            DesugarExpectation::Call => construct.kind == "call_expression",
            DesugarExpectation::ForLoop => construct.kind == "for_expression",
        }
    }
}

/// The closed method-to-construct correspondence for the operator-desugar rule.
///
/// Extending this table is a design amendment plus tests, never an implementation convenience.
/// Autoderef at `.` is deliberately excluded: `deref`/`deref_mut` accept only the explicit unary
/// `*`, and a `.` site never parses as a unary expression, so the exclusion is structural.
fn desugar_construct(method: &str) -> Option<DesugarExpectation> {
    use DesugarExpectation::*;
    Some(match method {
        "branch" => Try,
        "eq" => Binary("=="),
        "ne" => Binary("!="),
        "lt" => Binary("<"),
        "le" => Binary("<="),
        "gt" => Binary(">"),
        "ge" => Binary(">="),
        "add" => Binary("+"),
        "sub" => Binary("-"),
        "mul" => Binary("*"),
        "div" => Binary("/"),
        "rem" => Binary("%"),
        "add_assign" => CompoundAssign("+="),
        "sub_assign" => CompoundAssign("-="),
        "mul_assign" => CompoundAssign("*="),
        "div_assign" => CompoundAssign("/="),
        "rem_assign" => CompoundAssign("%="),
        "bitand" => Binary("&"),
        "bitor" => Binary("|"),
        "bitxor" => Binary("^"),
        "shl" => Binary("<<"),
        "shr" => Binary(">>"),
        "bitand_assign" => CompoundAssign("&="),
        "bitor_assign" => CompoundAssign("|="),
        "bitxor_assign" => CompoundAssign("^="),
        "shl_assign" => CompoundAssign("<<="),
        "shr_assign" => CompoundAssign(">>="),
        "neg" => Unary("-"),
        "not" => Unary("!"),
        "index" | "index_mut" => Index,
        "deref" | "deref_mut" => Unary("*"),
        "call" | "call_mut" | "call_once" => Call,
        "into_iter" | "next" => ForLoop,
        _ => return None,
    })
}

/// The set of symbol indices whose resolved descriptor is shared by more than one distinct
/// definition — the semantic backend's true-duplicate defect.
///
/// A descriptor is duplicated when at least two persisted symbols carry that exact descriptor and
/// each has a definition occurrence. Only persisted symbols (those with an assigned identity) are
/// considered; a symbol without a definition occurrence does not count toward the duplicate quorum,
/// so a lone definition plus scattered references is not treated as duplicated.
fn duplicated_descriptor_symbols(index: &ExtractedIndex, identities: &[Option<CanonicalId>]) -> HashSet<usize> {
    // Group the positions of persisted, definition-bearing symbols by their exact descriptor.
    let mut by_descriptor: HashMap<&crate::identity::Descriptor, Vec<usize>> = HashMap::new();
    for (idx, symbol) in index.symbols.iter().enumerate() {
        let Some(Some(_)) = identities.get(idx) else {
            continue;
        };
        let Some(descriptor) = &symbol.descriptor else {
            continue;
        };
        if symbol.definition().is_some() {
            by_descriptor.entry(descriptor).or_default().push(idx);
        }
    }

    let mut duplicated = HashSet::new();
    for positions in by_descriptor.values() {
        if positions.len() > 1 {
            duplicated.extend(positions.iter().copied());
        }
    }
    duplicated
}

#[cfg(test)]
mod accounting_tests {
    use super::*;

    // Each rule indexes its own slot in the derived variant list.
    //
    // The bucket index is `self as usize`, the declaration index of a fieldless enum; `VARIANTS` is
    // generated in that same declaration order. Nothing in the language ties the two together, so
    // this holds them: were they to diverge, every count would land in the wrong bucket.
    #[test]
    fn every_rule_indexes_its_own_slot() {
        for (position, rule) in AlignmentRule::VARIANTS.iter().enumerate() {
            assert_eq!(rule.index(), position, "{rule:?} indexes the slot it is listed at");
        }
        assert_eq!(
            AlignmentRule::VARIANTS.len(),
            AlignmentRule::COUNT,
            "the derived list and the derived count describe the same vocabulary"
        );
    }

    // Every rule's tag is distinct and round-trips through `from_tag`.
    //
    // The tags are persisted values and appear in `--json` answers. A duplicate would make two
    // rules indistinguishable in the store and collapse their buckets into one JSON key.
    #[test]
    fn every_rule_tag_is_distinct_and_round_trips() {
        let mut seen = std::collections::BTreeSet::new();
        for rule in AlignmentRule::VARIANTS {
            assert!(seen.insert(rule.tag()), "tag {:?} is used by two rules", rule.tag());
            assert_eq!(
                AlignmentRule::from_tag(rule.tag()),
                Some(*rule),
                "{rule:?} reads back from its own tag"
            );
        }
        assert_eq!(AlignmentRule::from_tag("no_such_rule"), None);
    }

    // An acceptance lands in its own rule's bucket and nowhere else, and the total is their sum.
    #[test]
    fn an_acceptance_lands_in_its_own_bucket() {
        let mut accounting = JoinAccounting::default();
        accounting.accept(AlignmentRule::ModuleName);
        accounting.accept(AlignmentRule::ModuleName);
        accounting.accept(AlignmentRule::SuperKeyword);

        assert_eq!(accounting.accepted(AlignmentRule::ModuleName), 2);
        assert_eq!(accounting.accepted(AlignmentRule::SuperKeyword), 1);
        assert_eq!(accounting.aligned_total(), 3);
        for (rule, count) in accounting.by_rule() {
            let expected = match rule {
                AlignmentRule::ModuleName => 2,
                AlignmentRule::SuperKeyword => 1,
                _ => 0,
            };
            assert_eq!(count, expected, "{rule:?} carries only its own acceptances");
        }
    }

    // `by_rule` walks the whole vocabulary, in the listed order — the single reading order the
    // build line, both machine views, and the persisted counts all follow.
    #[test]
    fn by_rule_walks_the_whole_vocabulary_in_order() {
        let accounting = JoinAccounting::default();
        let walked: Vec<AlignmentRule> = accounting.by_rule().map(|(rule, _)| rule).collect();
        assert_eq!(walked, AlignmentRule::VARIANTS.to_vec());
    }
}
