//! The query surface over the code graph: reference resolution, symbol retrieval at a chosen
//! detail, relationship tracing, and the calibrated output contract every answer carries.

pub mod clones;
pub mod diff;
pub mod impact;
pub mod output;
pub mod page;
pub mod resolve;
pub mod search;

use crate::graph::rank;
use crate::graph::store::{
    DEPENDENTS_HORIZON, DependencyKind, DependentRow, EdgeKind, Freshness, GraphStore, OccurrenceRow, PersistedClass,
    SymbolRow, UnconfirmedUseRow,
};
use crate::identity::CanonicalId;
use crate::semantic::model::{AnalyzerProvenance, EnvironmentFacts};

use output::{
    Answer, ContentLines, EmptyScope, Location, NameLocation, OverridePart, OverrideRelations, Provenance, SymbolView,
    UNCONFIRMED_CANDIDATES_MAX, UnconfirmedUse, UnconfirmedUses, UnresolvedCallView, UnresolvedCalls,
};
use resolve::{Resolution, SourcePosition, resolve, resolve_position};

/// The detail level at which `get` retrieves a symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// The symbol's definition file and position.
    Location,
    /// The symbol's signature, without its body.
    Signature,
    /// The signature together with the symbol's own documentation.
    Interface,
    /// The symbol's full source body.
    Body,
}

/// A relation `trace` walks from a subject symbol: the relations whose answer is a flat list of
/// items.
///
/// This is [`Relation`] less `Dependents`. The dependents relation carries a depth bound and a
/// horizon aggregate that a flat `Vec<TraceItem>` has nowhere to put, so it is answered by
/// [`QueryEngine::dependents`]. Keeping it out of this type is what makes `trace(dependents)`
/// impossible to write, rather than possible to write and refused at run time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceRelation {
    /// The declaration that directly encloses the subject (upward).
    Containers,
    /// The symbols the subject directly contains (downward).
    Contains,
    /// The sites that reference the subject (type-occurrences for a type subject).
    References,
    /// The modules that import the subject.
    Importers,
    /// For a type, the types that declare it as a supertype — a trait's implementors or a base
    /// type's subtypes; for a method, the methods that directly override it.
    Implementers,
    /// For a type, the supertypes it directly declares; for a method, the methods it directly
    /// overrides.
    Implements,
    /// The reference sites of the subject whose enclosing declaration is classified test code.
    /// Convention-based classification, not resolved semantic fact; every answer carries the
    /// heuristic-grade marker.
    Tests,
}

/// A relation the command surface accepts, the full set the spec enumerates.
///
/// `dependents` is one of them — `.specs/specs/code-navigation/spec.md:81` lists it among `trace`'s
/// relations, and the CLI keeps `--relation dependents` — but it is served by a different engine
/// method. [`Relation::as_trace`] is the one place that split is decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    /// The declaration that directly encloses the subject (upward).
    Containers,
    /// The symbols the subject directly contains (downward).
    Contains,
    /// The sites that reference the subject (type-occurrences for a type subject).
    References,
    /// The symbols that depend on the subject, directly or transitively (the impact assessment).
    Dependents,
    /// The modules that import the subject.
    Importers,
    /// For a type, the types that declare it as a supertype — a trait's implementors or a base
    /// type's subtypes; for a method, the methods that directly override it.
    Implementers,
    /// For a type, the supertypes it directly declares; for a method, the methods it directly
    /// overrides.
    Implements,
    /// The reference sites of the subject whose enclosing declaration is classified test code — the
    /// answer to "what test code exercises this symbol". Convention-based classification, not
    /// resolved semantic fact; every answer carries the heuristic-grade marker.
    Tests,
}

impl Relation {
    /// The trace relation this is, or `None` for `dependents` — the one relation `trace` cannot
    /// express, which the command surface routes to [`QueryEngine::dependents`] instead.
    pub fn as_trace(self) -> Option<TraceRelation> {
        match self {
            Relation::Containers => Some(TraceRelation::Containers),
            Relation::Contains => Some(TraceRelation::Contains),
            Relation::References => Some(TraceRelation::References),
            Relation::Importers => Some(TraceRelation::Importers),
            Relation::Implementers => Some(TraceRelation::Implementers),
            Relation::Implements => Some(TraceRelation::Implements),
            Relation::Tests => Some(TraceRelation::Tests),
            Relation::Dependents => None,
        }
    }
}

/// How the detailed rows of a `dependents`/`impact` answer are ordered. Distance is always the
/// primary key; the mode decides what breaks ties within a distance layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderMode {
    /// Within each distance layer, order by codebase-wide structural importance (a heuristic),
    /// most important first: `(distance, rank desc, kind order, identity)`.
    Ranked,
    /// Order derived only from the answer's stable structural keys: `(distance, kind order,
    /// identity)` — free of any ranking model.
    Unranked,
}

impl OrderMode {
    /// The closed-vocabulary label this mode carries in query identities and answer disclosures.
    pub fn label(&self) -> &'static str {
        match self {
            OrderMode::Ranked => "ranked",
            OrderMode::Unranked => "unranked",
        }
    }
}

/// A query error distinct from a typed-absence answer (which is a successful "none").
#[derive(Debug, thiserror::Error)]
pub enum QueryError {
    /// The store could not be read.
    #[error("c10r could not read the index while answering the query, so it produced no answer: {0}")]
    Store(#[from] rusqlite::Error),
    /// A dependency edge named a symbol that has no row in the store — an invariant violation, since
    /// edges carry NOT NULL foreign keys to symbols.
    #[error(
        "the index is damaged: a dependency edge names symbol {0}, which the index does not hold, \
         so the query was not answered. Run `c10r build --force` to rebuild it."
    )]
    MissingSymbol(CanonicalId),
    /// A `search` or `similar` was asked of a store recording no semantic-index identity. Every
    /// estimation-graded answer must name the regime its ranking derives under, so there is no
    /// honest answer to give — an invariant violation, since a completed build always records one.
    #[error(
        "the index is damaged: it records no semantic-index identity, so the query was not answered. \
         Run `c10r build --force` to rebuild it."
    )]
    MissingSemanticIndex,
    /// A `clones` query was asked of a store recording no fragment parameters, so the guaranteed
    /// fragment length its answer must state is unknown — an invariant violation, since a completed
    /// build always records them.
    #[error(
        "the index is damaged: it records no fragment parameters, so the query was not answered. \
         Run `c10r build --force` to rebuild it."
    )]
    MissingFragmentParameters,
    /// A `clones` query needed the indexed text behind a symbol holding fragment evidence, and the
    /// store holds none for its document — an invariant violation, since a build fingerprints only
    /// symbols of documents it indexed whole.
    #[error(
        "the index is damaged: it holds no indexed text for {0}, so the query was not answered. \
         Run `c10r build --force` to rebuild it."
    )]
    MissingIndexedText(String),
    /// The store records an analyzer whose language no backend parses — an invariant violation,
    /// since a build refuses such an analyzer.
    #[error(
        "the index records analyzer {0}, which this binary does not know, so the query was not answered. \
         Run `c10r build --force` to rebuild it, or upgrade c10r if a newer version built this index."
    )]
    UnknownAnalyzer(String),
}

/// The query engine over a store, carrying the analyzer provenance, content hash, and declared
/// environment in effect for freshness evaluation.
pub struct QueryEngine<'a> {
    store: &'a GraphStore,
    current_provenance: AnalyzerProvenance,
    current_hash: String,
    current_environment: Option<EnvironmentFacts>,
}

impl<'a> QueryEngine<'a> {
    /// Construct a query engine over `store`, told the analyzer, source hash, and declared
    /// environment currently in effect so every answer can be marked fresh or stale.
    pub fn new(
        store: &'a GraphStore,
        current_provenance: AnalyzerProvenance,
        current_hash: String,
        current_environment: Option<EnvironmentFacts>,
    ) -> Self {
        Self {
            store,
            current_provenance,
            current_hash,
            current_environment,
        }
    }

    /// The provenance recorded for the index, and the freshness of the index in effect.
    fn provenance_and_freshness(&self) -> Result<(Provenance, Freshness), QueryError> {
        let meta = self.store.read_metadata()?;
        let freshness = self
            .store
            .freshness(
                &self.current_hash,
                &self.current_provenance,
                self.current_environment.as_ref(),
            )?
            .unwrap_or(Freshness::StaleContent);
        let provenance = match meta {
            Some(m) => Provenance {
                analyzer_name: m.provenance.analyzer_name,
                analyzer_version: m.provenance.analyzer_version,
            },
            None => Provenance {
                analyzer_name: self.current_provenance.analyzer_name.clone(),
                analyzer_version: self.current_provenance.analyzer_version.clone(),
            },
        };
        Ok((provenance, freshness))
    }

    /// Resolve a reference string to the symbol(s) it denotes.
    pub fn resolve(&self, reference: &str) -> Result<Resolution, QueryError> {
        Ok(resolve(self.store, reference)?)
    }

    /// `get`: retrieve the symbol denoted by `reference` at `detail`, returning a window of its
    /// content — the lines `[from, from + max_lines)`, 1-based — with a `None` `max_lines` meaning "to
    /// the end of the content."
    ///
    /// An ambiguous reference yields a typed candidate set rather than an arbitrary choice.
    pub fn get(
        &self,
        reference: &str,
        detail: Detail,
        max_lines: Option<usize>,
        from: usize,
    ) -> Result<Answer<SymbolDetail>, QueryError> {
        let (provenance, freshness) = self.provenance_and_freshness()?;
        match self.resolve(reference)? {
            Resolution::Unique(row) => {
                let payload = self.detail_of(&row, detail, max_lines, from)?;
                Ok(Answer::found(vec![payload], provenance, freshness))
            }
            Resolution::Ambiguous(rows) => {
                let views = rows.iter().map(symbol_view).collect();
                Ok(Answer::ambiguous(views, provenance, freshness))
            }
            Resolution::None => Ok(Answer::absent(provenance, freshness)),
        }
    }

    /// `get` by source position: retrieve the symbol `position` resolves to in `document`, returning a
    /// window of its content as [`QueryEngine::get`] does. A position naming several symbols yields
    /// the typed candidate set.
    pub fn get_by_position(
        &self,
        document: &str,
        position: SourcePosition,
        detail: Detail,
        max_lines: Option<usize>,
        from: usize,
    ) -> Result<Answer<SymbolDetail>, QueryError> {
        let (provenance, freshness) = self.provenance_and_freshness()?;
        match resolve_position(self.store, document, position)? {
            Resolution::Unique(row) => {
                let payload = self.detail_of(&row, detail, max_lines, from)?;
                Ok(Answer::found(vec![payload], provenance, freshness))
            }
            Resolution::Ambiguous(rows) => {
                let views = rows.iter().map(symbol_view).collect();
                Ok(Answer::ambiguous(views, provenance, freshness))
            }
            Resolution::None => Ok(Answer::absent(provenance, freshness)),
        }
    }

    /// `trace`: return the symbols standing in `relation` to the subject `reference`, each optionally
    /// carrying its content at `detail`.
    ///
    /// `detail` never changes which results are returned or their order — `None` and
    /// `Some(Detail::Location)` both mean "no content field" (the location is already on every row);
    /// any other detail projects content onto each row, as described on [`TraceItem`].
    pub fn trace(
        &self,
        reference: &str,
        relation: TraceRelation,
        detail: Option<Detail>,
        max_lines: Option<usize>,
    ) -> Result<Answer<TraceItem>, QueryError> {
        let (provenance, freshness) = self.provenance_and_freshness()?;
        let subject = match self.resolve(reference)? {
            Resolution::Unique(row) => row,
            Resolution::Ambiguous(rows) => {
                let views = rows.iter().map(symbol_view).collect();
                return Ok(Answer::ambiguous(views, provenance, freshness));
            }
            Resolution::None => return Ok(Answer::absent(provenance, freshness)),
        };

        let items: Vec<TraceItem> = match relation {
            TraceRelation::Contains => self
                .store
                .contains(&subject.canonical_id)?
                .into_iter()
                .filter_map(|id| self.store.symbol(&id).ok().flatten())
                .map(|row| -> Result<TraceItem, QueryError> {
                    let CappedContent {
                        content,
                        content_truncated,
                    } = projected_content(&row, detail, max_lines);
                    let location = location_of(self.store, &row)?;
                    Ok(TraceItem::symbol(
                        symbol_view(&row),
                        location,
                        content,
                        content_truncated,
                    ))
                })
                .collect::<Result<_, _>>()?,
            TraceRelation::Containers => self
                .store
                .containers(&subject.canonical_id)?
                .into_iter()
                .filter_map(|id| self.store.symbol(&id).ok().flatten())
                .map(|row| -> Result<TraceItem, QueryError> {
                    let CappedContent {
                        content,
                        content_truncated,
                    } = projected_content(&row, detail, max_lines);
                    let location = location_of(self.store, &row)?;
                    Ok(TraceItem::symbol(
                        symbol_view(&row),
                        location,
                        content,
                        content_truncated,
                    ))
                })
                .collect::<Result<_, _>>()?,
            TraceRelation::References => {
                let occs = self.store.references_of(&subject.canonical_id)?;
                let mut items = Vec::with_capacity(occs.len());
                for occ in occs {
                    let CappedContent {
                        content,
                        content_truncated,
                    } = self.reference_content(&occ.document_path, occ.enclosing_id.as_ref(), detail, max_lines)?;
                    items.push(TraceItem::reference(&subject, occ, None, content, content_truncated));
                }
                items
            }
            // The `tests` relation is the reverse-reference traversal filtered at the
            // enclosing-declaration grain, preserving the `references` ordering: a site counts
            // exactly when the declaration it is attributed to is classified test code, and each
            // kept site carries that classification's rule as provenance.
            TraceRelation::Tests => {
                let occs = self.store.references_of(&subject.canonical_id)?;
                let mut items = Vec::with_capacity(occs.len());
                for occ in occs {
                    let Some(rule) = self.attributed_test_rule(&occ)? else {
                        continue;
                    };
                    let CappedContent {
                        content,
                        content_truncated,
                    } = self.reference_content(&occ.document_path, occ.enclosing_id.as_ref(), detail, max_lines)?;
                    items.push(TraceItem::reference(
                        &subject,
                        occ,
                        Some(rule),
                        content,
                        content_truncated,
                    ));
                }
                items
            }
            TraceRelation::Importers => self
                .store
                .edge_sources(EdgeKind::Imports, &subject.canonical_id)?
                .into_iter()
                .filter_map(|id| self.store.symbol(&id).ok().flatten())
                .map(|row| -> Result<TraceItem, QueryError> {
                    let CappedContent {
                        content,
                        content_truncated,
                    } = projected_content(&row, detail, max_lines);
                    let location = location_of(self.store, &row)?;
                    Ok(TraceItem::symbol(
                        symbol_view(&row),
                        location,
                        content,
                        content_truncated,
                    ))
                })
                .collect::<Result<_, _>>()?,
            TraceRelation::Implementers | TraceRelation::Implements => self
                .hierarchy_relatives(&subject.canonical_id, relation == TraceRelation::Implements)?
                .into_iter()
                .filter_map(|id| self.store.symbol(&id).ok().flatten())
                .map(|row| -> Result<TraceItem, QueryError> {
                    let CappedContent {
                        content,
                        content_truncated,
                    } = projected_content(&row, detail, max_lines);
                    let location = location_of(self.store, &row)?;
                    Ok(TraceItem::symbol(
                        symbol_view(&row),
                        location,
                        content,
                        content_truncated,
                    ))
                })
                .collect::<Result<_, _>>()?,
        };

        let answer = if items.is_empty() {
            Answer::empty(provenance, freshness)
        } else {
            Answer::found(items, provenance, freshness)
        };
        let answer = match relation {
            TraceRelation::References => {
                let (calls, uses) = self.reference_groups(&subject)?;
                answer
                    .with_reference_groups(calls, uses)
                    .with_override_relations(self.override_relations(&subject)?)
                    .with_empty_scope(EmptyScope::References)
            }
            TraceRelation::Importers => answer.with_empty_scope(EmptyScope::Importers),
            TraceRelation::Implements | TraceRelation::Implementers => {
                answer.with_empty_scope(EmptyScope::Implementations)
            }
            _ => answer,
        };
        // Every `tests` answer — found and empty alike — carries the structural heuristic-grade
        // marker: an empty answer asserts only that no convention-classified site was found, never
        // that nothing tests the subject.
        if relation == TraceRelation::Tests {
            Ok(answer.convention_classified())
        } else {
            Ok(answer)
        }
    }

    /// The override disclosure of a `references` subject: for a method, the methods that override it
    /// and the methods it overrides, each transitively, with their resolved reference totals. `None`
    /// for a subject of any other kind. The commands are filled by the caller, which knows the store.
    fn override_relations(&self, subject: &SymbolRow) -> Result<Option<OverrideRelations>, QueryError> {
        if subject.kind != "method" {
            return Ok(None);
        }
        Ok(Some(OverrideRelations {
            overridden_by: self.override_part(&subject.canonical_id, OverrideDirection::OverriddenBy)?,
            overrides: self.override_part(&subject.canonical_id, OverrideDirection::Overrides)?,
            subject: subject.canonical_id.clone(),
        }))
    }

    /// Walk `overrides` edges from `start` in `direction` to a fixed point; the visited set holds
    /// `start`, so a cycle never counts the subject.
    fn override_part(&self, start: &CanonicalId, direction: OverrideDirection) -> Result<OverridePart, QueryError> {
        let mut visited = std::collections::BTreeSet::from([start.clone()]);
        let mut frontier = vec![start.clone()];
        let mut references = 0;
        while let Some(id) = frontier.pop() {
            let next = match direction {
                OverrideDirection::Overrides => self.store.edge_targets(EdgeKind::Overrides, &id)?,
                OverrideDirection::OverriddenBy => self.store.edge_sources(EdgeKind::Overrides, &id)?,
            };
            for method in next {
                if visited.insert(method.clone()) {
                    references += self.store.count_references_of(&method)?;
                    frontier.push(method);
                }
            }
        }
        Ok(OverridePart {
            methods: visited.len() - 1,
            references,
            command: None,
        })
    }

    /// The symbols joined to `id` by a hierarchy edge: the sources of the `type_hierarchy` and
    /// `overrides` edges that reach it, or with `forward` their targets, sorted and deduplicated by
    /// canonical identity. A subject has edges of only one of the two kinds.
    fn hierarchy_relatives(&self, id: &CanonicalId, forward: bool) -> rusqlite::Result<Vec<CanonicalId>> {
        let mut relatives = Vec::new();
        for kind in [EdgeKind::TypeHierarchy, EdgeKind::Overrides] {
            relatives.extend(if forward {
                self.store.edge_targets(kind, id)?
            } else {
                self.store.edge_sources(kind, id)?
            });
        }
        relatives.sort();
        relatives.dedup();
        Ok(relatives)
    }

    /// `dependents`: the impact assessment for the subject `reference` — the symbols that depend on
    /// it, directly or transitively, to `depth`.
    ///
    /// Detailed results run to the requested depth; each carries the dependent symbol, the connecting
    /// edge kind, its hop distance, its location, and (when `detail` requests it) the dependent's own
    /// content. Dependents deeper than the bound are reported in aggregate — counts by edge kind
    /// and distance, never carrying content — up to the internal horizon, and the answer always
    /// discloses whether reach ends within the bound, extends beyond it, or is itself cut off at the
    /// horizon. A subject with no dependents is typed absence (`Empty`), not a failure.
    pub fn dependents(
        &self,
        reference: &str,
        depth: u32,
        detail: Option<Detail>,
        max_lines: Option<usize>,
        order: OrderMode,
    ) -> Result<Answer<DependentsReport>, QueryError> {
        let (provenance, freshness) = self.provenance_and_freshness()?;
        let subject = match self.resolve(reference)? {
            Resolution::Unique(row) => row,
            Resolution::Ambiguous(rows) => {
                let views = rows.iter().map(symbol_view).collect();
                return Ok(Answer::ambiguous(views, provenance, freshness));
            }
            Resolution::None => return Ok(Answer::absent(provenance, freshness)),
        };

        let mut rows = self.store.dependents(&subject.canonical_id, DEPENDENTS_HORIZON)?;
        if rows.is_empty() {
            return Ok(Answer::empty(provenance, freshness).with_empty_scope(EmptyScope::Dependents));
        }
        self.order_dependent_rows(&mut rows, order)?;

        let report = self.dependents_report(&rows, depth, detail, max_lines)?;
        Ok(Answer::found(vec![report], provenance, freshness).with_empty_scope(EmptyScope::Dependents))
    }

    /// `find`: return every symbol whose name contains `fragment`, matched case-insensitively,
    /// independent of exact reference resolution. A fragment matching no symbol is typed absence.
    pub fn find(&self, fragment: &str) -> Result<Answer<FindItem>, QueryError> {
        let (provenance, freshness) = self.provenance_and_freshness()?;
        let rows = self.store.symbols_by_fragment(fragment)?;
        if rows.is_empty() {
            return Ok(Answer::absent(provenance, freshness));
        }
        let items = rows
            .iter()
            .map(|row| {
                Ok(FindItem {
                    symbol: symbol_view(row),
                    location: location_of(self.store, row)?,
                })
            })
            .collect::<Result<Vec<_>, QueryError>>()?;
        Ok(Answer::found(items, provenance, freshness))
    }

    /// Render a symbol at a detail level, returning the content windowed to the lines
    /// `[from, from + max_lines)` (1-based). Every content-bearing detail passes through the single
    /// [`window_content`] cap point; a `location` detail carries no content, so the window is
    /// irrelevant to it.
    fn detail_of(
        &self,
        row: &SymbolRow,
        detail: Detail,
        max_lines: Option<usize>,
        from: usize,
    ) -> Result<SymbolDetail, QueryError> {
        let view = symbol_view(row);
        let (payload, content_lines, content_truncated) = match detail {
            Detail::Location => (
                DetailPayload::Location {
                    location: location_of(self.store, row)?,
                },
                None,
                false,
            ),
            Detail::Signature => {
                let WindowedContent {
                    content: signature,
                    content_lines,
                    content_truncated,
                } = window_content(row.signature_text.clone(), from, max_lines);
                (DetailPayload::Signature { signature }, content_lines, content_truncated)
            }
            Detail::Interface => {
                let WindowedContent {
                    content: interface,
                    content_lines,
                    content_truncated,
                } = window_content(row.interface_text.clone(), from, max_lines);
                (DetailPayload::Interface { interface }, content_lines, content_truncated)
            }
            Detail::Body => {
                let WindowedContent {
                    content: body,
                    content_lines,
                    content_truncated,
                } = window_content(row.span_text.clone(), from, max_lines);
                (DetailPayload::Body { body }, content_lines, content_truncated)
            }
        };
        Ok(SymbolDetail {
            symbol: view,
            payload,
            content_lines,
            content_truncated,
        })
    }

    /// The `test_rule` of the declaration a reference site is attributed to: its enclosing
    /// declaration (`enclosing_id`), or the document's module when the site attributes to the
    /// module itself — the same fallback the detail projection uses. `None` means the attributed
    /// declaration is not classified test code.
    fn attributed_test_rule(&self, occ: &OccurrenceRow) -> Result<Option<String>, QueryError> {
        let row = match occ.enclosing_id.as_ref() {
            Some(id) => self.store.symbol(id)?,
            None => self.store.module_of_document(&occ.document_path)?,
        };
        Ok(row.and_then(|r| r.test_rule))
    }

    /// The two groups a `references` answer carries beside its results: the unresolved calls named like
    /// the subject (its display name's last component, after the final `::` or `.`) and the refused
    /// uses linked to it. Both are whole here; the shared pagination step caps them.
    fn reference_groups(&self, subject: &SymbolRow) -> Result<(UnresolvedCalls, UnconfirmedUses), QueryError> {
        let name = subject
            .display_name
            .rsplit(['.', ':'])
            .next()
            .unwrap_or(&subject.display_name);
        let calls: Vec<UnresolvedCallView> = self
            .store
            .unresolved_calls_named(name)?
            .into_iter()
            .map(|call| UnresolvedCallView {
                receiver_shortened: call.receiver.as_ref().map(|_| call.receiver_shortened),
                receiver: call.receiver,
                location: Location {
                    document_path: call.document_path,
                    span_start: call.span.0,
                    span_end: call.span.1,
                    line_column: call.line_column.into(),
                    name: None,
                },
                enclosing: call.enclosing_id,
            })
            .collect();
        let uses: Vec<UnconfirmedUse> = self
            .store
            .unconfirmed_uses_of(&subject.canonical_id)?
            .into_iter()
            .map(unconfirmed_use)
            .collect();
        Ok((
            UnresolvedCalls {
                name: name.to_string(),
                total: calls.len(),
                truncated: false,
                calls,
            },
            UnconfirmedUses {
                total: uses.len(),
                truncated: false,
                uses,
            },
        ))
    }

    /// The content for a `references` row at `detail`, capped at `max_lines`: the content of the
    /// declaration the reference site is attributed to (`enclosing_id`), or, when the site attributes
    /// to the module/file itself (`enclosing_id` is `None`), the content of that document's module
    /// symbol.
    fn reference_content(
        &self,
        document_path: &str,
        enclosing_id: Option<&CanonicalId>,
        detail: Option<Detail>,
        max_lines: Option<usize>,
    ) -> Result<CappedContent, QueryError> {
        let Some(detail) = detail else {
            return Ok(CappedContent::default());
        };
        if detail == Detail::Location {
            return Ok(CappedContent::default());
        }
        let row = match enclosing_id {
            Some(id) => self.store.symbol(id)?,
            None => self.store.module_of_document(document_path)?,
        };
        match row {
            Some(row) => Ok(projected_content(&row, Some(detail), max_lines)),
            None => Ok(CappedContent::default()),
        }
    }

    /// Apply the order selector to a dependents walk's rows.
    ///
    /// `Unranked` keeps the store's own `(distance, kind order, identity)` order untouched.
    /// `Ranked` recomputes global rank over the projected graph and re-sorts to `(distance, rank
    /// descending, kind order, identity)`: distance stays primary, importance breaks ties within a
    /// layer, and the trailing structural keys keep the sort total under exact score ties. Rank
    /// values compare via IEEE total order, and the rank itself is deterministic (fixed iteration
    /// and summation order), so identical inputs always order identically. Ordering never changes
    /// which rows are present. A row absent from the projection ranks as zero — the projection
    /// spans every in-workspace symbol, and only in-workspace symbols appear as dependents, so the
    /// fallback is a safety net rather than an expected path.
    fn order_dependent_rows(&self, rows: &mut [DependentRow], order: OrderMode) -> Result<(), QueryError> {
        // No rows, nothing to order: an empty walk (an impact over a seedless diff) never pays for
        // a whole-graph rank it cannot use.
        if order == OrderMode::Unranked || rows.is_empty() {
            return Ok(());
        }
        let projection = self.store.rank_projection()?;
        let scores = rank::global_rank(&projection);
        let rank_of: std::collections::HashMap<&str, f64> = projection
            .nodes
            .iter()
            .zip(scores.iter().copied())
            .map(|(id, score)| (id.as_str(), score))
            .collect();
        rows.sort_by(|a, b| {
            let rank_a = rank_of.get(a.id.as_str()).copied().unwrap_or(0.0);
            let rank_b = rank_of.get(b.id.as_str()).copied().unwrap_or(0.0);
            a.depth
                .cmp(&b.depth)
                .then_with(|| rank_b.total_cmp(&rank_a))
                .then_with(|| a.kind.order().cmp(&b.kind.order()))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(())
    }

    /// Project an ordered dependents walk into the report a caller answers with.
    ///
    /// Split at the depth bound: detailed rows up to the bound (in the order `rows` already carries),
    /// aggregate counts by (distance, kind) beyond it. `cut_at_horizon` is computed independently of
    /// that split: a dependent at the horizon depth means deeper reach may exist unexplored,
    /// regardless of whether that row is detailed or aggregated, so it must not depend on
    /// `depth < DEPENDENTS_HORIZON` to be observed.
    ///
    /// `detail` requests the dependent's own content on the detailed rows; passing `None`
    /// projects location-only rows, which is what a multi-seed walk answers with.
    fn dependents_report(
        &self,
        rows: &[DependentRow],
        depth: u32,
        detail: Option<Detail>,
        max_lines: Option<usize>,
    ) -> Result<DependentsReport, QueryError> {
        let mut detailed = Vec::new();
        let mut aggregate: std::collections::BTreeMap<(u32, DependencyKind), u64> = std::collections::BTreeMap::new();
        let mut beyond_exists = false;
        let mut cut_at_horizon = false;
        for r in rows {
            if r.depth >= DEPENDENTS_HORIZON {
                cut_at_horizon = true;
            }
            if r.depth <= depth {
                let Some(row) = self.store.symbol(&r.id)? else {
                    // NOT NULL foreign keys tie every edge to a symbol row, so a miss here means the
                    // store's invariant was violated, not a legitimate absence.
                    return Err(QueryError::MissingSymbol(r.id.clone()));
                };
                let CappedContent {
                    content,
                    content_truncated,
                } = projected_content(&row, detail, max_lines);
                detailed.push(DependentItem {
                    content,
                    content_truncated,
                    symbol: symbol_view(&row),
                    kind: r.kind,
                    distance: r.depth,
                    location: location_of(self.store, &row)?,
                });
            } else {
                beyond_exists = true;
                *aggregate.entry((r.depth, r.kind)).or_insert(0) += 1;
            }
        }

        // Precedence: a horizon cut is disclosed first — it means the walk itself stopped early, so
        // "ends within bound" or "beyond bound" would both overstate confidence in the reach shown.
        let disclosure = if cut_at_horizon {
            HorizonDisclosure::CutAtHorizon
        } else if beyond_exists {
            HorizonDisclosure::BeyondBound
        } else {
            HorizonDisclosure::EndsWithinBound
        };

        let beyond_bound = aggregate
            .into_iter()
            .map(|((distance, kind), count)| AggregateCount { kind, distance, count })
            .collect();

        Ok(DependentsReport {
            depth_bound: depth,
            horizon: DEPENDENTS_HORIZON,
            disclosure,
            detail: detailed,
            beyond_bound,
        })
    }
}

/// A symbol retrieved at a detail level.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SymbolDetail {
    /// The symbol's identity and name.
    pub symbol: SymbolView,
    /// The detail payload.
    pub payload: DetailPayload,
    /// The line window the content covers, disclosed only when the content is windowed or truncated
    /// (i.e. it is not the whole text at that detail); absent when the whole content is returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_lines: Option<ContentLines>,
    /// Whether the payload's content is a proper subset of the whole text at that detail — the window did not
    /// cover it end to end (`--from` past line 1, or `--max-lines` cut the tail).
    #[serde(skip_serializing_if = "is_false")]
    pub content_truncated: bool,
}

/// The payload of a `get` at a chosen detail.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "detail", rename_all = "snake_case")]
pub enum DetailPayload {
    /// The definition location.
    Location {
        /// The definition location, or `None` for an external symbol with no source here.
        location: Option<Location>,
    },
    /// The signature (declaration without the body).
    Signature {
        /// The signature text, or `None` when the symbol has no persisted span.
        signature: Option<String>,
    },
    /// The signature together with the symbol's own documentation.
    Interface {
        /// The interface text, or `None` when the symbol has no persisted span.
        interface: Option<String>,
    },
    /// The full source body.
    Body {
        /// The exact span text, or `None` when the symbol has no persisted span.
        body: Option<String>,
    },
}

/// An item returned by `trace`: either a related symbol or a reference occurrence, each optionally
/// carrying content projected at the requested detail (`None` when no detail was requested, or
/// when the row carries no content at that detail).
///
/// A `Symbol` row projects its own content; a `Reference` row projects the content of the declaration
/// its site is attributed to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "item", rename_all = "snake_case")]
pub enum TraceItem {
    /// A symbol standing in the relation (containers / contains / importers / implementers).
    Symbol {
        /// The related symbol's identity and name.
        #[serde(flatten)]
        symbol: SymbolView,
        /// The symbol's own definition location, absent for an external symbol with no source in
        /// this workspace.
        #[serde(skip_serializing_if = "Option::is_none")]
        location: Option<Location>,
        /// The symbol's own content at the requested detail.
        #[serde(skip_serializing_if = "Option::is_none")]
        content: Option<String>,
        /// Whether that content was truncated by the `--max-lines` bound.
        #[serde(skip_serializing_if = "is_false")]
        content_truncated: bool,
    },
    /// A reference site of the subject (references).
    Reference {
        /// The referenced subject.
        subject: SymbolView,
        /// The location of the reference.
        location: Location,
        /// The enclosing declaration the reference is attributed to, if any.
        enclosing: Option<CanonicalId>,
        /// The convention rule that classified the attributed declaration as test code — per-site
        /// provenance on a `tests` answer. Absent on a `references` answer, so its shape is
        /// unchanged.
        #[serde(skip_serializing_if = "Option::is_none")]
        test_rule: Option<String>,
        /// The content of the declaration the site is attributed to, at the requested detail.
        #[serde(skip_serializing_if = "Option::is_none")]
        content: Option<String>,
        /// Whether that content was truncated by the `--max-lines` bound.
        #[serde(skip_serializing_if = "is_false")]
        content_truncated: bool,
    },
}

impl TraceItem {
    fn symbol(view: SymbolView, location: Option<Location>, content: Option<String>, content_truncated: bool) -> Self {
        TraceItem::Symbol {
            symbol: view,
            location,
            content,
            content_truncated,
        }
    }

    fn reference(
        subject: &SymbolRow,
        occ: OccurrenceRow,
        test_rule: Option<String>,
        content: Option<String>,
        content_truncated: bool,
    ) -> Self {
        TraceItem::Reference {
            subject: symbol_view(subject),
            location: Location {
                document_path: occ.document_path,
                span_start: occ.span.0,
                span_end: occ.span.1,
                line_column: occ.line_column.into(),
                name: None,
            },
            enclosing: occ.enclosing_id,
            test_rule,
            content,
            content_truncated,
        }
    }
}

/// One symbol returned by `find`: its identity and name, plus its definition location, when it has
/// one (`None` for an external symbol with no source in this workspace).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FindItem {
    /// The matched symbol's identity and name.
    #[serde(flatten)]
    pub symbol: SymbolView,
    /// The symbol's definition location, or `None` for an external symbol.
    pub location: Option<Location>,
}

/// One detailed dependent in an impact answer: the depending symbol, the kind of dependency edge
/// that connected it, its hop distance from the subject, its definition location, and (when
/// requested) its own content at the requested detail.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DependentItem {
    /// The dependent symbol's identity and name.
    pub symbol: SymbolView,
    /// The connecting dependency edge kind (`uses`, `imports`, or `type_hierarchy`).
    pub kind: DependencyKind,
    /// The hop distance from the subject (the shortest, when several paths exist).
    pub distance: u32,
    /// The dependent's definition location, or `None` for an external symbol with no source here.
    pub location: Option<Location>,
    /// The dependent's own content at the requested detail, absent when no detail was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    /// Whether that content was truncated by the `--max-lines` bound.
    #[serde(skip_serializing_if = "is_false")]
    pub content_truncated: bool,
}

/// An aggregate count of dependents beyond the requested depth: how many were reached at a given
/// distance through a given edge kind.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AggregateCount {
    /// The connecting dependency edge kind.
    pub kind: DependencyKind,
    /// The hop distance the count is for.
    pub distance: u32,
    /// How many dependents were reached at that distance through that kind.
    pub count: u64,
}

/// How far the dependency network extends relative to the requested depth — the honest horizon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HorizonDisclosure {
    /// No reach extends beyond the detailed results: the impact is fully shown.
    EndsWithinBound,
    /// Reach extends past the requested depth; the deeper dependents are fully aggregated within the
    /// internal horizon.
    BeyondBound,
    /// The aggregate itself is bounded: the walk reached the internal horizon, so dependents deeper
    /// than the horizon exist unseen — the reported reach is a floor, not the total.
    CutAtHorizon,
}

/// A depth-bounded impact answer: detailed dependents up to the requested depth, aggregate counts of
/// the deeper reach, and the horizon disclosure that keeps "the query stopped here" distinct from
/// "the impact ends here."
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DependentsReport {
    /// The requested depth bound the detailed results run to.
    pub depth_bound: u32,
    /// The internal horizon the aggregate itself is bounded by.
    pub horizon: u32,
    /// How the reach relates to the bound and the horizon.
    pub disclosure: HorizonDisclosure,
    /// The detailed dependents at distance ≤ the bound, ordered by (distance, kind, identity).
    pub detail: Vec<DependentItem>,
    /// Aggregate counts of dependents beyond the bound, by (distance, kind).
    pub beyond_bound: Vec<AggregateCount>,
}

/// Which side of a method's `overrides` edges a walk follows.
#[derive(Debug, Clone, Copy)]
enum OverrideDirection {
    /// The methods the subject overrides.
    Overrides,
    /// The methods that override the subject.
    OverriddenBy,
}

/// Build the identity+name view of a symbol.
fn symbol_view(row: &SymbolRow) -> SymbolView {
    SymbolView {
        canonical_id: row.canonical_id.clone(),
        name: row.display_name.clone(),
        kind: row.kind.clone(),
        external: row.class == PersistedClass::External,
    }
}

/// The answer view of a refused use: candidates for a duplicate-ambiguous one, found text for any
/// other kind.
fn unconfirmed_use(row: UnconfirmedUseRow) -> UnconfirmedUse {
    let UnconfirmedUseRow {
        discrepancy,
        mut candidates,
    } = row;
    let location = discrepancy.span.map(|(span_start, span_end)| Location {
        document_path: discrepancy.document_path.clone(),
        span_start,
        span_end,
        line_column: discrepancy.line_column.into(),
        name: None,
    });
    if discrepancy.outcome == "duplicate_ambiguous" {
        let total = candidates.len();
        candidates.truncate(UNCONFIRMED_CANDIDATES_MAX);
        UnconfirmedUse {
            document_path: discrepancy.document_path,
            location,
            candidates_shortened: Some(candidates.len() < total),
            candidates_total: Some(total),
            candidates: Some(candidates),
            found_text: None,
            found_text_shortened: None,
            reason: discrepancy.outcome,
        }
    } else {
        UnconfirmedUse {
            document_path: discrepancy.document_path,
            location,
            candidates: None,
            candidates_total: None,
            candidates_shortened: None,
            found_text_shortened: discrepancy
                .found_text
                .as_ref()
                .map(|_| discrepancy.found_text_shortened),
            found_text: discrepancy.found_text,
            reason: discrepancy.outcome,
        }
    }
}

/// The definition location of a symbol, if it has a definition span: the span, and the position of
/// the symbol's name read from its stored definition occurrence. A document's own module, which has
/// a span and no header end, carries no name position.
fn location_of(store: &GraphStore, row: &SymbolRow) -> Result<Option<Location>, QueryError> {
    let (Some(doc), Some((start, end))) = (&row.document_path, row.span) else {
        return Ok(None);
    };
    let name = match row.header_end {
        Some(_) => store.name_position_of(row)?.map(|name| NameLocation {
            span_start: name.span.0,
            span_end: name.span.1,
            line_column: name.line_column.into(),
        }),
        None => None,
    };
    Ok(Some(Location {
        document_path: doc.clone(),
        span_start: start,
        span_end: end,
        line_column: row.line_column.into(),
        name,
    }))
}

/// The content a `trace`/`dependents` row projects at `detail`, capped to its first `max_lines`
/// lines: `None` when no detail was requested or the requested detail is `Location` (the location is
/// already on every row), otherwise the row's persisted text at that detail — itself `None` for a
/// detail the row carries no content for (e.g. an external symbol). Trace rows are never windowed (they
/// start at line 1); every content-bearing path routes through the single [`cap_lines`] cap point.
fn projected_content(row: &SymbolRow, detail: Option<Detail>, max_lines: Option<usize>) -> CappedContent {
    let raw = match detail {
        None | Some(Detail::Location) => None,
        Some(Detail::Signature) => row.signature_text.clone(),
        Some(Detail::Interface) => row.interface_text.clone(),
        Some(Detail::Body) => row.span_text.clone(),
    };
    cap_lines(raw, max_lines)
}

/// Cap `text` to its first `max_lines` lines, reporting whether the tail was dropped. Lines are split
/// on `\n`, which never falls inside a multibyte UTF-8 code point (a `\n` byte cannot appear as a
/// continuation byte), so the cut is always on a line boundary and never splits a character. A `None`
/// bound, or content already within the bound, passes through untruncated. This is the row-content
/// cap point for `trace`/`dependents`; `get` windows content through [`window_content`].
fn cap_lines(text: Option<String>, max_lines: Option<usize>) -> CappedContent {
    match (text, max_lines) {
        (Some(text), Some(max)) => {
            let total = text.split('\n').count();
            if max == 0 || total <= max {
                CappedContent {
                    content: Some(text),
                    content_truncated: false,
                }
            } else {
                let kept = text.split('\n').take(max).collect::<Vec<_>>().join("\n");
                CappedContent {
                    content: Some(kept),
                    content_truncated: true,
                }
            }
        }
        (text, _) => CappedContent {
            content: text,
            content_truncated: false,
        },
    }
}

/// Row content after a line cap, and whether the cap dropped any of it.
#[derive(Debug, Default, PartialEq, Eq)]
struct CappedContent {
    content: Option<String>,
    content_truncated: bool,
}

/// Content windowed to a line range, the [`ContentLines`] disclosure of that range, and whether the
/// window left any of the content out.
#[derive(Debug, Default, PartialEq, Eq)]
struct WindowedContent {
    content: Option<String>,
    content_lines: Option<ContentLines>,
    content_truncated: bool,
}

/// The single content-window point for `get`: return the lines `[from, from + max_lines)` of `text`
/// (1-based `from`), with a `None` `max_lines` meaning "to the end." Alongside the windowed text it
/// returns the [`ContentLines`] disclosure (present only when the window is a proper subset of the
/// whole text) and whether the content was truncated (the window did not cover the whole text).
///
/// Lines split on `\n` and rejoin with `\n`, so taking the whole text reconstructs it byte-for-byte.
/// A `from` past the end of the content returns empty content with a disclosure naming the total line
/// count — a data-dependent outcome, not an error.
fn window_content(text: Option<String>, from: usize, max_lines: Option<usize>) -> WindowedContent {
    let Some(text) = text else {
        return WindowedContent::default();
    };
    let lines: Vec<&str> = text.split('\n').collect();
    let total = lines.len();
    let start = from;

    // Requested past the end: no lines to return, but the total is disclosed so a caller can recover.
    if start > total {
        let disclosure = ContentLines {
            start,
            end: start - 1,
            total,
        };
        return WindowedContent {
            content: Some(String::new()),
            content_lines: Some(disclosure),
            content_truncated: true,
        };
    }

    // `max_lines` of `None` (unbounded) or `0` both mean "to the end of the content."
    let count = match max_lines {
        None | Some(0) => total - (start - 1),
        Some(n) => n,
    };
    // Saturating: a caller-supplied `--max-lines` near `usize::MAX` must not overflow `start - 1 +
    // count`; the window simply reaches the end of the content.
    let end = (start - 1).saturating_add(count).min(total);
    let windowed = lines[(start - 1)..end].join("\n");
    let covers_whole = start == 1 && end == total;
    WindowedContent {
        content: Some(windowed),
        content_lines: (!covers_whole).then_some(ContentLines { start, end, total }),
        content_truncated: !covers_whole,
    }
}

/// Whether a truncation flag is unset — the `skip_serializing_if` predicate that keeps an untruncated
/// result's shape unchanged.
fn is_false(flag: &bool) -> bool {
    !*flag
}

#[cfg(test)]
mod tests {
    use super::{CappedContent, QueryError, WindowedContent, cap_lines, window_content};
    use crate::query::output::ContentLines;

    // _(Messages say what happened, why, what it means, and what to do)_ — a store failure whose own
    // text ends in a period passes through the wrapper without a doubled period or a repeated prefix.
    #[test]
    fn a_store_failure_composes_without_a_doubled_period() {
        let inner = rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::other(
                "unreadable value. Run `c10r build --force` to rebuild it.",
            )),
        );
        let message = QueryError::Store(inner).to_string();
        assert!(!message.contains(".."), "{message}");
        assert_eq!(message.matches("c10r could not read the index").count(), 1, "{message}");
        assert!(message.ends_with("to rebuild it."), "{message}");
    }

    // _(Content bounded with truncation disclosed — line cap)_ — a row-content cap keeps the first
    // `max_lines` lines and discloses the drop; the whole text passes through untouched otherwise.
    #[test]
    fn cap_lines_keeps_the_first_n_lines() {
        let text = || Some("one\ntwo\nthree\nfour".to_string());
        let whole = || CappedContent {
            content: text(),
            content_truncated: false,
        };
        assert_eq!(
            cap_lines(text(), Some(2)),
            CappedContent {
                content: Some("one\ntwo".to_string()),
                content_truncated: true,
            }
        );
        // A bound at or beyond the line count passes the text through untruncated.
        assert_eq!(cap_lines(text(), Some(4)), whole());
        assert_eq!(cap_lines(text(), Some(9)), whole());
        // No bound, or no content, passes through with no disclosure.
        assert_eq!(cap_lines(text(), None), whole());
        assert_eq!(cap_lines(None, Some(2)), CappedContent::default());
    }

    // _(Content bounded with truncation disclosed — UTF-8 safety)_ — splitting on `\n` never lands
    // inside a multibyte code point, so lines carrying multibyte characters survive the cap intact.
    #[test]
    fn cap_lines_preserves_multibyte_lines() {
        // Each line holds multibyte characters (é, 😀, 汉); a byte-based cut could split one, a
        // line-based cut cannot.
        let text = || Some("café\n😀 emoji\n汉字".to_string());
        assert_eq!(
            cap_lines(text(), Some(2)),
            CappedContent {
                content: Some("café\n😀 emoji".to_string()),
                content_truncated: true,
            },
            "the kept lines are byte-for-byte intact"
        );
        assert_eq!(
            cap_lines(text(), Some(3)),
            CappedContent {
                content: text(),
                content_truncated: false,
            }
        );
    }

    // _(Windowed content access on `get`)_ — the window is the lines `[from, from + max_lines)`, the
    // disclosure carries its position and the total, and the whole text carries neither.
    #[test]
    fn window_content_returns_the_requested_slice_and_discloses_it() {
        let text = || Some("l1\nl2\nl3\nl4\nl5".to_string());
        let whole = || WindowedContent {
            content: text(),
            content_lines: None,
            content_truncated: false,
        };

        // A middle window: three lines from line 2, truncated on both ends, position disclosed.
        assert_eq!(
            window_content(text(), 2, Some(3)),
            WindowedContent {
                content: Some("l2\nl3\nl4".to_string()),
                content_lines: Some(ContentLines {
                    start: 2,
                    end: 4,
                    total: 5,
                }),
                content_truncated: true,
            }
        );

        // The whole text (from line 1, unbounded): no disclosure, not truncated, byte-for-byte.
        assert_eq!(window_content(text(), 1, None), whole());
        // From line 1 with a bound covering everything is also the whole text.
        assert_eq!(window_content(text(), 1, Some(5)), whole());

        // A window reaching the end but starting past line 1 is truncated (it omits the head).
        assert_eq!(
            window_content(text(), 4, None),
            WindowedContent {
                content: Some("l4\nl5".to_string()),
                content_lines: Some(ContentLines {
                    start: 4,
                    end: 5,
                    total: 5,
                }),
                content_truncated: true,
            }
        );

        // Past the end: empty content, disclosure names the total line count, truncated.
        assert_eq!(
            window_content(text(), 9, Some(3)),
            WindowedContent {
                content: Some(String::new()),
                content_lines: Some(ContentLines {
                    start: 9,
                    end: 8,
                    total: 5,
                }),
                content_truncated: true,
            }
        );

        // No content passes through with no disclosure.
        assert_eq!(window_content(None, 1, Some(3)), WindowedContent::default());
    }

    // These two errors guard metadata a completed build always records, so no command reaches them;
    // their text is checked directly. Each says the index is damaged and that the query was not
    // answered, and names the forced build, since a plain build repairs nothing over unchanged sources.
    #[test]
    fn unreachable_damaged_store_errors_name_the_forced_build() {
        for error in [QueryError::MissingSemanticIndex, QueryError::MissingFragmentParameters] {
            let text = error.to_string();
            assert!(text.contains("damaged"), "{text}");
            assert!(text.contains("not answered"), "{text}");
            assert!(text.contains("c10r build --force"), "{text}");
        }
    }
}
