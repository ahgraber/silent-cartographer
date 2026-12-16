//! Code-graph tests: the guarded positional join, lossless persistence, enclosure, staleness,
//! reference attribution, and join-alignment accounting.

mod support;

use silent_cartographer::graph::join::AlignmentRule;
use silent_cartographer::graph::store::{
    DEPENDENTS_HORIZON, DependencyKind, EdgeKind, Freshness, GraphStore, PersistedClass, SymbolRow,
};
use silent_cartographer::graph::{content_hash, freshness, ingest};
use silent_cartographer::identity::{CanonicalId, Descriptor, DescriptorSegment, SegmentKind, WorkspaceId};
use silent_cartographer::semantic::model::{
    AnalyzerProvenance, BuildTarget, DuplicateGroup, EnvironmentFacts, ExtractedIndex, ExtractedOccurrence,
    ExtractedSymbol, OccurrenceRole, PositionEncoding, SourceDocument, SourceRange, SymbolClass, SymbolKind,
    TargetInventory, normalize,
};
use silent_cartographer::semantic::python_adapter::PythonIndexer;

use crate::support::{id_of_pkg, line_col, one_doc_index, one_occ_symbol, sources, ws};

/// The canonicalized workspace root a directly-ingested fixture store records. These stores are never
/// queried against a real filesystem root, so a stable stand-in keeps the recorded identity out of the
/// way of what each test is asserting.
const WS_ROOT: &str = "/test-ws";

/// Ingest the standard fixture into a fresh in-memory store, returning the store and identities.
fn ingest_fixture() -> GraphStore {
    let mut store = GraphStore::open_in_memory().unwrap();
    let index = support::fixture_index();
    let src = sources();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();
    store
}

/// The canonical identity of a fixture symbol by its descriptor segments.
fn id_of(segments: &[(&str, SegmentKind)]) -> CanonicalId {
    let segs: Vec<DescriptorSegment> = segments.iter().map(|(n, k)| DescriptorSegment::new(*n, *k)).collect();
    let descriptor = Descriptor::new("mycrate", segs);
    silent_cartographer::identity::project_one(&ws(), &descriptor)
}

fn client_id() -> CanonicalId {
    id_of(&[("net", SegmentKind::Module), ("Client", SegmentKind::Type)])
}

fn connect_id() -> CanonicalId {
    id_of(&[
        ("net", SegmentKind::Module),
        ("Client", SegmentKind::Type),
        ("connect", SegmentKind::Method),
    ])
}

fn open_id() -> CanonicalId {
    id_of(&[("net", SegmentKind::Module), ("open", SegmentKind::Method)])
}

fn module_id() -> CanonicalId {
    id_of(&[("net", SegmentKind::Module)])
}

// _(Deduplicated dependency edges)_ — an edge is a relation instance, unique on (kind, src, dst):
// repeated references from the same declaration to the same symbol collapse to one edge.
#[test]
fn edges_are_deduplicated() {
    let mut store = GraphStore::open_in_memory().unwrap();
    let index = support::fixture_index();
    let src = sources();

    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();
    let uses_first = store.edges(EdgeKind::Uses).unwrap();

    // `open` references `Client` twice (return type and `let c = Client`), yet exactly one `uses`
    // edge from `open` to `Client` persists — the per-site detail lives in the occurrences table.
    let open_to_client = uses_first
        .iter()
        .filter(|(s, d)| *s == open_id() && *d == client_id())
        .count();
    assert_eq!(
        open_to_client, 1,
        "repeated references collapse to one uses edge: {uses_first:?}"
    );

    // Every persisted uses edge is unique on (src, dst).
    let distinct: std::collections::HashSet<_> = uses_first.iter().collect();
    assert_eq!(
        distinct.len(),
        uses_first.len(),
        "no duplicate uses rows: {uses_first:?}"
    );
}

// _(Whole-build supersession)_ — a build over an existing same-version store wholly supersedes every
// derived table: rebuilding the identical index leaves byte-identical symbol, occurrence, and edge
// rows (no accumulation), and a symbol absent from the next index leaves no stale row behind.
#[test]
fn rebuilding_over_the_same_store_supersedes_all_derived_rows() {
    let snapshot = |store: &GraphStore| {
        let names = ["net", "Client", "connect", "disconnect", "open"];
        let mut symbols = Vec::new();
        let mut occurrences = Vec::new();
        for name in names {
            for row in store.symbols_by_shortname(name).unwrap() {
                occurrences.extend(store.occurrences_of(&row.canonical_id).unwrap());
                symbols.push(row);
            }
        }
        let mut edges = Vec::new();
        for kind in [
            EdgeKind::Contains,
            EdgeKind::Uses,
            EdgeKind::Imports,
            EdgeKind::TypeHierarchy,
        ] {
            for (src, dst) in store.edges(kind).unwrap() {
                edges.push((kind.tag().to_string(), src, dst));
            }
        }
        (symbols, occurrences, edges)
    };

    let mut store = GraphStore::open_in_memory().unwrap();
    let index = support::fixture_index();
    let src = sources();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();
    let first = snapshot(&store);
    assert!(
        !first.0.is_empty() && !first.1.is_empty() && !first.2.is_empty(),
        "sanity: the first build produced symbol, occurrence, and edge rows"
    );

    // Second build of the identical index over the same store: every derived row is superseded,
    // not accumulated — equal counts AND equal content.
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();
    let second = snapshot(&store);
    assert_eq!(first.0, second.0, "symbol rows are identical after a rebuild");
    assert_eq!(first.1, second.1, "occurrence rows are identical after a rebuild");
    assert_eq!(first.2, second.2, "edge rows are identical after a rebuild");
    // `first.0 == second.0` already covers every `SymbolRow` field, including the tier columns; call
    // the tier columns out explicitly, with a sanity check that they were actually populated (not
    // vacuously equal because both builds produced only `None`).
    assert!(
        first.0.iter().any(|r| r.signature_text.is_some()),
        "sanity: the first build populated signature tiers"
    );
    fn tiers(rows: &[SymbolRow]) -> Vec<(&CanonicalId, &Option<String>, &Option<String>)> {
        rows.iter()
            .map(|r| (&r.canonical_id, &r.signature_text, &r.interface_text))
            .collect()
    }
    assert_eq!(
        tiers(&first.0),
        tiers(&second.0),
        "signature and interface tiers are identical after a rebuild"
    );

    // Staleness clearing, not just dedup: a symbol present only in the earlier index is absent after
    // a build of an index without it.
    let mut smaller = support::fixture_index();
    smaller.symbols.retain(|s| s.terminal_name() != Some("disconnect"));
    ingest(&mut store, &ws(), Some(WS_ROOT), &smaller, &src).unwrap();
    assert!(
        store.symbols_by_shortname("disconnect").unwrap().is_empty(),
        "the vanished symbol's row is superseded away, not left stale"
    );
    assert!(
        !store.symbols_by_shortname("connect").unwrap().is_empty(),
        "symbols still in the index persist"
    );
}

// _(Declaration-level dependency edges (uses) — call branch)_ — a function calling another yields a
// `uses` edge from caller to callee.
#[test]
fn call_yields_a_uses_edge() {
    let store = ingest_fixture();
    // `open` calls `connect` inside its closure body.
    let uses = store.edges(EdgeKind::Uses).unwrap();
    assert!(uses.contains(&(open_id(), connect_id())), "open uses connect: {uses:?}");
}

// _(Declaration-level dependency edges (uses) — reference-grade branch)_ — a function that only
// mentions a type in its body (never calling it) still yields a `uses` edge to that type.
#[test]
fn type_mention_yields_a_uses_edge() {
    let store = ingest_fixture();
    // `open` mentions `Client` as its return type and constructs it — no method call — yet uses it.
    let uses = store.edges(EdgeKind::Uses).unwrap();
    assert!(
        uses.contains(&(open_id(), client_id())),
        "open uses Client by type mention: {uses:?}"
    );
}

// _(Declaration-level dependency edges (uses) — refusal guard)_ — an occurrence the join refused
// contributes no dependency edge: edges derive exclusively from aligned occurrences.
#[test]
fn refused_occurrence_contributes_no_dependency_edge() {
    // `caller` is a function; `beta` (external) has a reference occurrence inside caller's body that
    // points at a token spelling `x`, not `beta` → refused. No uses edge may derive from it.
    let source = "fn caller() { let x = 1; }\n";
    let x_pos = source.find("x =").unwrap();
    let (xl, xc) = line_col(source, x_pos);
    let caller_pos = source.find("caller").unwrap();
    let (cl, cc) = line_col(source, caller_pos);
    let caller = one_occ_symbol(
        "c",
        &[("caller", SegmentKind::Method)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(cl, cc, cl, cc + 6),
        OccurrenceRole::Definition,
    );
    let beta = one_occ_symbol(
        "thirdparty",
        &[("beta", SegmentKind::Method)],
        SymbolKind::Function,
        SymbolClass::External,
        "m.rs",
        SourceRange::new(xl, xc, xl, xc + 1),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![caller, beta]),
        &src,
    )
    .unwrap();
    assert_eq!(acc.text_mismatch, 1, "the drifted reference is refused");
    assert!(
        store.edges(EdgeKind::Uses).unwrap().is_empty(),
        "a refused occurrence derives no uses edge"
    );
}

// _(Module-level dependency edges (imports))_ — a use statement at module scope yields an `imports`
// edge from the module to the named symbol.
#[test]
fn use_statement_yields_an_imports_edge() {
    // A module `thing` with `use thing::Thing;` at module scope.
    let source = "\
mod thing {
    pub struct Thing;
}
use thing::Thing;
";
    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "m.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![
            ExtractedSymbol {
                descriptor: Some(Descriptor::new(
                    "c",
                    vec![DescriptorSegment::new("thing", SegmentKind::Module)],
                )),
                kind: SymbolKind::Module,
                class: SymbolClass::InWorkspace,
                occurrences: vec![ExtractedOccurrence {
                    document_path: "m.rs".to_string(),
                    range: SourceRange::new(0, 4, 0, 9),
                    role: OccurrenceRole::Definition,
                }],
            },
            ExtractedSymbol {
                descriptor: Some(Descriptor::new(
                    "c",
                    vec![
                        DescriptorSegment::new("thing", SegmentKind::Module),
                        DescriptorSegment::new("Thing", SegmentKind::Type),
                    ],
                )),
                kind: SymbolKind::Type,
                class: SymbolClass::InWorkspace,
                occurrences: vec![
                    ExtractedOccurrence {
                        document_path: "m.rs".to_string(),
                        range: SourceRange::new(1, 15, 1, 20),
                        role: OccurrenceRole::Definition,
                    },
                    ExtractedOccurrence {
                        document_path: "m.rs".to_string(),
                        range: SourceRange::new(3, 11, 3, 16),
                        role: OccurrenceRole::Reference,
                    },
                ],
            },
        ],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let module = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("c", vec![DescriptorSegment::new("thing", SegmentKind::Module)]),
    );
    let thing = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new(
            "c",
            vec![
                DescriptorSegment::new("thing", SegmentKind::Module),
                DescriptorSegment::new("Thing", SegmentKind::Type),
            ],
        ),
    );
    let imports = store.edges(EdgeKind::Imports).unwrap();
    assert!(
        imports.contains(&(module, thing)),
        "the module imports Thing via the use statement: {imports:?}"
    );
}

// _(Module-level dependency edges (imports) — crate-root/multi-document branch)_ — rust-analyzer
// emits one shared module symbol for every crate root (bin, lib, each `tests/*.rs` file), each with
// its own definition occurrence spanning its own document. A module-scope reference in EITHER
// document must resolve to a real importer and yield an `imports` edge, not just the first document
// `module_by_doc` happens to keep.
#[test]
fn shared_module_symbol_maps_to_every_document_it_defines() {
    // Two crate-root documents, `a.rs` and `b.rs`, both carrying a definition occurrence of the same
    // module symbol (module-span rule: the occurrence spans the whole document). Each document also
    // has a module-scope reference to its own external symbol.
    let source_a = "use ext::Alpha;";
    let source_b = "use ext::Beta;";
    let alpha_tok = source_a.find("Alpha").unwrap();
    let (al, ac) = line_col(source_a, alpha_tok);
    let beta_tok = source_b.find("Beta").unwrap();
    let (bl, bc) = line_col(source_b, beta_tok);

    let module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "c",
            vec![DescriptorSegment::new("root", SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            ExtractedOccurrence {
                document_path: "a.rs".to_string(),
                range: SourceRange::new(0, 0, 0, source_a.len() as u32),
                role: OccurrenceRole::Definition,
            },
            ExtractedOccurrence {
                document_path: "b.rs".to_string(),
                range: SourceRange::new(0, 0, 0, source_b.len() as u32),
                role: OccurrenceRole::Definition,
            },
        ],
    };
    let alpha = one_occ_symbol(
        "ext",
        &[("Alpha", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::External,
        "a.rs",
        SourceRange::new(al, ac, al, ac + 5),
        OccurrenceRole::Reference,
    );
    let beta = one_occ_symbol(
        "ext",
        &[("Beta", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::External,
        "b.rs",
        SourceRange::new(bl, bc, bl, bc + 4),
        OccurrenceRole::Reference,
    );

    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![
            SourceDocument {
                path: "a.rs".to_string(),
                encoding: PositionEncoding::Utf8,
            },
            SourceDocument {
                path: "b.rs".to_string(),
                encoding: PositionEncoding::Utf8,
            },
        ],
        symbols: vec![module, alpha, beta],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![
        ("a.rs".to_string(), source_a.to_string()),
        ("b.rs".to_string(), source_b.to_string()),
    ];
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let root = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("c", vec![DescriptorSegment::new("root", SegmentKind::Module)]),
    );
    let alpha_id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("ext", vec![DescriptorSegment::new("Alpha", SegmentKind::Type)]),
    );
    let beta_id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("ext", vec![DescriptorSegment::new("Beta", SegmentKind::Type)]),
    );

    let imports = store.edges(EdgeKind::Imports).unwrap();
    assert!(
        imports.contains(&(root.clone(), alpha_id)),
        "the module-scope reference in a.rs yields an imports edge: {imports:?}"
    );
    assert!(
        imports.contains(&(root, beta_id)),
        "the module-scope reference in b.rs yields an imports edge too, not silently dropped: {imports:?}"
    );
}

// _(Module-level dependency edges (imports) — boundary)_ — a reference inside a function yields a
// `uses` edge from the function and no `imports` edge from the containing module.
#[test]
fn reference_inside_a_function_is_not_an_import() {
    // The fixture's references all sit inside declarations (impl header, function body), never at
    // module scope, so no imports edge is derived.
    let store = ingest_fixture();
    assert!(
        store.edges(EdgeKind::Imports).unwrap().is_empty(),
        "function-body references produce uses edges, not imports"
    );
    // The connect reference produced a uses edge from open, confirming it was derived as a use.
    assert!(
        store
            .edges(EdgeKind::Uses)
            .unwrap()
            .contains(&(open_id(), connect_id()))
    );
}

/// Build a symbol whose occurrences are given as `(byte_pos, token_len, role)` against `source`,
/// used by the trait-implementation edge fixtures where a symbol both defines and is referenced in
/// an impl header. Byte positions map directly to zero-based `(line, col)` in single-byte sources.
fn sym_multi(
    package: &str,
    segments: &[(&str, SegmentKind)],
    kind: SymbolKind,
    class: SymbolClass,
    doc: &str,
    occs: &[(usize, usize, OccurrenceRole)],
    source: &str,
) -> ExtractedSymbol {
    let segs: Vec<DescriptorSegment> = segments.iter().map(|(n, k)| DescriptorSegment::new(*n, *k)).collect();
    let occurrences = occs
        .iter()
        .map(|(pos, len, role)| {
            let (l, c) = line_col(source, *pos);
            ExtractedOccurrence {
                document_path: doc.to_string(),
                range: SourceRange::new(l, c, l, c + *len as u32),
                role: *role,
            }
        })
        .collect();
    ExtractedSymbol {
        descriptor: Some(Descriptor::new(package, segs)),
        kind,
        class,
        occurrences,
    }
}

// _(Trait-implementation edges (type_hierarchy) — plain branch)_ — a workspace type implementing a
// workspace trait yields an edge from the type to the trait.
#[test]
fn plain_trait_impl_yields_type_hierarchy_edge() {
    let source = "\
trait Greet {}
struct Person;
impl Greet for Person {}
";
    let greet = sym_multi(
        "c",
        &[("Greet", SegmentKind::Type)],
        SymbolKind::Trait,
        SymbolClass::InWorkspace,
        "m.rs",
        &[
            (source.find("Greet").unwrap(), 5, OccurrenceRole::Definition),
            (source.rfind("Greet").unwrap(), 5, OccurrenceRole::Reference),
        ],
        source,
    );
    let person = sym_multi(
        "c",
        &[("Person", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        &[
            (source.find("Person").unwrap(), 6, OccurrenceRole::Definition),
            (source.rfind("Person").unwrap(), 6, OccurrenceRole::Reference),
        ],
        source,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![greet, person]),
        &src,
    )
    .unwrap();

    let greet_id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("c", vec![DescriptorSegment::new("Greet", SegmentKind::Type)]),
    );
    let person_id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("c", vec![DescriptorSegment::new("Person", SegmentKind::Type)]),
    );
    let edges = store.edges(EdgeKind::TypeHierarchy).unwrap();
    assert_eq!(
        edges,
        vec![(person_id, greet_id)],
        "the implementing type points at the trait: {edges:?}"
    );
}

// _(Trait-implementation edges (type_hierarchy) — generic branch)_ — a trait name carrying generic
// parameters resolves through the name-token occurrence.
#[test]
fn generic_trait_impl_yields_type_hierarchy_edge() {
    let source = "\
struct Detail;
struct Wrapper;
impl From<Detail> for Wrapper {}
";
    // `From` is external; its only occurrence is the name token inside `From<Detail>`.
    let from = sym_multi(
        "core",
        &[("convert", SegmentKind::Module), ("From", SegmentKind::Type)],
        SymbolKind::Trait,
        SymbolClass::External,
        "m.rs",
        &[(source.find("From").unwrap(), 4, OccurrenceRole::Reference)],
        source,
    );
    let wrapper = sym_multi(
        "c",
        &[("Wrapper", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        &[
            (source.find("Wrapper").unwrap(), 7, OccurrenceRole::Definition),
            (source.rfind("Wrapper").unwrap(), 7, OccurrenceRole::Reference),
        ],
        source,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![from, wrapper]),
        &src,
    )
    .unwrap();

    let from_id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new(
            "core",
            vec![
                DescriptorSegment::new("convert", SegmentKind::Module),
                DescriptorSegment::new("From", SegmentKind::Type),
            ],
        ),
    );
    let wrapper_id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("c", vec![DescriptorSegment::new("Wrapper", SegmentKind::Type)]),
    );
    let edges = store.edges(EdgeKind::TypeHierarchy).unwrap();
    assert!(
        edges.contains(&(wrapper_id, from_id)),
        "the generic trait name resolves through its name token: {edges:?}"
    );
}

// _(Trait-implementation edges (type_hierarchy) — external-trait branch)_ — an implementation of a
// trait defined outside the workspace yields an edge to that external symbol's persisted identity.
#[test]
fn external_trait_impl_yields_type_hierarchy_edge() {
    let source = "\
struct Widget;
impl Default for Widget {}
";
    let default = sym_multi(
        "core",
        &[("default", SegmentKind::Module), ("Default", SegmentKind::Type)],
        SymbolKind::Trait,
        SymbolClass::External,
        "m.rs",
        &[(source.find("Default").unwrap(), 7, OccurrenceRole::Reference)],
        source,
    );
    let widget = sym_multi(
        "c",
        &[("Widget", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        &[
            (source.find("Widget").unwrap(), 6, OccurrenceRole::Definition),
            (source.rfind("Widget").unwrap(), 6, OccurrenceRole::Reference),
        ],
        source,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![default, widget]),
        &src,
    )
    .unwrap();

    let default_id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new(
            "core",
            vec![
                DescriptorSegment::new("default", SegmentKind::Module),
                DescriptorSegment::new("Default", SegmentKind::Type),
            ],
        ),
    );
    let widget_id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("c", vec![DescriptorSegment::new("Widget", SegmentKind::Type)]),
    );
    let default_row = store.symbol(&default_id).unwrap().expect("external trait persisted");
    assert_eq!(default_row.class, PersistedClass::External);
    let edges = store.edges(EdgeKind::TypeHierarchy).unwrap();
    assert!(
        edges.contains(&(widget_id, default_id)),
        "the edge points at the external trait's persisted identity: {edges:?}"
    );
}

// _(Trait-implementation edges (type_hierarchy) — skip branch)_ — an impl whose trait name token has
// no aligned occurrence yields no edge and fabricates no identity: the skip is a refusal to guess.
#[test]
fn missing_trait_occurrence_skips_the_edge_without_fabrication() {
    let source = "\
struct Thing;
impl Gone for Thing {}
";
    // Only `Thing` is provided; the `Gone` trait name has no aligned occurrence.
    let thing = sym_multi(
        "c",
        &[("Thing", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        &[
            (source.find("Thing").unwrap(), 5, OccurrenceRole::Definition),
            (source.rfind("Thing").unwrap(), 5, OccurrenceRole::Reference),
        ],
        source,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![thing]),
        &src,
    )
    .unwrap();

    assert!(
        store.edges(EdgeKind::TypeHierarchy).unwrap().is_empty(),
        "no edge is derived when the trait name-token has no aligned occurrence"
    );
    assert!(
        store.symbols_by_shortname("Gone").unwrap().is_empty(),
        "no identity is fabricated for the unresolved trait name"
    );
}

/// A synthetic canonical identity for a traversal-graph symbol.
fn sid(name: &str) -> CanonicalId {
    CanonicalId::from_raw(format!("test-ws::{name}"))
}

/// Persist a bare in-workspace symbol so edges referencing it satisfy the foreign-key constraint.
fn put_symbol(store: &GraphStore, name: &str) {
    store
        .insert_symbol(&SymbolRow {
            canonical_id: sid(name),
            display_name: name.to_string(),
            kind: "function".to_string(),
            class: PersistedClass::InWorkspace,
            document_path: None,
            span: None,
            line_column: None,
            header_end: None,
            span_text: None,
            signature_text: None,
            interface_text: None,
            duplicated: false,
            test_rule: None,
        })
        .unwrap();
}

/// Build a store over `symbols`, then insert `edges` as `(kind, src_name, dst_name)`. An edge
/// `(Uses, "a", "b")` means "a uses b", so `b`'s dependents include `a`.
fn graph(symbols: &[&str], edges: &[(EdgeKind, &str, &str)]) -> GraphStore {
    let store = GraphStore::open_in_memory().unwrap();
    for s in symbols {
        put_symbol(&store, s);
    }
    for (kind, src, dst) in edges {
        store.insert_edge(*kind, &sid(src), &sid(dst)).unwrap();
    }
    store
}

// _(Dependents traversal — direct branch)_ — a function using the seed appears at distance 1 with
// kind `uses`.
#[test]
fn dependent_direct_is_distance_one_uses() {
    let store = graph(&["seed", "caller"], &[(EdgeKind::Uses, "caller", "seed")]);
    let deps = store.dependents(&sid("seed"), DEPENDENTS_HORIZON).unwrap();
    assert_eq!(deps.len(), 1);
    assert_eq!(deps[0].id, sid("caller"));
    assert_eq!(deps[0].depth, 1);
    assert_eq!(deps[0].kind, DependencyKind::Uses);
}

// _(Dependents traversal — transitive branch)_ — a function two hops away appears at distance 2.
#[test]
fn dependent_transitive_is_distance_two() {
    let store = graph(
        &["seed", "mid", "outer"],
        &[(EdgeKind::Uses, "mid", "seed"), (EdgeKind::Uses, "outer", "mid")],
    );
    let deps = store.dependents(&sid("seed"), DEPENDENTS_HORIZON).unwrap();
    let outer = deps.iter().find(|d| d.id == sid("outer")).expect("outer reached");
    assert_eq!(outer.depth, 2, "outer is two hops from the seed: {deps:?}");
}

// _(Dependents traversal — imports branch)_ — a module importing the seed appears with kind
// `imports`.
#[test]
fn dependent_via_imports_carries_imports_kind() {
    let store = graph(&["seed", "mod_a"], &[(EdgeKind::Imports, "mod_a", "seed")]);
    let deps = store.dependents(&sid("seed"), DEPENDENTS_HORIZON).unwrap();
    assert_eq!(deps.len(), 1);
    assert_eq!(deps[0].kind, DependencyKind::Imports);
}

// _(Dependents traversal — type_hierarchy branch)_ — a type implementing the seed trait appears with
// kind `type_hierarchy`.
#[test]
fn dependent_via_type_hierarchy_carries_that_kind() {
    let store = graph(
        &["seed_trait", "impl_type"],
        &[(EdgeKind::TypeHierarchy, "impl_type", "seed_trait")],
    );
    let deps = store.dependents(&sid("seed_trait"), DEPENDENTS_HORIZON).unwrap();
    assert_eq!(deps.len(), 1);
    assert_eq!(deps[0].kind, DependencyKind::TypeHierarchy);
}

// _(Dependents traversal — enclosure excluded)_ — the seed's containing module is not a dependent by
// containment alone: `contains` supplies attribution, never impact.
#[test]
fn enclosure_never_propagates_dependence() {
    let store = graph(&["seed", "module"], &[(EdgeKind::Contains, "module", "seed")]);
    let deps = store.dependents(&sid("seed"), DEPENDENTS_HORIZON).unwrap();
    assert!(
        deps.is_empty(),
        "a contains edge does not make the container a dependent: {deps:?}"
    );
}

// _(Dependents traversal — shortest distance)_ — a symbol reaching the seed both directly and through
// an intermediate is reported once, at distance 1.
#[test]
fn multiple_paths_report_the_shortest_distance() {
    // `outer` uses the seed directly AND uses `mid` which uses the seed → two paths, shortest is 1.
    let store = graph(
        &["seed", "mid", "outer"],
        &[
            (EdgeKind::Uses, "outer", "seed"),
            (EdgeKind::Uses, "mid", "seed"),
            (EdgeKind::Uses, "outer", "mid"),
        ],
    );
    let deps = store.dependents(&sid("seed"), DEPENDENTS_HORIZON).unwrap();
    let outer: Vec<_> = deps.iter().filter(|d| d.id == sid("outer")).collect();
    assert_eq!(outer.len(), 1, "outer reported exactly once: {deps:?}");
    assert_eq!(outer[0].depth, 1, "at its shortest distance");
}

// _(Dependents traversal — cycle)_ — two mutually-using functions terminate, each reported at most
// once, with the seed excluded from its own results.
#[test]
fn cyclic_dependencies_terminate() {
    // a uses b and b uses a; seed = a. b depends on a (b uses a → edge b→a). From b, the only edge
    // to b is a→b whose src is the seed, excluded — so the walk terminates.
    let store = graph(&["a", "b"], &[(EdgeKind::Uses, "a", "b"), (EdgeKind::Uses, "b", "a")]);
    let deps = store.dependents(&sid("a"), DEPENDENTS_HORIZON).unwrap();
    assert_eq!(deps.len(), 1, "each symbol reported at most once: {deps:?}");
    assert_eq!(deps[0].id, sid("b"));
    assert!(
        !deps.iter().any(|d| d.id == sid("a")),
        "the seed is never its own dependent"
    );
}

// _(Dependents traversal — determinism)_ — repeated identical queries return byte-identical ordering.
#[test]
fn dependents_ordering_is_deterministic() {
    let store = graph(
        &["seed", "x", "y", "z"],
        &[
            (EdgeKind::Uses, "x", "seed"),
            (EdgeKind::Imports, "y", "seed"),
            (EdgeKind::TypeHierarchy, "z", "seed"),
        ],
    );
    let first = store.dependents(&sid("seed"), DEPENDENTS_HORIZON).unwrap();
    let second = store.dependents(&sid("seed"), DEPENDENTS_HORIZON).unwrap();
    assert_eq!(first, second, "identical queries return identical ordering");
    // All at depth 1, so ordering falls to the fixed kind order: uses, imports, type_hierarchy.
    let kinds: Vec<&str> = first.iter().map(|d| d.kind.tag()).collect();
    assert_eq!(
        kinds,
        vec!["uses", "imports", "type_hierarchy"],
        "fixed kind order: {first:?}"
    );
}

// _(Dependents traversal — zero horizon)_ — a walk capped at zero hops reaches nothing: the horizon
// is a hard cap on hop distance, so no dependent can sit within it.
#[test]
fn a_zero_horizon_walks_zero_hops_and_reports_nothing() {
    let store = graph(&["seed", "caller"], &[(EdgeKind::Uses, "caller", "seed")]);
    let deps = store.dependents(&sid("seed"), 0).unwrap();
    assert!(deps.is_empty(), "no dependent sits within a zero-hop cap: {deps:?}");
}

// _(Dependents traversal — same-depth kind tie-break)_ — a dependent arriving at its shortest
// distance through several edge kinds carries the lowest under `uses` < `imports` <
// `type_hierarchy`.
#[test]
fn same_depth_arrivals_choose_the_lowest_ordered_kind() {
    let store = graph(
        &["seed", "dep"],
        &[
            (EdgeKind::TypeHierarchy, "dep", "seed"),
            (EdgeKind::Imports, "dep", "seed"),
            (EdgeKind::Uses, "dep", "seed"),
        ],
    );
    let deps = store.dependents(&sid("seed"), DEPENDENTS_HORIZON).unwrap();
    assert_eq!(deps.len(), 1, "{deps:?}");
    assert_eq!(
        deps[0].kind,
        DependencyKind::Uses,
        "lowest-ordered kind among same-depth arrivals"
    );
}

// _(Dependents traversal — same-depth kind tie-break across seeds)_ — a dependent reaching two seeds
// at the same shortest distance through different kinds is reported once with the lowest-ordered.
#[test]
fn same_depth_arrivals_from_different_seeds_choose_the_lowest_ordered_kind() {
    let store = graph(
        &["a", "b", "x"],
        &[(EdgeKind::TypeHierarchy, "x", "a"), (EdgeKind::Uses, "x", "b")],
    );
    let deps = store
        .dependents_of_seeds(&[sid("a"), sid("b")], DEPENDENTS_HORIZON)
        .unwrap();
    assert_eq!(deps.len(), 1, "{deps:?}");
    assert_eq!(deps[0].id, sid("x"));
    assert_eq!(deps[0].depth, 1);
    assert_eq!(
        deps[0].kind,
        DependencyKind::Uses,
        "lowest-ordered kind across both seeds' edges"
    );
}

// _(Dependents traversal — seed report kind tie-break)_ — a seed reported as another seed's
// dependent through several same-depth edges carries the lowest-ordered kind among them.
#[test]
fn a_reported_seed_chooses_the_lowest_ordered_kind() {
    let store = graph(
        &["a", "b"],
        &[(EdgeKind::TypeHierarchy, "a", "b"), (EdgeKind::Uses, "a", "b")],
    );
    let deps = store
        .dependents_of_seeds(&[sid("a"), sid("b")], DEPENDENTS_HORIZON)
        .unwrap();
    assert_eq!(deps.len(), 1, "{deps:?}");
    assert_eq!(deps[0].id, sid("a"));
    assert_eq!(
        deps[0].kind,
        DependencyKind::Uses,
        "lowest-ordered kind among the qualifying edges"
    );
}

// _(Dependents traversal — closure)_ — a reachable set closed at some distance yields an identical
// answer at that bound and at a much larger one: membership, distances, kinds, and order.
#[test]
fn raising_the_bound_past_closure_changes_nothing() {
    // Reach closes at distance 2: mid and direct at 1, outer at 2, nothing deeper.
    let store = graph(
        &["seed", "mid", "outer", "direct"],
        &[
            (EdgeKind::Uses, "mid", "seed"),
            (EdgeKind::Uses, "outer", "mid"),
            (EdgeKind::Imports, "direct", "seed"),
        ],
    );
    let at_closure = store.dependents(&sid("seed"), 2).unwrap();
    let far_beyond = store.dependents(&sid("seed"), 40).unwrap();
    assert_eq!(at_closure.len(), 3, "{at_closure:?}");
    assert_eq!(at_closure, far_beyond, "a closed set is identical at any larger bound");
}

/// A dense graph: `n` nodes that all use the seed and are all mutually connected by every dependency
/// kind, so the whole reachable set closes at distance 1 while cycles make every node reachable
/// again at every deeper level — the shape that makes per-depth re-expansion pathological.
fn dense_graph(n: usize) -> GraphStore {
    let store = GraphStore::open_in_memory().unwrap();
    put_symbol(&store, "seed");
    let names: Vec<String> = (0..n).map(|i| format!("node_{i}")).collect();
    for name in &names {
        put_symbol(&store, name);
        store.insert_edge(EdgeKind::Uses, &sid(name), &sid("seed")).unwrap();
    }
    for a in &names {
        for b in &names {
            if a != b {
                for kind in [EdgeKind::Uses, EdgeKind::Imports, EdgeKind::TypeHierarchy] {
                    store.insert_edge(kind, &sid(a), &sid(b)).unwrap();
                }
            }
        }
    }
    store
}

/// Runs `f` 5 times and returns the fastest run's duration with the last run's result. The fastest
/// run discards most scheduling noise.
fn fastest_of_5<T>(mut f: impl FnMut() -> T) -> (std::time::Duration, T) {
    let mut fastest = std::time::Duration::MAX;
    let mut result = None;
    for _ in 0..5 {
        let start = std::time::Instant::now();
        let value = f();
        fastest = fastest.min(start.elapsed());
        result = Some(value);
    }
    (fastest, result.expect("five runs"))
}

/// Fails when `compared` exceeds 3 times `baseline` plus 5 ms: the "not materially slower"
/// threshold. The 5 ms term keeps a sub-millisecond baseline from failing on noise alone.
fn assert_not_materially_slower(baseline: std::time::Duration, compared: std::time::Duration, what: &str) {
    let limit = baseline * 3 + std::time::Duration::from_millis(5);
    assert!(
        compared <= limit,
        "{what}: {compared:?} exceeds {limit:?} (baseline {baseline:?})"
    );
}

// _(Scenario: A closed reachable set does not pay for the remaining depth bound)_ — over a dense
// graph whose reach closes at distance 1, computing at the horizon is not materially slower than
// computing at distance 2. A bound of 2 is the first that expands the closed set once to find
// nothing new, so both runs do that expansion and differ only in the remaining bound.
#[test]
fn closed_reachable_set_does_not_pay_for_the_remaining_bound() {
    let n = 120;
    let store = dense_graph(n);
    let (at_closure, _) = fastest_of_5(|| store.dependents(&sid("seed"), 2).unwrap());
    let (at_horizon, deps) = fastest_of_5(|| store.dependents(&sid("seed"), DEPENDENTS_HORIZON).unwrap());
    assert_eq!(deps.len(), n, "every node reaches the seed");
    assert!(
        deps.iter().all(|d| d.depth == 1 && d.kind == DependencyKind::Uses),
        "all reach the seed directly via uses: {deps:?}"
    );
    assert_not_materially_slower(
        at_closure,
        at_horizon,
        "the horizon run paid for the remaining depth bound",
    );
}

// _(Scenario: Several seeds cost no more than their combined reach)_ — ten heavily overlapping seeds
// reach the same dependents as one seed, each once at its shortest distance, and are not
// materially slower to compute than the one seed.
#[test]
fn overlapping_seeds_cost_no_more_than_their_combined_reach() {
    let n = 120;
    let store = dense_graph(n);
    let seeds: Vec<_> = (0..10).map(|i| sid(&format!("node_{i}"))).collect();
    let (one_seed, single) = fastest_of_5(|| store.dependents(&sid("seed"), DEPENDENTS_HORIZON).unwrap());
    let (several_seeds, deps) = fastest_of_5(|| store.dependents_of_seeds(&seeds, DEPENDENTS_HORIZON).unwrap());
    // Every clique node uses every seed: the non-seeds are dependents at distance 1, and each seed
    // itself depends on the other seeds, so it is reported too — as their dependent, not its own.
    assert_eq!(deps.len(), n, "each dependent exactly once: {}", deps.len());
    let single_ids: std::collections::BTreeSet<&CanonicalId> = single.iter().map(|d| &d.id).collect();
    let several_ids: std::collections::BTreeSet<&CanonicalId> = deps.iter().map(|d| &d.id).collect();
    assert_eq!(single_ids, several_ids, "both answers hold the same symbols");
    assert!(deps.iter().all(|d| d.depth == 1), "all at their shortest distance");
    assert_not_materially_slower(
        one_seed,
        several_seeds,
        "several seeds cost more than their combined reach",
    );
}

// _(Dependents traversal — shared dependent)_ — a symbol at distance 1 from one seed and distance 3
// from another is reported once, at distance 1.
#[test]
fn shared_dependent_takes_its_shortest_distance_from_any_seed() {
    let store = graph(
        &["a", "b", "x", "c1", "c2"],
        &[
            (EdgeKind::Uses, "x", "a"),
            (EdgeKind::Uses, "x", "c2"),
            (EdgeKind::Uses, "c2", "c1"),
            (EdgeKind::Uses, "c1", "b"),
        ],
    );
    let deps = store
        .dependents_of_seeds(&[sid("a"), sid("b")], DEPENDENTS_HORIZON)
        .unwrap();
    let x: Vec<_> = deps.iter().filter(|d| d.id == sid("x")).collect();
    assert_eq!(x.len(), 1, "x reported exactly once: {deps:?}");
    assert_eq!(x[0].depth, 1, "at its shortest distance from any seed");
}

// _(Dependents traversal — seed depending on another seed)_ — a seed that uses another seed is that
// seed's dependent and is reported; a seed nothing depends on through another seed is not.
#[test]
fn a_seed_depending_on_another_seed_is_reported() {
    let store = graph(&["a", "b"], &[(EdgeKind::Uses, "a", "b")]);
    let deps = store
        .dependents_of_seeds(&[sid("a"), sid("b")], DEPENDENTS_HORIZON)
        .unwrap();
    assert_eq!(deps.len(), 1, "{deps:?}");
    assert_eq!(deps[0].id, sid("a"), "a depends on seed b, so it is reported");
    assert_eq!(deps[0].depth, 1);
}

// _(Dependents traversal — seed depending on another seed transitively)_ — a seed reaching another
// seed through an intermediate is reported at that distance.
#[test]
fn a_seed_transitively_depending_on_another_seed_is_reported() {
    let store = graph(
        &["a", "b", "x"],
        &[(EdgeKind::Uses, "a", "x"), (EdgeKind::Uses, "x", "b")],
    );
    let deps = store
        .dependents_of_seeds(&[sid("a"), sid("b")], DEPENDENTS_HORIZON)
        .unwrap();
    let a: Vec<_> = deps.iter().filter(|d| d.id == sid("a")).collect();
    assert_eq!(a.len(), 1, "a transitively depends on seed b: {deps:?}");
    assert_eq!(a[0].depth, 2);
}

// _(Dependents traversal — seed excluded from its own answer)_ — a seed reached only through its own
// dependency cycle is not reported: it is its own dependent, not another seed's.
#[test]
fn a_seed_reached_only_through_its_own_cycle_is_not_reported() {
    let store = graph(
        &["a", "b", "c", "d"],
        &[
            (EdgeKind::Uses, "c", "a"),
            (EdgeKind::Uses, "a", "c"),
            (EdgeKind::Uses, "d", "b"),
        ],
    );
    let deps = store
        .dependents_of_seeds(&[sid("a"), sid("b")], DEPENDENTS_HORIZON)
        .unwrap();
    assert!(
        !deps.iter().any(|d| d.id == sid("a")),
        "a's only reach is its own cycle, never another seed: {deps:?}"
    );
    let ids: Vec<&str> = deps.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, vec![sid("c").as_str(), sid("d").as_str()], "c and d at distance 1");
}

// _(Dependents traversal — seed reached through a saturated intermediate)_ — a seed whose only path
// to the other seeds passes through an intermediate depending on both of them directly is still
// reported once, at its true distance: the intermediate's own reach does not swallow the relay.
#[test]
fn a_seed_reached_through_a_saturated_intermediate_is_reported_at_its_distance() {
    let store = graph(
        &["a", "b", "c", "x"],
        &[
            (EdgeKind::Uses, "x", "a"),
            (EdgeKind::Uses, "x", "b"),
            (EdgeKind::Uses, "c", "x"),
        ],
    );
    let deps = store
        .dependents_of_seeds(&[sid("a"), sid("b"), sid("c")], DEPENDENTS_HORIZON)
        .unwrap();
    let c: Vec<_> = deps.iter().filter(|d| d.id == sid("c")).collect();
    assert_eq!(c.len(), 1, "c reported exactly once: {deps:?}");
    assert_eq!(c[0].depth, 2, "c's distance to the nearest other seed, through x");
    assert_eq!(c[0].kind, DependencyKind::Uses);
    let x: Vec<_> = deps.iter().filter(|d| d.id == sid("x")).collect();
    assert_eq!(
        (x.len(), x[0].depth),
        (1, 1),
        "the intermediate itself is a distance-one dependent"
    );
}

// _(Guarded positional join — canonical write-site)_ — an occurrence whose location spells the
// symbol name is persisted as an aligned attribution.
#[test]
fn aligned_occurrence_is_persisted() {
    let store = ingest_fixture();
    let occs = store.occurrences_of(&connect_id()).unwrap();
    // connect has a definition occurrence (line 3) and a reference (closure, line 8), both aligned.
    assert_eq!(
        occs.len(),
        2,
        "both connect occurrences aligned and persisted: {occs:?}"
    );
    assert!(occs.iter().any(|o| o.role == "definition"));
    assert!(occs.iter().any(|o| o.role == "reference"));
}

// _(Guarded positional join — mismatch branch)_ — an occurrence whose location does not spell the
// expected name is not persisted as aligned and the mismatch is surfaced, incl. a non-ASCII case.
#[test]
fn text_mismatch_is_refused_and_surfaced() {
    // A symbol `alpha` whose sole occurrence points at a location that spells `beta` — a drift.
    let source = "let alpha = 1;\nlet beta = 2;\n";
    // Also a non-ASCII drift: a symbol `wide` pointing at a location spelling an accented identifier.
    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "m.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![ExtractedSymbol {
            descriptor: Some(Descriptor::new(
                "c",
                vec![DescriptorSegment::new("alpha", SegmentKind::Term)],
            )),
            kind: SymbolKind::Constant,
            class: SymbolClass::InWorkspace,
            // Points at "beta" on line 1 cols 4..8, which does not spell "alpha".
            occurrences: vec![ExtractedOccurrence {
                document_path: "m.rs".to_string(),
                range: SourceRange::new(1, 4, 1, 8),
                role: OccurrenceRole::Definition,
            }],
        }],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let accounting = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();
    assert_eq!(accounting.text_mismatch, 1, "mismatch should be counted");
    assert_eq!(accounting.aligned_total(), 0, "mismatched occurrence must not align");

    // Non-ASCII drift: expected name is ASCII but the location spells an accented identifier.
    let nonascii = "let café = 1;\n";
    let index2 = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "n.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![ExtractedSymbol {
            descriptor: Some(Descriptor::new(
                "c",
                vec![DescriptorSegment::new("cafe", SegmentKind::Term)],
            )),
            kind: SymbolKind::Constant,
            class: SymbolClass::InWorkspace,
            // "café" occupies bytes 4..9 (é is 2 bytes) on line 0.
            occurrences: vec![ExtractedOccurrence {
                document_path: "n.rs".to_string(),
                range: SourceRange::new(0, 4, 0, 9),
                role: OccurrenceRole::Definition,
            }],
        }],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let mut store2 = GraphStore::open_in_memory().unwrap();
    let src2 = vec![("n.rs".to_string(), nonascii.to_string())];
    let acc2 = ingest(&mut store2, &ws(), Some(WS_ROOT), &index2, &src2).unwrap();
    assert_eq!(
        acc2.text_mismatch, 1,
        "non-ASCII drift is a surfaced mismatch, not aligned"
    );
    assert_eq!(acc2.aligned_total(), 0);
}

// _(Guarded positional join — SCIP-only branch)_ — a SCIP occurrence with no syntactic construct at
// its location is recorded as unaligned, not misattributed.
#[test]
fn semantic_only_occurrence_is_unaligned() {
    let source = "fn a() {}\n";
    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "m.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![ExtractedSymbol {
            descriptor: Some(Descriptor::new(
                "c",
                vec![DescriptorSegment::new("ghost", SegmentKind::Method)],
            )),
            kind: SymbolKind::Method,
            class: SymbolClass::InWorkspace,
            // A location far past the end of the source: no construct there.
            occurrences: vec![ExtractedOccurrence {
                document_path: "m.rs".to_string(),
                range: SourceRange::new(50, 0, 50, 5),
                role: OccurrenceRole::Definition,
            }],
        }],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();
    assert_eq!(acc.semantic_only, 1, "occurrence with no syntax is semantic-only");
    assert_eq!(acc.aligned_total(), 0);
    // Not misattributed: the ghost symbol has no aligned occurrence persisted. Its package is "c"
    // (not the file's default "mycrate"), so the identity is built explicitly rather than through
    // `id_of` — using `id_of` here would silently check a symbol that was never declared at all,
    // and every assertion below would pass vacuously regardless of the real ghost symbol's state.
    let ghost_id = id_of_pkg("c", &[("ghost", SegmentKind::Method)]);
    assert!(store.occurrences_of(&ghost_id).unwrap().is_empty());
    // Its row survives, though, because its document ("m.rs") *is* in the corpus — only the
    // occurrence's location fell outside it. This is the carved-out arm
    // `OmitSymbolRowsWithNoSurvivingDocument` leaves alone: a symbol keeps its row whenever at
    // least one occurrence names a document the corpus holds, aligned or not.
    assert!(
        store.symbol(&ghost_id).unwrap().is_some(),
        "a symbol whose document is present keeps its row even when its occurrence didn't align"
    );
}

// _(Guarded positional join — AST-only branch)_ — a syntactic construct the backend did not resolve
// is retained structurally without a fabricated identity.
#[test]
fn syntax_only_construct_is_counted_without_fabricated_identity() {
    // The fixture source declares `disconnect`, but drop its symbol so the backend "did not resolve"
    // it. Its declaration remains in the tree → syntax-only.
    let mut index = support::fixture_index();
    index.symbols.retain(|s| s.terminal_name() != Some("disconnect"));
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = sources();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();
    assert_eq!(
        acc.syntax_only, 1,
        "the one unresolved declaration is counted as syntax-only"
    );
    // No fabricated identity: nothing named disconnect is persisted.
    assert!(store.symbols_by_shortname("disconnect").unwrap().is_empty());
}

// _(Scenario: The body tier is the definition span verbatim)_ — a persisted symbol returns the same
// identity, occurrence set, and exact span text: the body tier is the source, unaltered.
#[test]
fn symbol_round_trips_with_exact_span_text() {
    let store = ingest_fixture();
    let sym = store.symbol(&connect_id()).unwrap().expect("connect persisted");
    assert_eq!(sym.canonical_id, connect_id());
    // The span text is the exact function declaration body from SOURCE.
    let text = sym.span_text.expect("connect has a span");
    assert_eq!(text, "pub fn connect(&self) {}");
    // Occurrences round-trip.
    let occs = store.occurrences_of(&connect_id()).unwrap();
    assert_eq!(occs.len(), 2);
}

// _(Enclosure is persisted)_ — a method's enclosing type is returned, and a module's direct contents
// are exactly its children.
#[test]
fn enclosure_is_persisted() {
    let store = ingest_fixture();
    // connect's container is Client.
    let containers = store.containers(&connect_id()).unwrap();
    assert_eq!(containers, vec![client_id()], "connect is contained by Client");
    // The module net directly contains exactly Client and open: Client's methods are Client's
    // children, not the module's.
    let mut contents = store.contains(&module_id()).unwrap();
    contents.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    let mut expected = vec![client_id(), open_id()];
    expected.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    assert_eq!(
        contents, expected,
        "the module's direct children are exactly {{Client, open}}"
    );
}

/// Environment facts differing only by their package fingerprint, for the staleness write-sites.
fn env_facts(fingerprint: &str) -> EnvironmentFacts {
    EnvironmentFacts {
        interpreter_version: "Python 3.12.4".to_string(),
        environment_path: "/ws/.venv".to_string(),
        package_fingerprint: fingerprint.to_string(),
    }
}

// _(Staleness reflects underlying change — fresh branch)_ — unchanged sources and analyzer stay
// fresh, and so does an unchanged recorded environment.
#[test]
fn unchanged_sources_and_analyzer_are_fresh() {
    let store = ingest_fixture();
    let f = freshness(&store, &sources(), &support::provenance(), None).unwrap();
    assert_eq!(f, Some(Freshness::Fresh));

    // A store recorded with environment facts stays fresh while the environment in effect matches.
    let mut store = GraphStore::open_in_memory().unwrap();
    let mut index = support::fixture_index();
    index.environment = Some(env_facts("fp-a"));
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &sources()).unwrap();
    let f = freshness(&store, &sources(), &support::provenance(), Some(&env_facts("fp-a"))).unwrap();
    assert_eq!(f, Some(Freshness::Fresh), "an unchanged environment stays fresh");
}

// _(Staleness reflects underlying change — content write-site)_
#[test]
fn changed_content_marks_stale() {
    let store = ingest_fixture();
    let changed = vec![(support::DOC.to_string(), format!("{}\n// edit\n", support::SOURCE))];
    let f = freshness(&store, &changed, &support::provenance(), None).unwrap();
    assert_eq!(f, Some(Freshness::StaleContent));
}

// _(Staleness reflects underlying change — version write-site)_
#[test]
fn changed_analyzer_version_marks_stale() {
    let store = ingest_fixture();
    let newer = AnalyzerProvenance {
        analyzer_name: "rust-analyzer".to_string(),
        analyzer_version: "9.9.9".to_string(),
    };
    let f = freshness(&store, &sources(), &newer, None).unwrap();
    assert_eq!(f, Some(Freshness::StaleVersion));
    assert!(f.unwrap().is_stale(), "version drift marks the result stale");
}

// _(Staleness reflects underlying change — environment write-site; scenario: Changed environment
// marks stale)_ — a recorded interpreter environment differing from the one in effect (here by its
// installed-package fingerprint) marks results stale.
#[test]
fn changed_environment_marks_stale() {
    let mut store = GraphStore::open_in_memory().unwrap();
    let mut index = support::fixture_index();
    index.environment = Some(env_facts("fp-a"));
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &sources()).unwrap();

    let drifted = env_facts("fp-b");
    let f = freshness(&store, &sources(), &support::provenance(), Some(&drifted)).unwrap();
    assert_eq!(f, Some(Freshness::StaleEnvironment));
    assert!(f.unwrap().is_stale(), "environment drift marks the result stale");

    // An environment that can no longer be resolved is drift too, never reported fresh.
    let f = freshness(&store, &sources(), &support::provenance(), None).unwrap();
    assert_eq!(
        f,
        Some(Freshness::StaleEnvironment),
        "an unresolvable environment is drift"
    );
}

// _(Scenario: Declared environment facts ride the provenance)_ — environment facts persist on the
// index metadata and round-trip whole beside the analyzer identity; a backend that declares none
// round-trips as typed absence.
#[test]
fn environment_provenance_round_trips_through_metadata() {
    use silent_cartographer::graph::store::IndexMetadata;

    let store = GraphStore::open_in_memory().unwrap();
    let meta = IndexMetadata {
        workspace_id: ws(),
        workspace_root: Some(WS_ROOT.to_string()),
        provenance: support::provenance(),
        content_hash: "hash".to_string(),
        accounting: Default::default(),
        environment: Some(env_facts("fp-a")),
        chunk_params: Default::default(),
        targets: Default::default(),
    };
    store.write_metadata(&meta).unwrap();
    let read = store.read_metadata().unwrap().expect("metadata present");
    assert_eq!(read.environment, Some(env_facts("fp-a")), "the facts round-trip whole");
    assert_eq!(
        read.provenance,
        support::provenance(),
        "the analyzer identity rides alongside"
    );

    // A backend that declares no environment (the Rust adapter) round-trips as absent.
    let meta = IndexMetadata {
        environment: None,
        ..meta
    };
    store.write_metadata(&meta).unwrap();
    let read = store.read_metadata().unwrap().expect("metadata present");
    assert_eq!(read.environment, None, "absence is typed, not defaulted");
}

// _(Join alignment accounting — every per-rule bucket rides metadata)_ — a metadata round-trip with
// every bucket non-zero and distinct preserves all of them alongside the refusal counts.
//
// The array literal's length is the rule count, so a rule joining the vocabulary stops this
// compiling until the literal covers it — the same forcing the exhaustive struct literal used to
// give, now over one value instead of sixteen fields.
#[test]
fn new_rule_counts_ride_metadata() {
    use silent_cartographer::graph::join::JoinAccounting;
    use silent_cartographer::graph::store::IndexMetadata;

    let store = GraphStore::open_in_memory().unwrap();
    let accounting = JoinAccounting::with_counts([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], 13, 14, 15, 17, 16);
    let meta = IndexMetadata {
        workspace_id: ws(),
        workspace_root: Some(WS_ROOT.to_string()),
        provenance: support::provenance(),
        content_hash: "hash".to_string(),
        accounting,
        environment: None,
        chunk_params: Default::default(),
        targets: Default::default(),
    };
    store.write_metadata(&meta).unwrap();
    let read = store.read_metadata().unwrap().expect("metadata present");
    assert_eq!(
        read.accounting, accounting,
        "every per-rule count round-trips whole alongside the refusal counts"
    );
}

// _(Reference occurrences carry enclosing-declaration attribution)_ — inside a method.
#[test]
fn reference_inside_method_attributes_to_method() {
    // Build an index where a reference to Client sits inside connect's body.
    let source = "\
struct Client;
impl Client {
    fn connect(&self) { let _c: Client = Client; }
}
";
    // The reference `Client` inside connect's body — the second `Client` on line 2 (0-based).
    let client_ref_col = source.lines().nth(2).unwrap().rfind("Client").unwrap() as u32;
    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "m.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![
            ExtractedSymbol {
                descriptor: Some(Descriptor::new(
                    "c",
                    vec![DescriptorSegment::new("Client", SegmentKind::Type)],
                )),
                kind: SymbolKind::Type,
                class: SymbolClass::InWorkspace,
                occurrences: vec![
                    ExtractedOccurrence {
                        document_path: "m.rs".to_string(),
                        range: SourceRange::new(0, 7, 0, 13),
                        role: OccurrenceRole::Definition,
                    },
                    ExtractedOccurrence {
                        document_path: "m.rs".to_string(),
                        range: SourceRange::new(2, client_ref_col, 2, client_ref_col + 6),
                        role: OccurrenceRole::Reference,
                    },
                ],
            },
            ExtractedSymbol {
                descriptor: Some(Descriptor::new(
                    "c",
                    vec![
                        DescriptorSegment::new("Client", SegmentKind::Type),
                        DescriptorSegment::new("connect", SegmentKind::Method),
                    ],
                )),
                kind: SymbolKind::Method,
                class: SymbolClass::InWorkspace,
                occurrences: vec![ExtractedOccurrence {
                    document_path: "m.rs".to_string(),
                    range: SourceRange::new(2, 7, 2, 14),
                    role: OccurrenceRole::Definition,
                }],
            },
        ],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let connect = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new(
            "c",
            vec![
                DescriptorSegment::new("Client", SegmentKind::Type),
                DescriptorSegment::new("connect", SegmentKind::Method),
            ],
        ),
    );
    let client = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("c", vec![DescriptorSegment::new("Client", SegmentKind::Type)]),
    );
    let refs = store.references_of(&client).unwrap();
    assert_eq!(refs.len(), 1);
    assert_eq!(
        refs[0].enclosing_id,
        Some(connect),
        "reference inside connect attributes to connect"
    );
}

// _(Reference occurrences carry enclosing-declaration attribution — closure branch)_
#[test]
fn reference_inside_closure_attributes_to_declaring_function() {
    let store = ingest_fixture();
    // connect is referenced inside a closure in `open`; attribution is `open`, not the closure.
    let refs = store.references_of(&connect_id()).unwrap();
    assert_eq!(refs.len(), 1);
    assert_eq!(
        refs[0].enclosing_id,
        Some(open_id()),
        "closure reference attributes to open"
    );
}

// _(Reference occurrences carry enclosing-declaration attribution — module branch)_
#[test]
fn module_level_reference_attributes_to_module() {
    // A crate-root `use` references `Thing` at module scope, enclosed by no narrower declaration.
    let source = "\
mod thing {
    pub struct Thing;
}
use thing::Thing;
";
    // Line 3 (0-based) is `use thing::Thing;`; the `Thing` reference is at cols 11..16.
    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "m.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![
            ExtractedSymbol {
                descriptor: Some(Descriptor::new(
                    "c",
                    vec![DescriptorSegment::new("thing", SegmentKind::Module)],
                )),
                kind: SymbolKind::Module,
                class: SymbolClass::InWorkspace,
                occurrences: vec![ExtractedOccurrence {
                    document_path: "m.rs".to_string(),
                    range: SourceRange::new(0, 4, 0, 9),
                    role: OccurrenceRole::Definition,
                }],
            },
            ExtractedSymbol {
                descriptor: Some(Descriptor::new(
                    "c",
                    vec![
                        DescriptorSegment::new("thing", SegmentKind::Module),
                        DescriptorSegment::new("Thing", SegmentKind::Type),
                    ],
                )),
                kind: SymbolKind::Type,
                class: SymbolClass::InWorkspace,
                occurrences: vec![
                    ExtractedOccurrence {
                        document_path: "m.rs".to_string(),
                        range: SourceRange::new(1, 15, 1, 20),
                        role: OccurrenceRole::Definition,
                    },
                    // Module-scope reference in the `use` at line 3.
                    ExtractedOccurrence {
                        document_path: "m.rs".to_string(),
                        range: SourceRange::new(3, 11, 3, 16),
                        role: OccurrenceRole::Reference,
                    },
                ],
            },
        ],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let thing = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new(
            "c",
            vec![
                DescriptorSegment::new("thing", SegmentKind::Module),
                DescriptorSegment::new("Thing", SegmentKind::Type),
            ],
        ),
    );
    let refs = store.references_of(&thing).unwrap();
    assert_eq!(refs.len(), 1, "one module-scope reference");
    // Enclosed by no narrower declaration: attributed to the module (None), never a fabricated one.
    assert_eq!(
        refs[0].enclosing_id, None,
        "module-scope reference attributes to the module"
    );
}

// _(Ingest policy — local symbols)_ — a parameter or let-binding does not appear in the
// persisted symbol table and contributes no occurrence, even when the backend gave it a descriptor.
#[test]
fn local_symbols_are_excluded() {
    // Add the `c` let-binding to the fixture as a symbol of the given class, with a descriptor that
    // would give it a row and an aligned occurrence if it were in-workspace.
    let ingest_binding = |class: SymbolClass| {
        let mut index = support::fixture_index();
        index.symbols.push(ExtractedSymbol {
            descriptor: Some(Descriptor::new(
                "mycrate",
                vec![DescriptorSegment::new("c", SegmentKind::Term)],
            )),
            kind: SymbolKind::Other,
            class,
            occurrences: vec![ExtractedOccurrence {
                document_path: support::DOC.to_string(),
                range: SourceRange::new(7, 12, 7, 13), // the `c` let-binding
                role: OccurrenceRole::Definition,
            }],
        });
        let mut store = GraphStore::open_in_memory().unwrap();
        ingest(&mut store, &ws(), Some(WS_ROOT), &index, &sources()).unwrap();
        store
    };
    let binding_id = id_of(&[("c", SegmentKind::Term)]);

    // Control: the same binding as an in-workspace symbol persists a row and an occurrence.
    let control = ingest_binding(SymbolClass::InWorkspace);
    assert!(
        !control.symbols_by_shortname("c").unwrap().is_empty(),
        "control: an in-workspace binding persists a row"
    );
    assert_eq!(control.occurrences_of(&binding_id).unwrap().len(), 1);

    let store = ingest_binding(SymbolClass::Local);
    assert!(
        store.symbols_by_shortname("c").unwrap().is_empty(),
        "local binding must not be persisted"
    );
    assert!(
        store.occurrences_of(&binding_id).unwrap().is_empty(),
        "local binding contributes no occurrence"
    );
}

// _(Ingest policy — external symbols)_ — a reference to a third-party symbol persists under
// the external class with no fabricated definition span and no tier content.
#[test]
fn external_symbol_persists_without_definition_span() {
    // A symbol referenced but never defined in the workspace → external.
    let source = "fn f() { g(); }\n";
    let g_col = source.find("g(").unwrap() as u32;
    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "m.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![
            ExtractedSymbol {
                descriptor: Some(Descriptor::new(
                    "c",
                    vec![DescriptorSegment::new("f", SegmentKind::Method)],
                )),
                kind: SymbolKind::Function,
                class: SymbolClass::InWorkspace,
                occurrences: vec![ExtractedOccurrence {
                    document_path: "m.rs".to_string(),
                    range: SourceRange::new(0, 3, 0, 4),
                    role: OccurrenceRole::Definition,
                }],
            },
            ExtractedSymbol {
                descriptor: Some(Descriptor::new(
                    "thirdparty",
                    vec![DescriptorSegment::new("g", SegmentKind::Method)],
                )),
                kind: SymbolKind::Function,
                class: SymbolClass::External,
                occurrences: vec![ExtractedOccurrence {
                    document_path: "m.rs".to_string(),
                    range: SourceRange::new(0, g_col, 0, g_col + 1),
                    role: OccurrenceRole::Reference,
                }],
            },
        ],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let g = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("thirdparty", vec![DescriptorSegment::new("g", SegmentKind::Method)]),
    );
    let sym = store.symbol(&g).unwrap().expect("external symbol persisted");
    assert_eq!(sym.class, PersistedClass::External);
    assert!(sym.span.is_none(), "external symbol has no fabricated definition span");
    assert!(sym.span_text.is_none());
    // An external symbol carries no definition span, so it carries no signature or interface tier.
    assert_eq!(
        sym.signature_text, None,
        "an external symbol persists no signature tier"
    );
    assert_eq!(
        sym.interface_text, None,
        "an external symbol persists no interface tier"
    );
}

// _(Join alignment accounting — conservation)_ — aligned + text-mismatch + semantic-only == total
// semantic occurrences processed.
#[test]
fn accounting_conserves_occurrence_total() {
    // A mixed fixture: the all-aligned base plus one text-mismatch occurrence (a location spelling
    // a different token) and one semantic-only occurrence (a location with no syntax), so every
    // semantic-side outcome contributes a non-zero term to the sum.
    let mut index = support::fixture_index();
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "mycrate",
            vec![DescriptorSegment::new("drifted", SegmentKind::Term)],
        )),
        kind: SymbolKind::Constant,
        class: SymbolClass::InWorkspace,
        // Points at "Client" on line 1 (cols 15..21), which does not spell "drifted" → mismatch.
        occurrences: vec![ExtractedOccurrence {
            document_path: support::DOC.to_string(),
            range: SourceRange::new(1, 15, 1, 21),
            role: OccurrenceRole::Definition,
        }],
    });
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "mycrate",
            vec![DescriptorSegment::new("ghost", SegmentKind::Method)],
        )),
        kind: SymbolKind::Method,
        class: SymbolClass::InWorkspace,
        // Far past the end of the source: no syntactic construct → semantic-only.
        occurrences: vec![ExtractedOccurrence {
            document_path: support::DOC.to_string(),
            range: SourceRange::new(90, 0, 90, 5),
            role: OccurrenceRole::Reference,
        }],
    });
    let total_occurrences: u64 = index.symbols.iter().map(|s| s.occurrences.len() as u64).sum();

    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &sources()).unwrap();
    let meta = store.read_metadata().unwrap().unwrap();

    // Every semantic-side term is non-zero, so the conservation claim is exercised across a real mix.
    assert!(
        meta.accounting.aligned_total() > 0,
        "mixed fixture has aligned occurrences"
    );
    assert!(
        meta.accounting.text_mismatch > 0,
        "mixed fixture has a text-mismatch occurrence"
    );
    assert!(
        meta.accounting.semantic_only > 0,
        "mixed fixture has a semantic-only occurrence"
    );
    assert_eq!(
        meta.accounting.total_semantic(),
        total_occurrences,
        "three semantic counts conserve the total"
    );

    // Every Python-rule bucket is a write-site of the same conserved sum: an index mixing
    // module-name, self-name, module-marker, and import-alias acceptances with an exact acceptance
    // and a text mismatch still conserves its occurrence total.
    let py_source = "shapes\npkg\nfrom m import n as c\nc\nMODULE_NAME = __name__\n";
    let py_module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("pkg", SegmentKind::Module),
                DescriptorSegment::new("shapes", SegmentKind::Module),
            ],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            // "shapes" (line 0) aligns under the module-name rule; "pkg" (line 1) is refused.
            py_occ("m.py", 0, 0, 6, OccurrenceRole::Reference),
            py_occ("m.py", 1, 0, 3, OccurrenceRole::Reference),
        ],
    };
    // The document's own module: its zero-width origin marker aligns under the module-marker rule
    // and anchors the document→module map for the self-name term below.
    let py_own_module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("pkg", SegmentKind::Module),
                DescriptorSegment::new("m", SegmentKind::Module),
            ],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", 0, 0, 0, OccurrenceRole::Definition)],
    };
    // The bare-namespace module shape a `__name__` occurrence resolves to (line 4, cols 14..22).
    let py_self_name = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("pkg", SegmentKind::Module),
                DescriptorSegment::new("m", SegmentKind::Module),
            ],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::External,
        occurrences: vec![py_occ("m.py", 4, 14, 22, OccurrenceRole::Reference)],
    };
    // An aliased symbol: exact at the binding target `n` (line 2), import-alias at the `c` use
    // (line 3).
    let py_aliased = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("n", SegmentKind::Term),
            ],
        )),
        kind: SymbolKind::Constant,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            py_occ("m.py", 2, 14, 15, OccurrenceRole::Reference),
            py_occ("m.py", 3, 0, 1, OccurrenceRole::Reference),
        ],
    };
    let py_index = py_synthetic_index(vec![py_module, py_own_module, py_self_name, py_aliased]);
    let py_total: u64 = py_index.symbols.iter().map(|s| s.occurrences.len() as u64).sum();
    let mut py_store = GraphStore::open_in_memory().unwrap();
    let py_src = vec![("m.py".to_string(), py_source.to_string())];
    ingest(&mut py_store, &ws(), Some(WS_ROOT), &py_index, &py_src).unwrap();
    let py_acc = py_store.read_metadata().unwrap().unwrap().accounting;
    for (bucket, count) in [
        ("aligned_module_name", py_acc.accepted(AlignmentRule::ModuleName)),
        ("aligned_self_name", py_acc.accepted(AlignmentRule::SelfName)),
        ("aligned_module_marker", py_acc.accepted(AlignmentRule::ModuleMarker)),
        ("aligned_import_alias", py_acc.accepted(AlignmentRule::ImportAlias)),
        ("aligned_exact", py_acc.accepted(AlignmentRule::Exact)),
        ("text_mismatch", py_acc.text_mismatch),
    ] {
        assert!(count > 0, "{bucket} contributes a non-zero term: {py_acc:?}");
    }
    assert_eq!(
        py_acc.total_semantic(),
        py_total,
        "the sum including every Python-rule bucket conserves the occurrence total"
    );
}

// _(Source discovery excludes undecodable files — join-side)_ — an occurrence in a document that
// source discovery excluded (its bytes not valid UTF-8) has no entry in the sources passed to
// `ingest`, exactly as an undecodable file leaves no entry once discovery skips it. The join counts
// such an occurrence semantic-only rather than aligning or dropping it, and the occurrence total
// still conserves across the fixture's aligned occurrences plus the excluded one.
#[test]
fn an_excluded_documents_occurrence_is_semantic_only() {
    let mut index = support::fixture_index();
    index.documents.push(SourceDocument {
        path: "excluded.rs".to_string(),
        encoding: PositionEncoding::Utf8,
    });
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "mycrate",
            vec![DescriptorSegment::new("undecodable", SegmentKind::Term)],
        )),
        kind: SymbolKind::Function,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "excluded.rs".to_string(),
            range: SourceRange::new(0, 0, 0, 5),
            role: OccurrenceRole::Definition,
        }],
    });
    let total_occurrences: u64 = index.symbols.iter().map(|s| s.occurrences.len() as u64).sum();

    // `sources()` supplies the fixture's decodable documents only — "excluded.rs" is absent, exactly
    // as discovery leaves it once the file is skipped.
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &sources()).unwrap();

    assert_eq!(
        acc.semantic_only, 1,
        "the excluded document's occurrence has no source to align against"
    );
    assert!(acc.aligned_total() > 0, "the fixture's other documents still align");
    assert_eq!(
        acc.total_semantic(),
        total_occurrences,
        "the excluded occurrence still counts toward the conserved total"
    );
    let undecodable_id = id_of(&[("undecodable", SegmentKind::Term)]);
    assert!(
        store.occurrences_of(&undecodable_id).unwrap().is_empty(),
        "no occurrence is persisted for a symbol whose only location is in an excluded document"
    );
    assert!(
        store.symbol(&undecodable_id).unwrap().is_none(),
        "no row is persisted either: a symbol found only in an excluded document has nothing to be \
         found by, and must not answer as a hollow, contentless `Found`"
    );

    // The query surface agrees: `get` and `find` both report absence rather than a contentless
    // `Found`, which is the shape a caller would otherwise mistake for a real answer.
    use silent_cartographer::query::output::Outcome;
    use silent_cartographer::query::{Detail, QueryEngine};
    let engine = QueryEngine::new(&store, support::provenance(), content_hash(&sources()), None);
    let get_answer = engine.get("mycrate::undecodable", Detail::Signature, None, 1).unwrap();
    assert!(
        matches!(get_answer.outcome, Outcome::Absent),
        "get reports absence for a symbol only ever seen in an excluded document: {:?}",
        get_answer.outcome
    );
    let find_answer = engine.find("undecodable").unwrap();
    assert!(
        matches!(find_answer.outcome, Outcome::Absent),
        "find reports absence too: {:?}",
        find_answer.outcome
    );
}

// _(Workspace-namespaced identity — persisted path)_ — the same descriptor ingested under two
// workspaces persists two distinct symbols, and queries do not conflate them. A store holds exactly
// one build (whole-build supersession), so each workspace builds into its own store; the identities
// stay distinct across them, which is what keeps the future multi-workspace surface designable.
#[test]
fn two_workspace_ingest_persists_distinct_symbols() {
    use silent_cartographer::query::resolve::{Resolution, resolve};

    let index = support::fixture_index();
    let src = sources();
    let ws_a = WorkspaceId::new("workspace-a");
    let ws_b = WorkspaceId::new("workspace-b");
    let mut store_a = GraphStore::open_in_memory().unwrap();
    let mut store_b = GraphStore::open_in_memory().unwrap();
    ingest(&mut store_a, &ws_a, Some(WS_ROOT), &index, &src).unwrap();
    ingest(&mut store_b, &ws_b, Some(WS_ROOT), &index, &src).unwrap();

    let descriptor = Descriptor::new(
        "mycrate",
        vec![
            DescriptorSegment::new("net", SegmentKind::Module),
            DescriptorSegment::new("Client", SegmentKind::Type),
            DescriptorSegment::new("connect", SegmentKind::Method),
        ],
    );
    let id_a = silent_cartographer::identity::project_one(&ws_a, &descriptor);
    let id_b = silent_cartographer::identity::project_one(&ws_b, &descriptor);
    assert_ne!(id_a, id_b, "the two workspace projections are distinct identities");

    // Each is persisted as its own row, under its own workspace-namespaced identity.
    let row_a = store_a.symbol(&id_a).unwrap().expect("workspace-a symbol persisted");
    let row_b = store_b.symbol(&id_b).unwrap().expect("workspace-b symbol persisted");
    assert_ne!(row_a.canonical_id, row_b.canonical_id);

    // Identity-tier resolution round-trips each to exactly its own symbol — never the other's.
    match resolve(&store_a, id_a.as_str()).unwrap() {
        Resolution::Unique(row) => assert_eq!(row.canonical_id, id_a),
        other => panic!("expected unique for identity a, got {other:?}"),
    }
    match resolve(&store_b, id_b.as_str()).unwrap() {
        Resolution::Unique(row) => assert_eq!(row.canonical_id, id_b),
        other => panic!("expected unique for identity b, got {other:?}"),
    }
    // No conflation: neither store answers for the other workspace's identity.
    match resolve(&store_a, id_b.as_str()).unwrap() {
        Resolution::None => {}
        other => panic!("workspace-a's store must not answer for workspace-b's identity: {other:?}"),
    }

    // The shared qualified name resolves within each store to exactly that workspace's symbol.
    match resolve(&store_a, "net::Client::connect").unwrap() {
        Resolution::Unique(row) => assert_eq!(row.canonical_id, id_a),
        other => panic!("expected workspace-a's own symbol, got {other:?}"),
    }
    match resolve(&store_b, "net::Client::connect").unwrap() {
        Resolution::Unique(row) => assert_eq!(row.canonical_id, id_b),
        other => panic!("expected workspace-b's own symbol, got {other:?}"),
    }
}

/// A source with two structs the semantic backend describes with the identical resolved descriptor
/// `dupcrate::Widget` — the rust-analyzer true-duplicate defect — plus a reference to that descriptor.
const DUP_SOURCE: &str = "\
struct Widget;
struct Widget;
fn use_widget() {
    let _w: Widget = Widget;
}
";

/// An index over [`DUP_SOURCE`]: two `Widget` definitions sharing one descriptor, and one reference.
///
/// The reference is attached to the first twin symbol (as a backend would, unable to disambiguate);
/// the join must nonetheless refuse to attribute it to either twin.
fn duplicate_index() -> ExtractedIndex {
    let widget_descriptor = || Descriptor::new("dupcrate", vec![DescriptorSegment::new("Widget", SegmentKind::Type)]);
    // "Widget" name tokens: def at line 0 cols 7..13, def at line 1 cols 7..13; the reference on
    // line 3 is the second "Widget" there (cols 21..27).
    let twin_a = ExtractedSymbol {
        descriptor: Some(widget_descriptor()),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            ExtractedOccurrence {
                document_path: "dup.rs".to_string(),
                range: SourceRange::new(0, 7, 0, 13),
                role: OccurrenceRole::Definition,
            },
            // A reference the backend arbitrarily hung on twin_a — must not be attributed to it.
            ExtractedOccurrence {
                document_path: "dup.rs".to_string(),
                range: SourceRange::new(3, 21, 3, 27),
                role: OccurrenceRole::Reference,
            },
        ],
    };
    let twin_b = ExtractedSymbol {
        descriptor: Some(widget_descriptor()),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "dup.rs".to_string(),
            range: SourceRange::new(1, 7, 1, 13),
            role: OccurrenceRole::Definition,
        }],
    };
    ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "dup.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![twin_a, twin_b],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    }
}

// _(Two duplicates keep separate definition locations)_ —
// each definition occurrence of a duplicated descriptor attaches to the definition at its own
// location.
#[test]
fn duplicate_definitions_attach_by_co_location() {
    let mut store = GraphStore::open_in_memory().unwrap();
    let index = duplicate_index();
    let src = vec![("dup.rs".to_string(), DUP_SOURCE.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    // Two definitions aligned (each at its own location); the lone reference did not.
    assert_eq!(
        acc.aligned_total(),
        2,
        "both duplicate definitions align by co-location"
    );

    // The two twins carry distinct identities and each persists its own definition span.
    let twins = store.symbols_by_shortname("Widget").unwrap();
    assert_eq!(twins.len(), 2, "two distinct Widget symbols persisted: {twins:?}");
    for twin in &twins {
        let def_occs = store.occurrences_of(&twin.canonical_id).unwrap();
        // Each twin owns exactly one definition occurrence at its own location; no reference.
        assert_eq!(def_occs.len(), 1, "twin owns only its own definition: {def_occs:?}");
        assert_eq!(def_occs[0].role, "definition");
    }
    // The two definition spans are distinct (line 0 vs line 1) — co-location, not conflation.
    let spans: std::collections::HashSet<_> = twins
        .iter()
        .flat_map(|t| store.occurrences_of(&t.canonical_id).unwrap())
        .map(|o| o.span)
        .collect();
    assert_eq!(spans.len(), 2, "definitions attach to distinct locations");
}

// _(A reference outside every duplicate's unit is ambiguous)_ — a
// reference of a duplicated descriptor is recorded duplicate-ambiguous and attributed to no twin.
#[test]
fn duplicate_reference_is_ambiguous_and_unattributed() {
    let mut store = GraphStore::open_in_memory().unwrap();
    let index = duplicate_index();
    let src = vec![("dup.rs".to_string(), DUP_SOURCE.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(acc.duplicate_ambiguous, 1, "the reference is typed duplicate-ambiguous");

    // No twin has a persisted reference occurrence — the reference is attributed to none.
    let twins = store.symbols_by_shortname("Widget").unwrap();
    for twin in &twins {
        let refs = store.references_of(&twin.canonical_id).unwrap();
        assert!(refs.is_empty(), "no twin owns the ambiguous reference: {refs:?}");
    }

    // It is persisted as an inspectable discrepancy of kind duplicate_ambiguous instead.
    let rows = store.all_discrepancies().unwrap();
    assert!(
        rows.iter()
            .any(|r| r.outcome == "duplicate_ambiguous" && r.expected_name == "Widget"),
        "the ambiguous reference is recorded as a discrepancy: {rows:?}"
    );
}

// _(A descriptor with one definition has no ambiguous references)_ —
// references of a single-definition descriptor attribute through the ordinary guarded join.
#[test]
fn unduplicated_references_are_never_marked_ambiguous() {
    // The standard fixture has no duplicated descriptors; `connect` is referenced once inside a
    // closure and must attribute through the guarded join, never duplicate-ambiguous.
    let store = ingest_fixture();
    let meta = store.read_metadata().unwrap().unwrap();
    assert_eq!(
        meta.accounting.duplicate_ambiguous, 0,
        "no duplicate-ambiguous outcomes on an unduplicated fixture"
    );
    // connect's reference attributed normally (to `open`).
    let refs = store.references_of(&connect_id()).unwrap();
    assert_eq!(refs.len(), 1, "the single-definition reference attributes normally");
    assert_eq!(refs[0].enclosing_id, Some(open_id()));
    // No discrepancy rows for the all-aligned fixture.
    assert!(
        store.all_discrepancies().unwrap().is_empty(),
        "no discrepancies on an aligned build"
    );
}

// _(Join alignment accounting — conservation)_ — with non-zero counts in all four semantic-side
// buckets, their sum equals the total occurrences processed.
#[test]
fn accounting_conserves_with_four_buckets() {
    // Extend the duplicate fixture with a text-mismatch and a semantic-only occurrence so every one
    // of the four semantic-side buckets carries a non-zero term.
    let mut index = duplicate_index();
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "dupcrate",
            vec![DescriptorSegment::new("drifted", SegmentKind::Term)],
        )),
        kind: SymbolKind::Constant,
        class: SymbolClass::InWorkspace,
        // Points at "Widget" on line 0, which does not spell "drifted" → text-mismatch.
        occurrences: vec![ExtractedOccurrence {
            document_path: "dup.rs".to_string(),
            range: SourceRange::new(0, 7, 0, 13),
            role: OccurrenceRole::Definition,
        }],
    });
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "dupcrate",
            vec![DescriptorSegment::new("ghost", SegmentKind::Method)],
        )),
        kind: SymbolKind::Method,
        class: SymbolClass::InWorkspace,
        // Far past the end of the source → semantic-only.
        occurrences: vec![ExtractedOccurrence {
            document_path: "dup.rs".to_string(),
            range: SourceRange::new(90, 0, 90, 5),
            role: OccurrenceRole::Definition,
        }],
    });
    let total: u64 = index.symbols.iter().map(|s| s.occurrences.len() as u64).sum();

    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("dup.rs".to_string(), DUP_SOURCE.to_string())];
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();
    let acc = store.read_metadata().unwrap().unwrap().accounting;

    assert!(acc.aligned_total() > 0, "aligned term non-zero");
    assert!(acc.text_mismatch > 0, "text-mismatch term non-zero");
    assert!(acc.semantic_only > 0, "semantic-only term non-zero");
    assert!(acc.duplicate_ambiguous > 0, "duplicate-ambiguous term non-zero");
    assert_eq!(
        acc.total_semantic(),
        total,
        "the four semantic counts conserve the occurrence total"
    );
}

// _(Join discrepancies are inspectable)_ — a text-mismatch occurrence persists location, kind,
// expected name, and found source text, retrievable after the build.
#[test]
fn text_mismatch_detail_is_persisted() {
    // `alpha` points at a location spelling `beta` → text-mismatch with a found token.
    let source = "let alpha = 1;\nlet beta = 2;\n";
    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "m.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![ExtractedSymbol {
            descriptor: Some(Descriptor::new(
                "c",
                vec![DescriptorSegment::new("alpha", SegmentKind::Term)],
            )),
            kind: SymbolKind::Constant,
            class: SymbolClass::InWorkspace,
            occurrences: vec![ExtractedOccurrence {
                document_path: "m.rs".to_string(),
                range: SourceRange::new(1, 4, 1, 8),
                role: OccurrenceRole::Definition,
            }],
        }],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let rows = store.all_discrepancies().unwrap();
    let row = rows
        .iter()
        .find(|r| r.expected_name == "alpha")
        .expect("the mismatch is persisted");
    assert_eq!(row.outcome, "text_mismatch");
    assert_eq!(row.document_path, "m.rs");
    assert_eq!(row.found_text.as_deref(), Some("beta"), "the found token is persisted");
    let span = row
        .span
        .expect("a mismatch at a normalized location carries a real span");
    assert!(span.1 > span.0, "a real location span is persisted: {row:?}");
}

// _(Join discrepancies are inspectable — supersession branch)_ — discrepancy rows from a prior build
// are absent after a new build of changed sources.
#[test]
fn discrepancies_are_superseded_per_build() {
    let mut store = GraphStore::open_in_memory().unwrap();

    // First build: a text-mismatch on `alpha`.
    let source1 = "let alpha = 1;\nlet beta = 2;\n";
    let index1 = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "m.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![ExtractedSymbol {
            descriptor: Some(Descriptor::new(
                "c",
                vec![DescriptorSegment::new("alpha", SegmentKind::Term)],
            )),
            kind: SymbolKind::Constant,
            class: SymbolClass::InWorkspace,
            occurrences: vec![ExtractedOccurrence {
                document_path: "m.rs".to_string(),
                range: SourceRange::new(1, 4, 1, 8),
                role: OccurrenceRole::Definition,
            }],
        }],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &index1,
        &[("m.rs".to_string(), source1.to_string())],
    )
    .unwrap();
    assert!(
        store
            .all_discrepancies()
            .unwrap()
            .iter()
            .any(|r| r.expected_name == "alpha"),
        "first build's discrepancy is present"
    );

    // Second build over an all-aligned source: the prior discrepancy must not survive.
    let index2 = support::fixture_index();
    let src2 = sources();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index2, &src2).unwrap();
    let rows = store.all_discrepancies().unwrap();
    assert!(
        !rows.iter().any(|r| r.expected_name == "alpha"),
        "the prior build's discrepancy is wholly superseded: {rows:?}"
    );
}

// _(Join discrepancies are inspectable — unnormalizable branch)_ — a discrepancy whose coordinates
// cannot be normalized persists its span as typed absence, never a fabricated location; a
// duplicate-ambiguous row, whose coordinates do normalize, carries its real span.
#[test]
fn unnormalizable_span_is_typed_absence_and_ambiguous_span_is_real() {
    // The duplicate fixture yields one duplicate-ambiguous reference with a real location; add a
    // symbol whose occurrence lies far past the end of the source, so its coordinates cannot
    // normalize.
    let mut index = duplicate_index();
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "dupcrate",
            vec![DescriptorSegment::new("ghost", SegmentKind::Method)],
        )),
        kind: SymbolKind::Method,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "dup.rs".to_string(),
            range: SourceRange::new(90, 0, 90, 5),
            role: OccurrenceRole::Definition,
        }],
    });
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("dup.rs".to_string(), DUP_SOURCE.to_string())];
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let rows = store.all_discrepancies().unwrap();

    // The unnormalizable occurrence's span is typed absence — no fabricated (0, 0).
    let ghost = rows
        .iter()
        .find(|r| r.expected_name == "ghost")
        .expect("the unnormalizable occurrence is persisted");
    assert_eq!(ghost.outcome, "semantic_only");
    assert_eq!(ghost.span, None, "unnormalizable coordinates persist as typed absence");

    // The duplicate-ambiguous reference carries its real normalized byte span: the second `Widget`
    // on the `let` line, i.e. the fourth `Widget` token in the source.
    let widget_ref = DUP_SOURCE.match_indices("Widget").nth(3).expect("reference token").0;
    let ambiguous = rows
        .iter()
        .find(|r| r.outcome == "duplicate_ambiguous")
        .expect("the ambiguous reference is persisted");
    assert_eq!(
        ambiguous.span,
        Some((widget_ref, widget_ref + "Widget".len())),
        "the duplicate-ambiguous row carries its real normalized span"
    );
}

// _(Join discrepancies are inspectable — truncation bound)_ — a mismatch whose found text exceeds
// the persistence bound is classified on the full text and cut at the character bound.
#[test]
fn oversized_found_text_is_classified_on_the_full_text_and_cut_at_the_character_bound() {
    use silent_cartographer::graph::store::QUOTED_TEXT_MAX_CHARS;

    // An identifier of 1 ASCII character + 200 two-byte `é`s: one character past the bound, so a
    // byte-counted cut would split an `é`. The expected name is exactly the first 200 characters — so
    // if classification ran on the cut text the two would compare equal and the occurrence would
    // silently align; classification on the full text keeps it a mismatch.
    let found_ident = format!("a{}", "é".repeat(QUOTED_TEXT_MAX_CHARS));
    assert_eq!(
        found_ident.chars().count(),
        QUOTED_TEXT_MAX_CHARS + 1,
        "test setup: one character past the bound"
    );
    let expected_name = format!("a{}", "é".repeat(QUOTED_TEXT_MAX_CHARS - 1));
    let source = format!("let {found_ident} = 1;\n");

    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "m.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![ExtractedSymbol {
            descriptor: Some(Descriptor::new(
                "c",
                vec![DescriptorSegment::new(expected_name.clone(), SegmentKind::Term)],
            )),
            kind: SymbolKind::Constant,
            class: SymbolClass::InWorkspace,
            // The occurrence covers the oversized identifier (UTF-8 columns are bytes).
            occurrences: vec![ExtractedOccurrence {
                document_path: "m.rs".to_string(),
                range: SourceRange::new(0, 4, 0, 4 + found_ident.len() as u32),
                role: OccurrenceRole::Definition,
            }],
        }],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source)];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    // Classified on the full text: a mismatch, not a silent alignment against the cut text.
    assert_eq!(
        acc.text_mismatch, 1,
        "the equality check runs on the full text before the cut"
    );
    assert_eq!(acc.aligned_total(), 0);

    let rows = store.all_discrepancies().unwrap();
    let row = rows
        .iter()
        .find(|r| r.expected_name == expected_name)
        .expect("the mismatch is persisted");
    let found = row.found_text.as_deref().expect("found text persisted");
    // Cut to the bound in whole characters: the 201st character is dropped, and the persisted text
    // is valid UTF-8 by construction (it is a `str`).
    assert_eq!(
        found, expected_name,
        "the cut keeps exactly the first {QUOTED_TEXT_MAX_CHARS} characters"
    );
    assert!(row.found_text_shortened, "the cut is marked");
}

// _(Guarded positional join — crate-root branch)_ — a use-site reference to an external crate root,
// spelled with the package name (underscored where the package is hyphenated), aligns under the
// crate-root rule.
#[test]
fn crate_root_reference_aligns_on_package_name() {
    let source = "use ext_pkg::Thing;\nfn f() {}\n";
    let tok = source.find("ext_pkg").unwrap();
    let (line, col) = line_col(source, tok);
    // The package is `ext-pkg` (hyphen), the source token `ext_pkg` (underscore) — the crates.io
    // equivalence the rule normalizes.
    let root = one_occ_symbol(
        "ext-pkg",
        &[("crate", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::External,
        "m.rs",
        SourceRange::new(line, col, line, col + 7),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![root]),
        &src,
    )
    .unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::CrateRoot),
        1,
        "package-name token accepted by crate-root"
    );
    assert_eq!(acc.text_mismatch, 0, "not refused as a mismatch");
    let id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("ext-pkg", vec![DescriptorSegment::new("crate", SegmentKind::Module)]),
    );
    let occs = store.occurrences_of(&id).unwrap();
    assert_eq!(occs.len(), 1, "the crate-root reference is persisted");
    assert_eq!(occs[0].rule, "crate_root", "the attribution carries its rule");
    // The package-name carve-out is scoped to duplicated groups: a unique crate root's package-name
    // reference flows through the ordinary join with no locality tag.
    assert_eq!(
        occs[0].locality, None,
        "an unduplicated crate-root attribution carries no locality provenance"
    );
}

// _(Guarded positional join — crate-root branch)_ — a crate-root descriptor of package `ext-pkg` at a
// token spelling any other identifier is refused: the rule accepts only the package's own name.
#[test]
fn crate_root_at_another_identifier_stays_refused() {
    let ingest_token = |token: &str| {
        let source = format!("use {token}::Thing;\nfn f() {{}}\n");
        let (line, col) = line_col(&source, source.find(token).unwrap());
        let root = one_occ_symbol(
            "ext-pkg",
            &[("crate", SegmentKind::Module)],
            SymbolKind::Module,
            SymbolClass::External,
            "m.rs",
            SourceRange::new(line, col, line, col + token.len() as u32),
            OccurrenceRole::Reference,
        );
        let mut store = GraphStore::open_in_memory().unwrap();
        ingest(
            &mut store,
            &ws(),
            Some(WS_ROOT),
            &one_doc_index("m.rs", vec![root]),
            &[("m.rs".to_string(), source)],
        )
        .unwrap()
    };

    let own = ingest_token("ext_pkg");
    assert_eq!(
        own.accepted(AlignmentRule::CrateRoot),
        1,
        "control: the package's own name"
    );

    let other = ingest_token("other_pkg");
    assert_eq!(other.accepted(AlignmentRule::CrateRoot), 0);
    assert_eq!(
        other.text_mismatch, 1,
        "the identifier spelling another name is refused"
    );
    assert_eq!(other.aligned_total(), 0);
}

// _(Guarded positional join — crate-root branch)_ — a `crate::` path segment aligns under the
// crate-root rule via the `crate` keyword's own node kind.
#[test]
fn crate_keyword_reference_aligns_under_crate_root() {
    let source = "mod thing { pub struct Thing; }\nuse crate::thing::Thing;\n";
    let tok = source.find("crate::").unwrap();
    let (line, col) = line_col(source, tok);
    let root = one_occ_symbol(
        "mycrate",
        &[("crate", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(line, col, line, col + 5),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![root]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::CrateRoot),
        1,
        "the `crate` keyword is accepted by crate-root"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — operator branch)_ — a try-expression occurrence for `branch` aligns
// under the operator-desugar rule.
#[test]
fn try_expression_aligns_for_branch() {
    let source = "fn f(x: Option<u8>) -> Option<u8> { Some(x?) }\n";
    let q = source.find('?').unwrap();
    let (line, col) = line_col(source, q);
    let branch = one_occ_symbol(
        "core",
        &[
            ("ops", SegmentKind::Module),
            ("Try", SegmentKind::Type),
            ("branch", SegmentKind::Method),
        ],
        SymbolKind::Method,
        SymbolClass::External,
        "m.rs",
        SourceRange::new(line, col, line, col + 1),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![branch]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::OperatorDesugar),
        1,
        "`?` accepted for `branch`"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — operator branch)_ — a binary-operator occurrence whose single-byte
// span sits on the whitespace beside the sigil (the live rust-analyzer shape) still aligns via the
// syntax-tree construct.
#[test]
fn operator_span_adjacent_to_sigil_aligns() {
    let source = "fn f(a: u8, b: u8) -> u8 { a + b }\n";
    let space = source.find(" + ").unwrap(); // the whitespace before `+`, not the sigil itself
    let (line, col) = line_col(source, space);
    let add = one_occ_symbol(
        "core",
        &[
            ("ops", SegmentKind::Module),
            ("Add", SegmentKind::Type),
            ("add", SegmentKind::Method),
        ],
        SymbolKind::Method,
        SymbolClass::External,
        "m.rs",
        SourceRange::new(line, col, line, col + 1),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![add]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::OperatorDesugar),
        1,
        "adjacent span matched by construct"
    );
    assert_eq!(
        acc.text_mismatch, 0,
        "byte-equality against the sigil would have refused this"
    );
}

// _(Guarded positional join — refusal branch)_ — a method outside the correspondence, failing
// name-token equality, stays refused: the rules extend the guard, they do not loosen it.
#[test]
fn method_outside_correspondence_stays_refused() {
    let source = "fn frobnicate() {}\nfn g() { frobnicate(); }\n";
    let call = source.rfind("frobnicate").unwrap();
    let (line, col) = line_col(source, call);
    let compute = one_occ_symbol(
        "c",
        &[("compute", SegmentKind::Method)],
        SymbolKind::Method,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(line, col, line, col + 10),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![compute]),
        &src,
    )
    .unwrap();
    assert_eq!(acc.text_mismatch, 1, "no rule accepts a name-shaped drift");
    assert_eq!(acc.aligned_total(), 0);
    assert_eq!(
        acc.accepted(AlignmentRule::OperatorDesugar),
        0,
        "`compute` is not in the correspondence"
    );
}

// _(Guarded positional join — module-span branch)_ — a module definition spanning its whole
// document aligns under the module-span rule.
#[test]
fn module_definition_spanning_whole_document_aligns() {
    let source = "fn a() {}\n";
    let module = one_occ_symbol(
        "mycrate",
        &[("mymod", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "mymod.rs",
        // Line 1, char 0 is one past the final newline: the whole document.
        SourceRange::new(0, 0, 1, 0),
        OccurrenceRole::Definition,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("mymod.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("mymod.rs", vec![module]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::ModuleSpan),
        1,
        "whole-document module definition accepted"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Kind-scoped rules are language-gated)_ — the Python module-marker rule never evaluates for a
// Rust document: a zero-width module definition at the origin of a non-empty Rust document is
// refused, where the same occurrence in a Python document aligns under the module-marker rule.
#[test]
fn zero_width_module_definition_stays_refused_for_rust() {
    let source = "fn a() {}\n";
    let marker = |path: &str| {
        one_occ_symbol(
            "mycrate",
            &[("mymod", SegmentKind::Module)],
            SymbolKind::Module,
            SymbolClass::InWorkspace,
            path,
            SourceRange::new(0, 0, 0, 0),
            OccurrenceRole::Definition,
        )
    };

    // Control: in a Python document the same marker aligns under the module-marker rule.
    let mut py_index = py_synthetic_index(vec![marker("m.py")]);
    py_index.documents[0].path = "m.py".to_string();
    let mut py_store = GraphStore::open_in_memory().unwrap();
    let py_acc = ingest(
        &mut py_store,
        &ws(),
        Some(WS_ROOT),
        &py_index,
        &[("m.py".to_string(), source.to_string())],
    )
    .unwrap();
    assert_eq!(
        py_acc.accepted(AlignmentRule::ModuleMarker),
        1,
        "control: Python accepts it"
    );

    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![marker("m.rs")]),
        &[("m.rs".to_string(), source.to_string())],
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::ModuleMarker),
        0,
        "module-marker is Python's rule"
    );
    assert_eq!(
        acc.accepted(AlignmentRule::ModuleSpan),
        0,
        "a zero-width span is not the whole non-empty document"
    );
    assert_eq!(acc.aligned_total(), 0);
    assert_eq!(acc.text_mismatch, 1, "the occurrence is refused");
}

// _(Guarded positional join — module-span negative branch)_ — a whole-document span on a non-module
// is not accepted by the module-span rule.
#[test]
fn whole_document_span_on_non_module_stays_refused() {
    let source = "fn a() {}\n";
    let not_a_module = one_occ_symbol(
        "mycrate",
        &[("Thing", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(0, 0, 1, 0),
        OccurrenceRole::Definition,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![not_a_module]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::ModuleSpan),
        0,
        "module-span is gated on the module kind"
    );
    assert_eq!(acc.aligned_total(), 0);
    assert_eq!(acc.text_mismatch, 1, "the non-module whole-document span is refused");
}

/// The tier content the syntax layer computes for the declaration named `name` in `source` — used to
/// derive a persistence-wiring test's expectation independently of hand-computed literals (tier
/// extraction itself is exercised directly in `graph::syntax`'s own tests).
fn declaration_tiers_by_name(
    source: &str,
    language: silent_cartographer::graph::syntax::Language,
    name: &str,
) -> silent_cartographer::graph::syntax::DeclarationTiers {
    let tree = silent_cartographer::graph::syntax::SyntaxTree::parse(source, language).unwrap();
    let decl = tree
        .all_declarations()
        .into_iter()
        .find(|d| tree.text_at(d.name_span) == Some(name))
        .unwrap_or_else(|| panic!("declaration named {name} not found"));
    tree.declaration_tiers(&decl)
}

// _(Scenario: Documented Rust function tiers)_, _(Scenario: Undocumented symbol falls back to
// signature)_ — a built Rust workspace persists tiers for a documented function (signature excludes
// its body, interface additionally carries the doc comment), an undocumented function (interface
// equal to signature), and a `const` (signature ends before its value).
#[test]
fn rust_build_persists_signature_and_interface_tiers() {
    let source = "\
/// Doubles a number.
pub fn double(x: u8) -> u8 {
    x * 2
}

pub fn triple(x: u8) -> u8 {
    x * 3
}

pub const LIMIT: u8 = 10;
";
    let (dl, dc) = line_col(source, source.find("double").unwrap());
    let (tl, tc) = line_col(source, source.find("triple").unwrap());
    let (ll, lc) = line_col(source, source.find("LIMIT").unwrap());

    let double = one_occ_symbol(
        "c",
        &[("double", SegmentKind::Method)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(dl, dc, dl, dc + 6),
        OccurrenceRole::Definition,
    );
    let triple = one_occ_symbol(
        "c",
        &[("triple", SegmentKind::Method)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(tl, tc, tl, tc + 6),
        OccurrenceRole::Definition,
    );
    let limit = one_occ_symbol(
        "c",
        &[("LIMIT", SegmentKind::Term)],
        SymbolKind::Constant,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(ll, lc, ll, lc + 5),
        OccurrenceRole::Definition,
    );

    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let index = one_doc_index("m.rs", vec![double, triple, limit]);
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let id = |name: &str, kind: SegmentKind| {
        silent_cartographer::identity::project_one(
            &ws(),
            &Descriptor::new("c", vec![DescriptorSegment::new(name, kind)]),
        )
    };

    let double_row = store
        .symbol(&id("double", SegmentKind::Method))
        .unwrap()
        .expect("double persisted");
    let double_tiers = declaration_tiers_by_name(source, silent_cartographer::graph::syntax::Language::Rust, "double");
    assert_eq!(
        double_row.signature_text.as_deref(),
        Some(double_tiers.signature.as_str())
    );
    assert_eq!(
        double_row.interface_text.as_deref(),
        Some(double_tiers.interface.as_str())
    );
    assert_ne!(
        double_row.interface_text, double_row.signature_text,
        "the documented function's interface carries its doc comment, distinct from its signature: {double_row:?}"
    );
    assert!(
        double_row.interface_text.as_deref().unwrap().starts_with("///"),
        "the interface leads with the doc comment: {double_row:?}"
    );

    let triple_row = store
        .symbol(&id("triple", SegmentKind::Method))
        .unwrap()
        .expect("triple persisted");
    let triple_tiers = declaration_tiers_by_name(source, silent_cartographer::graph::syntax::Language::Rust, "triple");
    assert_eq!(
        triple_row.signature_text.as_deref(),
        Some(triple_tiers.signature.as_str())
    );
    assert_eq!(
        triple_row.interface_text, triple_row.signature_text,
        "an undocumented symbol's interface equals its signature: {triple_row:?}"
    );

    let limit_row = store
        .symbol(&id("LIMIT", SegmentKind::Term))
        .unwrap()
        .expect("LIMIT persisted");
    let limit_tiers = declaration_tiers_by_name(source, silent_cartographer::graph::syntax::Language::Rust, "LIMIT");
    assert_eq!(
        limit_row.signature_text.as_deref(),
        Some(limit_tiers.signature.as_str())
    );
    assert_eq!(
        limit_row.signature_text.as_deref(),
        Some("pub const LIMIT: u8"),
        "a constant's value is its body, so its signature ends before the value: {limit_row:?}"
    );
}

/// The persisted row of the one declaration `name` (a function or type) built from `source` under `language`.
fn declared_row(
    language: silent_cartographer::graph::syntax::Language,
    doc: &str,
    source: &str,
    name: &str,
    within: &str,
    kind: SymbolKind,
    segment_kind: SegmentKind,
) -> silent_cartographer::graph::store::SymbolRow {
    let segments = [(name, segment_kind)];
    let decls = [support::Decl {
        segments: &segments,
        kind,
        within,
    }];
    let store = support::declared_store(language, doc, source, &decls);
    store
        .symbol(&support::decl_id(&segments))
        .unwrap()
        .unwrap_or_else(|| panic!("{name} persisted"))
}

// _(Scenario: A doc comment between an attribute and its item is inside the span)_
#[test]
fn rust_doc_comment_between_attribute_and_item_is_inside_the_span() {
    let source = "#[cfg(unix)]\n/// Docs.\npub fn f() {}\n";
    let row = declared_row(
        silent_cartographer::graph::syntax::Language::Rust,
        "m.rs",
        source,
        "f",
        "f()",
        SymbolKind::Function,
        SegmentKind::Method,
    );
    assert_eq!(row.span.unwrap().0, 0);
    assert!(row.signature_text.as_deref().unwrap().starts_with("#[cfg(unix)]"));
    assert!(row.interface_text.as_deref().unwrap().contains("/// Docs."));
}

// _(Scenario: A Rust function's span starts at its attribute and leaves out its doc comment)_
#[test]
fn rust_span_starts_at_the_attribute_and_leaves_out_the_doc_comment() {
    let source = "/// Docs.\n#[inline]\npub fn f() {}\n";
    let row = declared_row(
        silent_cartographer::graph::syntax::Language::Rust,
        "m.rs",
        source,
        "f",
        "f()",
        SymbolKind::Function,
        SegmentKind::Method,
    );
    assert_eq!(row.span.unwrap().0, source.find("#[inline]").unwrap());
    assert_eq!(row.span_text.as_deref(), Some("#[inline]\npub fn f() {}"));
    let interface = row.interface_text.as_deref().unwrap();
    assert!(interface.starts_with("/// Docs."), "{interface:?}");
}

// _(Scenario: A Rust type's span includes its derive attribute)_
#[test]
fn rust_type_span_includes_its_derive_attribute() {
    let source = "#[derive(Debug)]\npub struct P {\n    pub x: u8,\n}\n";
    let row = declared_row(
        silent_cartographer::graph::syntax::Language::Rust,
        "m.rs",
        source,
        "P",
        "P {",
        SymbolKind::Type,
        SegmentKind::Type,
    );
    assert_eq!(row.span.unwrap().0, 0);
}

// _(Scenario: A Python decorated function's span starts at its first decorator)_
#[test]
fn python_decorated_span_starts_at_the_first_decorator_and_leaves_out_the_comment() {
    let source = "# note\n@one\n@two\ndef f():\n    pass\n";
    let row = declared_row(
        silent_cartographer::graph::syntax::Language::Python,
        "m.py",
        source,
        "f",
        "f()",
        SymbolKind::Function,
        SegmentKind::Method,
    );
    assert_eq!(row.span.unwrap().0, source.find("@one").unwrap());
    assert!(row.span_text.as_deref().unwrap().starts_with("@one\n@two\ndef f()"));
}

// _(Scenario: A declaration without attributes starts at its declaration form)_
#[test]
fn rust_span_without_attributes_starts_at_the_declaration_form() {
    let source = "/// Docs.\npub fn f() {}\n";
    let row = declared_row(
        silent_cartographer::graph::syntax::Language::Rust,
        "m.rs",
        source,
        "f",
        "f()",
        SymbolKind::Function,
        SegmentKind::Method,
    );
    assert_eq!(row.span.unwrap().0, source.find("pub fn").unwrap());
}

// _(Scenario: Rust module body equals its document)_ — a built Rust workspace's file-module symbol
// (a whole-file definition occurrence matching no declaration in the tree) persists the whole
// document as its body, its qualified name as its signature, and the document's leading `//!` run as
// its interface.
#[test]
fn rust_file_module_persists_whole_document_qualified_name_and_module_doc() {
    let source = "//! Module doc.\npub fn helper() {}\n";
    let module = one_occ_symbol(
        "mycrate",
        &[("mymod", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "mymod.rs",
        // One past the final newline (two newlines in `source`): the whole document.
        SourceRange::new(0, 0, 2, 0),
        OccurrenceRole::Definition,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("mymod.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("mymod.rs", vec![module]),
        &src,
    )
    .unwrap();

    let id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("mycrate", vec![DescriptorSegment::new("mymod", SegmentKind::Module)]),
    );
    let row = store.symbol(&id).unwrap().expect("module symbol persisted");
    assert_eq!(
        row.span,
        Some((0, source.len())),
        "the module span is the whole document: {row:?}"
    );
    assert_eq!(
        row.span_text.as_deref(),
        Some(source),
        "the module body is the document byte-for-byte: {row:?}"
    );
    let expected_qualified = id.as_str().split_once("::").map(|(_, rest)| rest).unwrap();
    assert_eq!(
        row.signature_text.as_deref(),
        Some(expected_qualified),
        "the module's signature tier is its qualified name: {row:?}"
    );
    let tree = silent_cartographer::graph::syntax::SyntaxTree::parse(
        source,
        silent_cartographer::graph::syntax::Language::Rust,
    )
    .unwrap();
    let docs = tree.module_documentation().expect("the document opens with `//!` docs");
    assert_eq!(
        row.interface_text,
        Some(format!("{expected_qualified}\n{}", docs.trim_end())),
        "the module's interface tier is its signature followed by the leading `//!` run: {row:?}"
    );
}

// _(Per-symbol tier content — declaration-less fallback)_ — a symbol whose definition name-span
// matches no persisted declaration kind (a function parameter here; derive-synthesized methods
// take the same path) persists its bare name token as body, signature, and interface alike — the
// honest total degradation, never an error or an absent tier.
#[test]
fn declaration_less_symbol_persists_name_token_tiers() {
    let source = "pub fn configure(retries: u8) {}\n";
    let name = source.find("retries").unwrap();
    let (nl, nc) = line_col(source, name);
    let field = one_occ_symbol(
        "mycrate",
        &[("configure", SegmentKind::Method), ("retries", SegmentKind::Meta)],
        SymbolKind::Other,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(nl, nc, nl, nc + 7),
        OccurrenceRole::Definition,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![field]),
        &src,
    )
    .unwrap();

    let id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new(
            "mycrate",
            vec![
                DescriptorSegment::new("configure", SegmentKind::Method),
                DescriptorSegment::new("retries", SegmentKind::Meta),
            ],
        ),
    );
    let row = store.symbol(&id).unwrap().expect("parameter symbol persisted");
    assert_eq!(
        row.span,
        Some((name, name + 7)),
        "no declaration matches a parameter: the span is the name token: {row:?}"
    );
    assert_eq!(row.span_text.as_deref(), Some("retries"), "body is the token: {row:?}");
    assert_eq!(
        row.signature_text.as_deref(),
        Some("retries"),
        "the fallback signature mirrors the token: {row:?}"
    );
    assert_eq!(
        row.interface_text.as_deref(),
        Some("retries"),
        "the fallback interface mirrors the token: {row:?}"
    );
}

/// The declaration-spans fixture row at `path` below its package, from `store`.
fn declaration_spans_row(store: &GraphStore, path: &str) -> SymbolRow {
    let id = CanonicalId::from_raw(format!("test-ws::declaration-spans::{path}"));
    store
        .symbol(&id)
        .unwrap()
        .unwrap_or_else(|| panic!("{path} is persisted"))
}

fn declaration_spans_rust_store() -> GraphStore {
    ingest_into_new_store(
        &support::declaration_spans_rust_index(),
        &support::declaration_spans_rust_sources(),
    )
}

/// The declaration-spans Python fixture stores, one per committed index.
fn declaration_spans_python_stores() -> Vec<(&'static str, GraphStore)> {
    PYTHON_FIXTURE_INDEXES
        .into_iter()
        .map(|file| {
            let index = support::declaration_spans_python_index_from(file);
            (
                file,
                ingest_into_new_store(&index, &support::declaration_spans_python_sources()),
            )
        })
        .collect()
}

/// Assert, under each Python indexer, that `check` holds for the row at `path`.
fn assert_python_row(path: &str, check: impl Fn(&SymbolRow) -> bool, expectation: &str) {
    for (file, store) in declaration_spans_python_stores() {
        let row = declaration_spans_row(&store, path);
        assert!(check(&row), "{file}: {path} {expectation}: {row:?}");
    }
}

// _(A Rust field's body is the whole field)_
#[test]
fn rust_field_body_is_the_whole_field() {
    let store = declaration_spans_rust_store();
    let row = declaration_spans_row(&store, "model::Settings::items");
    assert_eq!(row.span_text.as_deref(), Some("items: Arc<Mutex<Vec<String>>>"));
}

// _(A Rust tuple variant's body is the whole variant)_
#[test]
fn rust_tuple_variant_body_is_the_whole_variant() {
    let store = declaration_spans_rust_store();
    let row = declaration_spans_row(&store, "model::Matcher::Regex");
    assert_eq!(row.span_text.as_deref(), Some("Regex(String)"));
}

// _(A struct-like variant encloses its fields)_ — the field's parent is the variant, and the
// variant's parent is the enum.
#[test]
fn struct_like_variant_encloses_its_fields() {
    let store = declaration_spans_rust_store();
    let suffix = declaration_spans_row(&store, "model::Matcher::Suffix").canonical_id;
    let field = declaration_spans_row(&store, "model::Matcher::Suffix::suffix").canonical_id;
    let matcher = declaration_spans_row(&store, "model::Matcher").canonical_id;
    assert_eq!(
        store.edge_sources(EdgeKind::Contains, &field).unwrap(),
        vec![suffix.clone()]
    );
    assert_eq!(store.edge_sources(EdgeKind::Contains, &suffix).unwrap(), vec![matcher]);
}

// _(Members carry their own kinds)_ — Rust half: a field is a `field`, a variant an `enum_member`.
#[test]
fn rust_members_carry_their_own_kinds() {
    let store = declaration_spans_rust_store();
    assert_eq!(declaration_spans_row(&store, "model::Settings::hidden").kind, "field");
    assert_eq!(
        declaration_spans_row(&store, "model::Matcher::Regex").kind,
        "enum_member"
    );
}

// _(Members carry their own kinds)_ — a field of a Rust union is a `field` whose span is the whole
// field.
#[test]
fn a_rust_union_field_is_a_field_declaration() {
    let source = "pub union Bits {\n    pub int: u32,\n    float: f32,\n}\n";
    let name = source.find("float").unwrap();
    let (line, col) = line_col(source, name);
    let field = one_occ_symbol(
        "mycrate",
        &[("Bits", SegmentKind::Type), ("float", SegmentKind::Term)],
        SymbolKind::Other,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(line, col, line, col + 5),
        OccurrenceRole::Definition,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![field]),
        &src,
    )
    .unwrap();

    let id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new(
            "mycrate",
            vec![
                DescriptorSegment::new("Bits", SegmentKind::Type),
                DescriptorSegment::new("float", SegmentKind::Term),
            ],
        ),
    );
    let row = store.symbol(&id).unwrap().expect("union field persisted");
    assert_eq!(row.kind, "field", "{row:?}");
    assert_eq!(row.span_text.as_deref(), Some("float: f32"), "{row:?}");
}

// _(A Rust constant keeps its kind)_
#[test]
fn rust_constant_keeps_its_kind() {
    let store = declaration_spans_rust_store();
    assert_eq!(declaration_spans_row(&store, "model::LIMIT").kind, "constant");
    assert_eq!(declaration_spans_row(&store, "model::GREETING").kind, "constant");
}

// _(A Rust constant's signature ends before its value)_
#[test]
fn rust_constant_signature_ends_before_its_value() {
    let store = declaration_spans_rust_store();
    let row = declaration_spans_row(&store, "model::LIMIT");
    assert_eq!(row.signature_text.as_deref(), Some("pub const LIMIT: u8"));
    assert_eq!(row.span_text.as_deref(), Some("pub const LIMIT: u8 = 10;"));
}

// _(Declaration without a distinct body)_ — a field with no attributes has a signature equal to its
// full declaration.
#[test]
fn rust_field_signature_is_its_full_declaration() {
    let store = declaration_spans_rust_store();
    let row = declaration_spans_row(&store, "model::Settings::hidden");
    assert_eq!(row.signature_text, row.span_text);
    assert_eq!(row.signature_text.as_deref(), Some("pub hidden: bool"));
}

// _(A Python module-level variable's body is its statement)_
#[test]
fn python_module_variable_body_is_its_statement() {
    assert_python_row(
        "pkg::config::DEFAULT_PORTS",
        |row| row.span_text.as_deref() == Some("DEFAULT_PORTS = {\"http\": 80, \"https\": 443}"),
        "is its statement",
    );
    assert_python_row(
        "pkg::config::LIMITS",
        |row| row.span_text.as_deref() == Some("LIMITS = {\n    \"connect\": 1,\n    \"read\": 2,\n}"),
        "spans every line of its value",
    );
}

// _(A Python class-level variable's body is its statement)_
#[test]
fn python_class_variable_body_is_its_statement() {
    assert_python_row(
        "pkg::session::SessionInterface::request_class",
        |row| row.span_text.as_deref() == Some("request_class: type[Request] = Request"),
        "is its statement",
    );
}

// _(An assignment in a module-level block is at module scope)_ — a variable assigned in the
// `except` block of a module-level `try`.
#[test]
fn python_assignment_in_a_module_level_block_is_at_module_scope() {
    assert_python_row(
        "pkg::guards::x",
        |row| row.span_text.as_deref() == Some("x = None"),
        "is its statement",
    );
}

// _(An assignment in a module-level match case is at module scope)_
#[test]
fn python_assignment_in_a_module_level_match_case_is_at_module_scope() {
    assert_python_row(
        "pkg::guards::mode",
        |row| row.span_text.as_deref() == Some("mode = \"default\""),
        "is its statement",
    );
}

/// Assert, under each Python indexer, that every persisted symbol named `name` keeps its name as its
/// definition span. Returns nothing when an indexer persists no such symbol: the claim then holds
/// vacuously for it.
fn assert_name_spans(name: &str) {
    for (file, store) in declaration_spans_python_stores() {
        for row in store.symbols_by_shortname(name).unwrap() {
            assert_eq!(row.span_text.as_deref(), Some(name), "{file}: {row:?}");
        }
    }
}

// _(Parameters and locals keep their names as spans)_
#[test]
fn python_parameters_and_locals_keep_their_names_as_spans() {
    assert_name_spans("request");
    assert_name_spans("result");
}

// _(A multiple-target assignment is not a declaration)_
#[test]
fn python_multiple_target_assignment_is_not_a_declaration() {
    assert_name_spans("a");
    assert_name_spans("b");
}

// _(Members carry their own kinds)_ — Python half: a module-level and a class-level variable are
// both a `variable`.
#[test]
fn python_members_carry_their_own_kinds() {
    assert_python_row("pkg::config::TIMEOUT", |row| row.kind == "variable", "is a variable");
    assert_python_row(
        "pkg::session::SessionInterface::retries",
        |row| row.kind == "variable",
        "is a variable",
    );
}

// _(A Python variable's signature ends before its value)_
#[test]
fn python_variable_signature_ends_before_its_value() {
    assert_python_row(
        "pkg::config::TIMEOUT",
        |row| row.signature_text.as_deref() == Some("TIMEOUT: float"),
        "signature holds its name and annotation",
    );
    assert_python_row(
        "pkg::session::SessionInterface::retries",
        |row| row.signature_text.as_deref() == Some("retries"),
        "signature holds its name",
    );
    assert_python_row(
        "pkg::constants::PENDING",
        |row| row.signature_text == row.span_text,
        "bare annotation signature is the whole statement",
    );
}

fn declaration_spans_id(path: &str) -> CanonicalId {
    CanonicalId::from_raw(format!("test-ws::declaration-spans::{path}"))
}

/// The one persisted symbol displayed as `name`, which the fixture's indexes resolve a reference to
/// outside the workspace.
fn declaration_spans_external(store: &GraphStore, name: &str) -> CanonicalId {
    let rows = store.symbols_by_shortname(name).unwrap();
    assert_eq!(rows.len(), 1, "exactly one persisted symbol is named {name}: {rows:?}");
    rows[0].canonical_id.clone()
}

fn declaration_spans_source(sources: &[(String, String)], document: &str) -> String {
    sources
        .iter()
        .find(|(path, _)| path == document)
        .unwrap_or_else(|| panic!("{document} is a fixture source"))
        .1
        .clone()
}

/// The text a single- or multi-line range covers, for an ASCII document under the UTF-8 encoding.
fn range_text(source: &str, range: SourceRange) -> String {
    let lines: Vec<&str> = source.split('\n').collect();
    let (first, last) = (range.start_line as usize, range.end_line as usize);
    if first == last {
        return lines[first][range.start_char as usize..range.end_char as usize].to_string();
    }
    let mut out = vec![&lines[first][range.start_char as usize..]];
    out.extend(&lines[first + 1..last]);
    out.push(&lines[last][..range.end_char as usize]);
    out.join("\n")
}

/// The definition occurrence of the symbol named `name` in `document`, with the enclosing range the
/// index supplies for it.
fn definition_with_enclosing(
    index: &ExtractedIndex,
    document: &str,
    name: &str,
) -> (SourceRange, Option<SourceRange>) {
    let occurrence = index
        .symbols
        .iter()
        .filter(|symbol| symbol.terminal_name() == Some(name))
        .flat_map(|symbol| &symbol.occurrences)
        .find(|occ| occ.document_path == document && occ.role == OccurrenceRole::Definition)
        .unwrap_or_else(|| panic!("{name} is defined in {document}"));
    let enclosing = index
        .definition_enclosing_ranges
        .get(document)
        .and_then(|ranges| ranges.get(&occurrence.range))
        .copied();
    (occurrence.range, enclosing)
}

/// The declaration a reference to `target` attributes to, where the reference sits at `needle` in
/// `document`. Panics when the store holds no such reference.
fn reference_attribution(
    store: &GraphStore,
    sources: &[(String, String)],
    target: &CanonicalId,
    document: &str,
    needle: &str,
) -> Option<CanonicalId> {
    let start = declaration_spans_source(sources, document)
        .find(needle)
        .unwrap_or_else(|| panic!("{needle} is in {document}"));
    store
        .references_of(target)
        .unwrap()
        .into_iter()
        .find(|occ| occ.document_path == document && occ.span.0 == start)
        .unwrap_or_else(|| panic!("a reference to {target:?} at {needle} persists in {document}"))
        .enclosing_id
}

fn assert_edge(store: &GraphStore, kind: EdgeKind, from: &CanonicalId, to: &CanonicalId) {
    let sources = store.edge_sources(kind, to).unwrap();
    assert!(
        sources.contains(from),
        "{from:?} has a {kind:?} edge to {to:?}: {sources:?}"
    );
}

// _(A macro-generated test function gets its full span)_ — the body tier is the source text of the
// range the backend supplies for the generated function.
#[test]
fn a_macro_generated_test_function_gets_its_full_span() {
    let index = support::declaration_spans_rust_index();
    let sources = support::declaration_spans_rust_sources();
    let (occurrence, enclosing) = definition_with_enclosing(&index, "src/macros.rs", "first_check");
    let enclosing = enclosing.expect("rust-analyzer supplies an enclosing range for the generated function");
    let source = declaration_spans_source(&sources, "src/macros.rs");
    let backend_text = range_text(&source, enclosing);
    assert_ne!(
        backend_text,
        range_text(&source, occurrence),
        "the range is wider than the name"
    );

    let store = ingest_into_new_store(&index, &sources);
    let row = declaration_spans_row(&store, "macros::first_check");
    assert_eq!(row.span_text.as_deref(), Some(backend_text.as_str()), "{row:?}");
    assert_eq!(backend_text, "check_one!(first_check, 1);");
}

// _(A macro-generated function's tiers are its span)_
#[test]
fn a_macro_generated_functions_tiers_are_its_span() {
    let store = declaration_spans_rust_store();
    let row = declaration_spans_row(&store, "macros::first_check");
    assert_eq!(row.signature_text, row.span_text);
    assert_eq!(row.interface_text, row.span_text);
    assert_eq!(row.header_end.map(|(offset, _)| offset), row.span.map(|(_, end)| end));
}

// _(An instance attribute keeps its name span under every Python indexer)_ — `self.argv = argv`.
#[test]
fn an_instance_attribute_keeps_its_name_span_under_every_python_indexer() {
    for file in PYTHON_FIXTURE_INDEXES {
        let index = support::declaration_spans_python_index_from(file);
        if file == "ty-scip.scip" {
            let (_, enclosing) = definition_with_enclosing(&index, "pkg/session.py", "argv");
            assert!(
                enclosing.is_some(),
                "ty-scip supplies an enclosing range for `self.argv`"
            );
        }
        let store = ingest_into_new_store(&index, &support::declaration_spans_python_sources());
        let row = declaration_spans_row(&store, "pkg::session::SessionInterface::argv");
        assert_eq!(row.span_text.as_deref(), Some("argv"), "{file}: {row:?}");
    }
}

// _(A reference inside a macro-generated function is attributed to it)_ — a call in the invocation's
// arguments.
#[test]
fn a_reference_inside_a_macro_generated_function_is_attributed_to_it() {
    let store = declaration_spans_rust_store();
    let sources = support::declaration_spans_rust_sources();
    let check = declaration_spans_row(&store, "model::check").canonical_id;
    assert_eq!(
        reference_attribution(&store, &sources, &check, "src/macros.rs", "check(1)"),
        Some(declaration_spans_id("macros::called_check"))
    );
}

// _(An enclosing range that does not contain its occurrence is ignored)_
#[test]
fn an_enclosing_range_that_does_not_contain_its_occurrence_is_ignored() {
    let source = "gen!(alpha);\ngen!(beta);\n";
    let alpha = one_occ_symbol(
        "mycrate",
        &[("alpha", SegmentKind::Method)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(0, 5, 0, 10),
        OccurrenceRole::Definition,
    );
    let mut index = one_doc_index("m.rs", vec![alpha]);
    let elsewhere = SourceRange::new(1, 0, 1, 11);
    index
        .definition_enclosing_ranges
        .entry("m.rs".to_string())
        .or_default()
        .insert(SourceRange::new(0, 5, 0, 10), elsewhere);
    let store = ingest_into_new_store(&index, &[("m.rs".to_string(), source.to_string())]);
    let row = store
        .symbol(&id_of(&[("alpha", SegmentKind::Method)]))
        .unwrap()
        .expect("alpha persists");
    assert_eq!(row.span_text.as_deref(), Some("alpha"), "{row:?}");
}

// _(A range shared by several definitions is ignored)_ — `make_pair!` generates two functions from
// one invocation.
#[test]
fn a_range_shared_by_several_definitions_is_ignored() {
    let index = support::declaration_spans_rust_index();
    let sources = support::declaration_spans_rust_sources();
    let (_, low) = definition_with_enclosing(&index, "src/macros.rs", "low");
    let (_, high) = definition_with_enclosing(&index, "src/macros.rs", "high");
    assert!(
        low.is_some() && low == high,
        "both functions carry the invocation's range"
    );

    let store = ingest_into_new_store(&index, &sources);
    for name in ["low", "high"] {
        let row = declaration_spans_row(&store, &format!("macros::{name}"));
        assert_eq!(row.span_text.as_deref(), Some(name), "{row:?}");
    }
    let make_pair = declaration_spans_row(&store, "macros::make_pair").canonical_id;
    assert_eq!(
        reference_attribution(&store, &sources, &make_pair, "src/macros.rs", "make_pair!(low"),
        None,
        "the invocation is attributed as though neither function had a span"
    );
}

// _(The syntax tree's declaration wins over the backend's range)_
#[test]
fn the_syntax_trees_declaration_wins_over_the_backends_range() {
    let index = support::declaration_spans_rust_index();
    let sources = support::declaration_spans_rust_sources();
    let (_, enclosing) = definition_with_enclosing(&index, "src/model.rs", "measure");
    let enclosing = enclosing.expect("rust-analyzer supplies an enclosing range for `measure`");
    let source = declaration_spans_source(&sources, "src/model.rs");
    let doc_comment = source.find("/// Counts the characters").unwrap();
    assert_eq!(
        range_text(&source, enclosing).find("/// Counts"),
        Some(0),
        "the backend's range starts at the doc comment"
    );

    let store = ingest_into_new_store(&index, &sources);
    let row = declaration_spans_row(&store, "model::measure");
    let (start, _) = row.span.expect("measure has a span");
    assert!(
        start > doc_comment,
        "the syntax span starts after the doc comment: {row:?}"
    );
    assert!(row.span_text.as_deref().unwrap().starts_with("#[inline]"), "{row:?}");
}

// _(A leading doc comment is left out of a backend range)_
#[test]
fn a_leading_doc_comment_is_left_out_of_a_backend_range() {
    let index = support::declaration_spans_rust_index();
    let sources = support::declaration_spans_rust_sources();
    let (_, enclosing) = definition_with_enclosing(&index, "src/macros.rs", "fourth_check");
    let source = declaration_spans_source(&sources, "src/macros.rs");
    assert!(
        range_text(&source, enclosing.expect("a range is supplied")).starts_with("/// Documents the invocation"),
        "the backend's range starts at the doc comment"
    );

    let store = ingest_into_new_store(&index, &sources);
    let row = declaration_spans_row(&store, "macros::fourth_check");
    assert_eq!(
        row.span_text.as_deref(),
        Some("check_one!(fourth_check, 4);"),
        "{row:?}"
    );
}

// _(A backend that supplies no enclosing range leaves the name span)_
#[test]
fn a_backend_that_supplies_no_enclosing_range_leaves_the_name_span() {
    let mut index = support::declaration_spans_rust_index();
    index.definition_enclosing_ranges.clear();
    let store = ingest_into_new_store(&index, &support::declaration_spans_rust_sources());
    let row = declaration_spans_row(&store, "macros::first_check");
    assert_eq!(row.span_text.as_deref(), Some("first_check"), "{row:?}");
}

// _(Reference inside a field's type attributes to the field)_
#[test]
fn a_reference_inside_a_fields_type_attributes_to_the_field() {
    let store = declaration_spans_rust_store();
    let sources = support::declaration_spans_rust_sources();
    let pair = declaration_spans_row(&store, "model::Pair").canonical_id;
    assert_eq!(
        reference_attribution(&store, &sources, &pair, "src/model.rs", "Pair,\n}"),
        Some(declaration_spans_id("model::Holder::pair"))
    );
}

// _(Reference inside a module-level variable's value attributes to the variable)_
#[test]
fn a_reference_inside_a_module_variables_value_attributes_to_the_variable() {
    let sources = support::declaration_spans_python_sources();
    for (file, store) in declaration_spans_python_stores() {
        let blueprint = declaration_spans_row(&store, "pkg::blueprint::Blueprint").canonical_id;
        assert_eq!(
            reference_attribution(&store, &sources, &blueprint, "pkg/config.py", "Blueprint(\"auth\""),
            Some(declaration_spans_id("pkg::config::bp")),
            "{file}"
        );
    }
}

// _(Reference inside a decorator attributes to the decorated function)_
#[test]
fn a_reference_inside_a_decorator_attributes_to_the_decorated_function() {
    let sources = support::declaration_spans_python_sources();
    for (file, store) in declaration_spans_python_stores() {
        let traced = declaration_spans_row(&store, "pkg::handlers::traced").canonical_id;
        assert_eq!(
            reference_attribution(&store, &sources, &traced, "pkg/handlers.py", "traced\ndef run"),
            Some(declaration_spans_id("pkg::handlers::run")),
            "{file}"
        );
    }
}

// _(Reference inside an attribute attributes to the attributed item)_ — `#[derive(Debug)]` on a
// struct.
#[test]
fn a_reference_inside_an_attribute_attributes_to_the_attributed_item() {
    let store = declaration_spans_rust_store();
    let sources = support::declaration_spans_rust_sources();
    let debug = declaration_spans_external(&store, "Debug");
    assert_eq!(
        reference_attribution(&store, &sources, &debug, "src/model.rs", "Debug)]"),
        Some(declaration_spans_id("model::Settings"))
    );
}

// _(A field's type keeps its struct's edge)_
#[test]
fn a_fields_type_keeps_its_structs_edge() {
    let store = declaration_spans_rust_store();
    let pair = declaration_spans_row(&store, "model::Pair").canonical_id;
    assert_edge(
        &store,
        EdgeKind::Uses,
        &declaration_spans_id("model::Holder::pair"),
        &pair,
    );
    assert_edge(&store, EdgeKind::Uses, &declaration_spans_id("model::Holder"), &pair);
}

// _(A variant's payload keeps its enum's edge)_
#[test]
fn a_variants_payload_keeps_its_enums_edge() {
    let store = declaration_spans_rust_store();
    let flag = declaration_spans_row(&store, "model::Flag").canonical_id;
    assert_edge(
        &store,
        EdgeKind::Uses,
        &declaration_spans_id("model::Choice::Settled"),
        &flag,
    );
    assert_edge(&store, EdgeKind::Uses, &declaration_spans_id("model::Choice"), &flag);
}

// _(A field of a struct-like variant keeps its enum's edge)_
#[test]
fn a_field_of_a_struct_like_variant_keeps_its_enums_edge() {
    let store = declaration_spans_rust_store();
    let span = declaration_spans_row(&store, "tokens::Span").canonical_id;
    assert_edge(
        &store,
        EdgeKind::Uses,
        &declaration_spans_id("tokens::Token::Pair::left"),
        &span,
    );
    assert_edge(&store, EdgeKind::Uses, &declaration_spans_id("tokens::Token"), &span);
    let sources = store.edge_sources(EdgeKind::Uses, &span).unwrap();
    assert!(
        !sources.contains(&declaration_spans_id("tokens::Token::Pair")),
        "the variant has no edge to {span:?}: {sources:?}"
    );
}

// _(A class variable's value keeps its class's edge)_
#[test]
fn a_class_variables_value_keeps_its_class_edge() {
    for (_, store) in declaration_spans_python_stores() {
        let null_session = declaration_spans_row(&store, "pkg::requests::NullSession").canonical_id;
        let variable = declaration_spans_id("pkg::session::SessionInterface::null_session_class");
        let class = declaration_spans_id("pkg::session::SessionInterface");
        assert_edge(&store, EdgeKind::Uses, &variable, &null_session);
        assert_edge(&store, EdgeKind::Uses, &class, &null_session);
    }
}

// _(A module variable's value keeps its module's import edge)_ — `bp = Blueprint("auth", __name__)`
// resolves to the `Blueprint` class under both indexers.
#[test]
fn a_module_variables_value_keeps_its_modules_import_edge() {
    for (_, store) in declaration_spans_python_stores() {
        let blueprint = declaration_spans_row(&store, "pkg::blueprint::Blueprint").canonical_id;
        assert_edge(
            &store,
            EdgeKind::Uses,
            &declaration_spans_id("pkg::config::bp"),
            &blueprint,
        );
        assert_edge(
            &store,
            EdgeKind::Imports,
            &declaration_spans_id("pkg::config"),
            &blueprint,
        );
    }
}

// _(A module variable's value keeps its module's import edge)_ — the variable's value is the only
// reference to the target in the document, so the module's edge comes from that reference alone.
#[test]
fn a_module_variables_value_alone_gives_its_module_an_import_edge() {
    let module_source = "bp = Target()\n";
    let target_source = "def Target(): pass\n";
    let descriptor = |segments: Vec<DescriptorSegment>| Descriptor::new("pkg", segments);
    let module = ExtractedSymbol {
        descriptor: Some(descriptor(vec![DescriptorSegment::new("m", SegmentKind::Module)])),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", 0, 0, 0, OccurrenceRole::Definition)],
    };
    let variable = ExtractedSymbol {
        descriptor: Some(descriptor(vec![
            DescriptorSegment::new("m", SegmentKind::Module),
            DescriptorSegment::new("bp", SegmentKind::Term),
        ])),
        kind: SymbolKind::Other,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", 0, 0, 2, OccurrenceRole::Definition)],
    };
    let target_descriptor = descriptor(vec![
        DescriptorSegment::new("t", SegmentKind::Module),
        DescriptorSegment::new("Target", SegmentKind::Term),
    ]);
    let target = ExtractedSymbol {
        descriptor: Some(target_descriptor.clone()),
        kind: SymbolKind::Function,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            py_occ("t.py", 0, 4, 10, OccurrenceRole::Definition),
            py_occ("m.py", 0, 5, 11, OccurrenceRole::Reference),
        ],
    };
    let mut index = py_synthetic_index(vec![module, variable, target]);
    index.documents.push(SourceDocument {
        path: "t.py".to_string(),
        encoding: PositionEncoding::Utf8,
    });
    let store = ingest_into_new_store(
        &index,
        &[
            ("m.py".to_string(), module_source.to_string()),
            ("t.py".to_string(), target_source.to_string()),
        ],
    );

    let target_id = silent_cartographer::identity::project_one(&ws(), &target_descriptor);
    let id_of =
        |segments: Vec<DescriptorSegment>| silent_cartographer::identity::project_one(&ws(), &descriptor(segments));
    let variable_id = id_of(vec![
        DescriptorSegment::new("m", SegmentKind::Module),
        DescriptorSegment::new("bp", SegmentKind::Term),
    ]);
    let module_id = id_of(vec![DescriptorSegment::new("m", SegmentKind::Module)]);
    assert_edge(&store, EdgeKind::Uses, &variable_id, &target_id);
    assert_edge(&store, EdgeKind::Imports, &module_id, &target_id);
}

// _(A decorator keeps its scope's edge)_ — a decorated module-level function.
#[test]
fn a_decorator_keeps_its_scopes_edge() {
    for (_, store) in declaration_spans_python_stores() {
        let traced = declaration_spans_row(&store, "pkg::handlers::traced").canonical_id;
        assert_edge(
            &store,
            EdgeKind::Uses,
            &declaration_spans_id("pkg::handlers::run"),
            &traced,
        );
        assert_edge(
            &store,
            EdgeKind::Imports,
            &declaration_spans_id("pkg::handlers"),
            &traced,
        );
    }
}

// _(A method's decorator keeps its class's edge)_ — `@property` on a method.
#[test]
fn a_methods_decorator_keeps_its_class_edge() {
    for (_, store) in declaration_spans_python_stores() {
        let property = declaration_spans_external(&store, "property");
        assert_edge(
            &store,
            EdgeKind::Uses,
            &declaration_spans_id("pkg::session::SessionInterface::label"),
            &property,
        );
        assert_edge(
            &store,
            EdgeKind::Uses,
            &declaration_spans_id("pkg::session::SessionInterface"),
            &property,
        );
    }
}

// _(A Rust attribute keeps its scope's edge)_ — `#[derive(Debug)]` on a module-level struct.
#[test]
fn a_rust_attribute_keeps_its_scopes_edge() {
    let store = declaration_spans_rust_store();
    let debug = declaration_spans_external(&store, "Debug");
    assert_edge(&store, EdgeKind::Uses, &declaration_spans_id("model::Settings"), &debug);
    assert_edge(&store, EdgeKind::Imports, &declaration_spans_id("model"), &debug);
}

// _(A Rust attribute keeps its scope's edge)_ and _(Reference inside an attribute attributes to the
// attributed item)_ — `#[derive(Marker)]` names a workspace trait; rust-analyzer records no such
// reference without a procedural-macro crate, so the occurrence is hand-built.
#[test]
fn a_rust_attribute_naming_a_workspace_symbol_keeps_its_scopes_edge() {
    let source = "trait Marker {}\n#[derive(Marker)]\nstruct Holder;\n";
    let marker_definition = source.find("Marker").unwrap();
    let marker_reference = source.rfind("Marker").unwrap();
    let marker = sym_multi(
        "c",
        &[("Marker", SegmentKind::Type)],
        SymbolKind::Trait,
        SymbolClass::InWorkspace,
        "m.rs",
        &[
            (marker_definition, 6, OccurrenceRole::Definition),
            (marker_reference, 6, OccurrenceRole::Reference),
        ],
        source,
    );
    let holder = sym_multi(
        "c",
        &[("Holder", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        &[(source.find("Holder").unwrap(), 6, OccurrenceRole::Definition)],
        source,
    );
    let module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "c",
            vec![DescriptorSegment::new("root", SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "m.rs".to_string(),
            range: SourceRange::new(0, 0, 3, 0),
            role: OccurrenceRole::Definition,
        }],
    };
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![module, marker, holder]),
        &src,
    )
    .unwrap();

    let id = |segments: Vec<DescriptorSegment>| {
        silent_cartographer::identity::project_one(&ws(), &Descriptor::new("c", segments))
    };
    let marker_id = id(vec![DescriptorSegment::new("Marker", SegmentKind::Type)]);
    let holder_id = id(vec![DescriptorSegment::new("Holder", SegmentKind::Type)]);
    let module_id = id(vec![DescriptorSegment::new("root", SegmentKind::Module)]);

    assert_edge(&store, EdgeKind::Uses, &holder_id, &marker_id);
    assert_edge(&store, EdgeKind::Imports, &module_id, &marker_id);
    let references = store.references_of(&marker_id).unwrap();
    assert_eq!(references.len(), 1);
    assert_eq!(
        references[0].enclosing_id,
        Some(holder_id),
        "a reference inside an attribute attributes to the attributed item"
    );
}

// _(A call inside a macro-generated function keeps its module's edge)_
#[test]
fn a_call_inside_a_macro_generated_function_keeps_its_modules_edge() {
    let store = declaration_spans_rust_store();
    let check = declaration_spans_row(&store, "model::check").canonical_id;
    assert_edge(
        &store,
        EdgeKind::Uses,
        &declaration_spans_id("macros::called_check"),
        &check,
    );
    assert_edge(&store, EdgeKind::Imports, &declaration_spans_id("macros"), &check);
}

// _(Scenario: Inline module declarations keep their declaration spans)_ — a module defined by an
// in-document `mod name { .. }` declaration persists that declaration's span and text, never the
// whole document; its tiers come from ordinary declaration extraction.
#[test]
fn inline_module_declaration_keeps_its_declaration_span() {
    let source = "pub fn outside() {}\n\nmod inner {\n    pub fn helper() {}\n}\n";
    let name = source.find("inner").unwrap();
    let (nl, nc) = line_col(source, name);
    let module = one_occ_symbol(
        "mycrate",
        &[("inner", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "lib.rs",
        SourceRange::new(nl, nc, nl, nc + 5),
        OccurrenceRole::Definition,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("lib.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("lib.rs", vec![module]),
        &src,
    )
    .unwrap();

    let id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("mycrate", vec![DescriptorSegment::new("inner", SegmentKind::Module)]),
    );
    let row = store.symbol(&id).unwrap().expect("module symbol persisted");
    let mod_start = source.find("mod inner").unwrap();
    assert_eq!(
        row.span,
        Some((mod_start, source.len() - 1)),
        "the inline module's span is its `mod` declaration, not the whole document: {row:?}"
    );
    assert_eq!(
        row.span_text.as_deref(),
        Some("mod inner {\n    pub fn helper() {}\n}"),
        "the inline module's body is its declaration text: {row:?}"
    );
    assert_eq!(
        row.signature_text.as_deref(),
        Some("mod inner"),
        "the inline module's signature comes from ordinary declaration extraction: {row:?}"
    );
}

// _(Guarded positional join — provenance)_ — attributions accepted under the default rule and under
// a kind-scoped rule each carry their rule tag.
#[test]
fn attributions_carry_their_accepting_rule() {
    let source = "fn add2(a: u8, b: u8) -> u8 { a + b }\n";
    let name = source.find("add2").unwrap();
    let (nl, nc) = line_col(source, name);
    let plus = source.find('+').unwrap();
    let (pl, pc) = line_col(source, plus);

    let add2 = one_occ_symbol(
        "c",
        &[("add2", SegmentKind::Method)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(nl, nc, nl, nc + 4),
        OccurrenceRole::Definition,
    );
    let add = one_occ_symbol(
        "core",
        &[
            ("ops", SegmentKind::Module),
            ("Add", SegmentKind::Type),
            ("add", SegmentKind::Method),
        ],
        SymbolKind::Method,
        SymbolClass::External,
        "m.rs",
        SourceRange::new(pl, pc, pl, pc + 1),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![add2, add]),
        &src,
    )
    .unwrap();

    let exact_id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("c", vec![DescriptorSegment::new("add2", SegmentKind::Method)]),
    );
    let exact_occs = store.occurrences_of(&exact_id).unwrap();
    assert_eq!(exact_occs.len(), 1);
    assert_eq!(exact_occs[0].rule, "exact", "default-rule attribution carries `exact`");

    let op_id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new(
            "core",
            vec![
                DescriptorSegment::new("ops", SegmentKind::Module),
                DescriptorSegment::new("Add", SegmentKind::Type),
                DescriptorSegment::new("add", SegmentKind::Method),
            ],
        ),
    );
    let op_occs = store.occurrences_of(&op_id).unwrap();
    assert_eq!(op_occs.len(), 1);
    assert_eq!(
        op_occs[0].rule, "operator_desugar",
        "kind-scoped attribution carries its rule"
    );
}

// _(Guarded positional join — query-surface consequence)_ — `trace` over `references` returns a
// site aligned under the operator-desugar rule: the silent under-reporting fix.
#[test]
fn trace_references_includes_operator_aligned_site() {
    use silent_cartographer::query::output::Outcome;
    use silent_cartographer::query::{QueryEngine, TraceItem, TraceRelation};

    let source = "fn f(a: u8, b: u8) -> u8 { a + b }\n";
    let plus = source.find('+').unwrap();
    let (pl, pc) = line_col(source, plus);
    let add = one_occ_symbol(
        "core",
        &[
            ("ops", SegmentKind::Module),
            ("Add", SegmentKind::Type),
            ("add", SegmentKind::Method),
        ],
        SymbolKind::Method,
        SymbolClass::External,
        "m.rs",
        SourceRange::new(pl, pc, pl, pc + 1),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![add]),
        &src,
    )
    .unwrap();

    let engine = QueryEngine::new(&store, support::provenance(), content_hash(&src), None);
    let answer = engine
        .trace("ops::Add::add", TraceRelation::References, None, None)
        .unwrap();
    match answer.outcome {
        Outcome::Found { results } => {
            assert_eq!(results.len(), 1, "the operator-aligned reference is reported");
            match &results[0] {
                TraceItem::Reference { location, .. } => {
                    assert_eq!(location.document_path, "m.rs");
                }
                other => panic!("expected a reference item, got {other:?}"),
            }
        }
        other => panic!("references must include the rule-aligned site, got {other:?}"),
    }
}

// _(Join alignment accounting — conservation)_ — per-rule acceptance buckets and refusal buckets
// are recorded and sum to the total semantic occurrences, with every bucket non-zero.
#[test]
fn per_rule_buckets_conserve_the_total() {
    let source = "\
use ext_pkg::Thing;
struct Widget;
struct Widget;
fn f(a: u8, b: u8) -> u8 { a + b }
fn g() { let _w: Widget = Widget; }
struct Holder;
impl Holder { fn h() -> Self { Holder } }
use crate::helper::{self};
use super::x;
fn r(a: u8, b: u8) -> u8 { for _i in a..b {} a }
";
    let doc = "m.rs";

    // exact: the definition of `f`.
    let f_name = source.find("fn f(").unwrap() + 3;
    let (fl, fc) = line_col(source, f_name);
    let f_sym = one_occ_symbol(
        "mycrate",
        &[("f", SegmentKind::Method)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        doc,
        SourceRange::new(fl, fc, fl, fc + 1),
        OccurrenceRole::Definition,
    );
    // crate-root: the `ext_pkg` use-site token.
    let ext = source.find("ext_pkg").unwrap();
    let (el, ec) = line_col(source, ext);
    let root = one_occ_symbol(
        "ext-pkg",
        &[("crate", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::External,
        doc,
        SourceRange::new(el, ec, el, ec + 7),
        OccurrenceRole::Reference,
    );
    // operator-desugar: `add` at the `+`.
    let plus = source.find('+').unwrap();
    let (pl, pc) = line_col(source, plus);
    let add = one_occ_symbol(
        "core",
        &[
            ("ops", SegmentKind::Module),
            ("Add", SegmentKind::Type),
            ("add", SegmentKind::Method),
        ],
        SymbolKind::Method,
        SymbolClass::External,
        doc,
        SourceRange::new(pl, pc, pl, pc + 1),
        OccurrenceRole::Reference,
    );
    // module-span: a module definition spanning the whole document (10 lines + final newline). Its
    // two-segment descriptor gives the super-keyword occurrence below a parent to resolve to.
    let module = one_occ_symbol(
        "mycrate",
        &[("outer", SegmentKind::Module), ("m", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        doc,
        SourceRange::new(0, 0, 10, 0),
        OccurrenceRole::Definition,
    );
    // use-list-self: a `helper` module occurrence at the `self` of `use crate::helper::{self};`.
    let uls_self = source.find("{self}").unwrap() + 1;
    let (ul, uc) = line_col(source, uls_self);
    let helper_self = one_occ_symbol(
        "mycrate",
        &[
            ("outer", SegmentKind::Module),
            ("m", SegmentKind::Module),
            ("helper", SegmentKind::Module),
        ],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        doc,
        SourceRange::new(ul, uc, ul, uc + 4),
        OccurrenceRole::Reference,
    );
    // super-keyword: an `outer` module occurrence at the `super` of `use super::x;`.
    let super_tok = source.find("super").unwrap();
    let (sl, sc) = line_col(source, super_tok);
    let outer_super = one_occ_symbol(
        "mycrate",
        &[("outer", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        doc,
        SourceRange::new(sl, sc, sl, sc + 5),
        OccurrenceRole::Reference,
    );
    // range-literal: a `Range` type occurrence at the `..` of `a..b`.
    let range_op = source.find("..b").unwrap();
    let (rl, rc) = line_col(source, range_op);
    let range_ref = one_occ_symbol(
        "core",
        &[("ops", SegmentKind::Module), ("Range", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::External,
        doc,
        SourceRange::new(rl, rc, rl, rc + 2),
        OccurrenceRole::Reference,
    );
    // self-keyword: a `Holder` reference at the `Self` token inside `impl Holder`.
    let self_tok = source.find("Self").unwrap();
    let (hl, hc) = line_col(source, self_tok);
    let holder_self = one_occ_symbol(
        "mycrate",
        &[("Holder", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        doc,
        SourceRange::new(hl, hc, hl, hc + 4),
        OccurrenceRole::Reference,
    );
    // text-mismatch: `drifted` pointing at the `Thing` token.
    let thing = source.find("Thing").unwrap();
    let (tl, tc) = line_col(source, thing);
    let drifted = one_occ_symbol(
        "mycrate",
        &[("drifted", SegmentKind::Term)],
        SymbolKind::Constant,
        SymbolClass::InWorkspace,
        doc,
        SourceRange::new(tl, tc, tl, tc + 5),
        OccurrenceRole::Definition,
    );
    // semantic-only: a ghost far past the end of the source.
    let ghost = one_occ_symbol(
        "mycrate",
        &[("ghost", SegmentKind::Method)],
        SymbolKind::Method,
        SymbolClass::InWorkspace,
        doc,
        SourceRange::new(90, 0, 90, 5),
        OccurrenceRole::Reference,
    );
    // duplicate-ambiguous: two `Widget` twins plus one reference.
    let w1 = source.find("Widget").unwrap();
    let (w1l, w1c) = line_col(source, w1);
    let w2 = source[w1 + 1..].find("Widget").unwrap() + w1 + 1;
    let (w2l, w2c) = line_col(source, w2);
    let wref = source.rfind("Widget").unwrap();
    let (wrl, wrc) = line_col(source, wref);
    let widget_descriptor = &[("Widget", SegmentKind::Type)][..];
    let mut twin_a = one_occ_symbol(
        "mycrate",
        widget_descriptor,
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        doc,
        SourceRange::new(w1l, w1c, w1l, w1c + 6),
        OccurrenceRole::Definition,
    );
    twin_a.occurrences.push(ExtractedOccurrence {
        document_path: doc.to_string(),
        range: SourceRange::new(wrl, wrc, wrl, wrc + 6),
        role: OccurrenceRole::Reference,
    });
    let twin_b = one_occ_symbol(
        "mycrate",
        widget_descriptor,
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        doc,
        SourceRange::new(w2l, w2c, w2l, w2c + 6),
        OccurrenceRole::Definition,
    );

    let index = one_doc_index(
        doc,
        vec![
            f_sym,
            root,
            add,
            module,
            helper_self,
            outer_super,
            range_ref,
            holder_self,
            drifted,
            ghost,
            twin_a,
            twin_b,
        ],
    );
    let total: u64 = index.symbols.iter().map(|s| s.occurrences.len() as u64).sum();
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![(doc.to_string(), source.to_string())];
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let acc = store.read_metadata().unwrap().unwrap().accounting;
    assert!(acc.accepted(AlignmentRule::Exact) > 0, "exact bucket non-zero");
    assert!(acc.accepted(AlignmentRule::CrateRoot) > 0, "crate-root bucket non-zero");
    assert!(
        acc.accepted(AlignmentRule::OperatorDesugar) > 0,
        "operator bucket non-zero"
    );
    assert!(
        acc.accepted(AlignmentRule::ModuleSpan) > 0,
        "module-span bucket non-zero"
    );
    assert!(
        acc.accepted(AlignmentRule::SelfKeyword) > 0,
        "self-keyword bucket non-zero"
    );
    assert!(
        acc.accepted(AlignmentRule::RangeLiteral) > 0,
        "range-literal bucket non-zero"
    );
    assert!(
        acc.accepted(AlignmentRule::UseListSelf) > 0,
        "use-list-self bucket non-zero"
    );
    assert!(
        acc.accepted(AlignmentRule::SuperKeyword) > 0,
        "super-keyword bucket non-zero"
    );
    assert!(acc.text_mismatch > 0, "text-mismatch bucket non-zero");
    assert!(acc.semantic_only > 0, "semantic-only bucket non-zero");
    assert!(acc.duplicate_ambiguous > 0, "duplicate-ambiguous bucket non-zero");
    assert_eq!(
        acc.total_semantic(),
        total,
        "rule buckets plus refusal buckets conserve the total"
    );
}

// _(Guarded positional join — self-keyword branch)_ — a `Self` return-type reference inside an impl
// of the expected type aligns under the self-keyword rule and carries its tag.
#[test]
fn self_in_own_impl_aligns_with_rule_tag() {
    let source = "\
struct GraphStore;
impl GraphStore {
    fn open() -> Self { GraphStore }
}
";
    let self_tok = source.find("Self").unwrap();
    let (sl, sc) = line_col(source, self_tok);
    let store_ref = one_occ_symbol(
        "mycrate",
        &[("GraphStore", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(sl, sc, sl, sc + 4),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![store_ref]),
        &src,
    )
    .unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::SelfKeyword),
        1,
        "`Self` in its own impl accepted"
    );
    assert_eq!(acc.text_mismatch, 0);
    let id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("mycrate", vec![DescriptorSegment::new("GraphStore", SegmentKind::Type)]),
    );
    let occs = store.occurrences_of(&id).unwrap();
    assert_eq!(occs.len(), 1, "the Self reference is persisted");
    assert_eq!(occs[0].rule, "self_keyword", "the attribution carries its rule");
}

// _(Guarded positional join — self-keyword branch)_ — the `Self` segment of a `Self::method(...)`
// call inside an impl aligns under the self-keyword rule.
#[test]
fn self_path_segment_aligns() {
    let source = "\
struct Widget2;
impl Widget2 {
    fn new() -> Widget2 { Widget2 }
    fn wrap() -> Widget2 { Self::new() }
}
";
    let self_tok = source.find("Self::").unwrap();
    let (sl, sc) = line_col(source, self_tok);
    let widget_ref = one_occ_symbol(
        "mycrate",
        &[("Widget2", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(sl, sc, sl, sc + 4),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![widget_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::SelfKeyword),
        1,
        "`Self::` path segment accepted"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — self-keyword generic branch)_ — an expected name carrying generic
// arguments aligns at a `Self` token via base-name comparison on both sides.
#[test]
fn generic_self_type_compares_by_base_name() {
    let source = "\
struct Answer<T> {
    v: T,
}
impl<T> Answer<T> {
    fn id(self) -> Self {
        self
    }
}
";
    let self_tok = source.find("-> Self").unwrap() + 3;
    let (sl, sc) = line_col(source, self_tok);
    // The expected name carries generic arguments, as the live dogfood showed (`Answer<T>`); the
    // impl header is `impl<T> Answer<T>` — both compare as `Answer`.
    let answer_ref = one_occ_symbol(
        "mycrate",
        &[("Answer<T>", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(sl, sc, sl, sc + 4),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![answer_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::SelfKeyword),
        1,
        "generic self type accepted by base name"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — self-keyword negative branch)_ — a `Self` token whose enclosing impl
// names a different base type stays refused: the impl cross-check, not token presence, is the rule.
#[test]
fn self_in_foreign_impl_stays_refused() {
    let source = "\
struct A;
struct B;
trait Tr {}
impl Tr for A {
    fn f() -> Self { A }
}
";
    let self_tok = source.find("Self").unwrap();
    let (sl, sc) = line_col(source, self_tok);
    // A reference resolving to `B` — neither the impl's self type (`A`) nor its trait (`Tr`) —
    // drifted onto the `Self` inside `impl Tr for A`. The trait-name arm must not over-accept this.
    let b_ref = one_occ_symbol(
        "mycrate",
        &[("B", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(sl, sc, sl, sc + 4),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![b_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::SelfKeyword),
        0,
        "a foreign impl's Self is never accepted"
    );
    assert_eq!(acc.aligned_total(), 0);
    assert_eq!(acc.text_mismatch, 1, "the drifted occurrence is refused and surfaced");
}

// _(Guarded positional join — self-keyword branch, live shape)_ — rust-analyzer resolves `Self` to
// the impl symbol (descriptor carrying an `impl` path segment, non-Type kind), not the plain type;
// the rule accepts it through the same impl-header cross-check. The terminal carries generics to
// prove base-name comparison holds on this shape too.
#[test]
fn self_resolving_to_impl_symbol_aligns() {
    let source = "\
struct Answer<T> {
    v: T,
}
impl<T> Answer<T> {
    fn id(self) -> Self {
        self
    }
}
";
    let self_tok = source.find("-> Self").unwrap() + 3;
    let (sl, sc) = line_col(source, self_tok);
    // The live shape: terminal named for the type (generics included), sitting behind an `impl`
    // path segment, with the symbol kind mapped to Other — not Type.
    let impl_symbol = one_occ_symbol(
        "mycrate",
        &[
            ("output", SegmentKind::Module),
            ("impl", SegmentKind::Meta),
            ("Answer<T>", SegmentKind::Type),
        ],
        SymbolKind::Other,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(sl, sc, sl, sc + 4),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![impl_symbol]),
        &src,
    )
    .unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::SelfKeyword),
        1,
        "the impl-symbol resolution is accepted by the self-keyword rule"
    );
    assert_eq!(
        acc.text_mismatch, 0,
        "the impl-symbol resolution is accepted, not refused as a mismatch"
    );
    let id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new(
            "mycrate",
            vec![
                DescriptorSegment::new("output", SegmentKind::Module),
                DescriptorSegment::new("impl", SegmentKind::Meta),
                DescriptorSegment::new("Answer<T>", SegmentKind::Type),
            ],
        ),
    );
    let occs = store.occurrences_of(&id).unwrap();
    assert_eq!(occs.len(), 1);
    assert_eq!(occs[0].rule, "self_keyword", "the attribution carries its rule");
}

// _(Guarded positional join — self-keyword branch, trait-name arm)_ — the emitted shape at `Self`
// inside a trait impl (a synthetic impl-block symbol whose trailing identity segment is the trait's
// name) aligns via the enclosing impl's trait name, not just its self type.
#[test]
fn trait_reference_accepted_at_self_keyword() {
    let source = "\
struct X;
struct Y;
impl From<X> for Y {
    fn from(_: X) -> Self {
        Y
    }
}
";
    let self_tok = source.find("-> Self").unwrap() + 3;
    let (sl, sc) = line_col(source, self_tok);
    let trait_ref = one_occ_symbol(
        "mycrate",
        &[("From<X>", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(sl, sc, sl, sc + 4),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![trait_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::SelfKeyword),
        1,
        "the trait reference at `Self` accepted by the self-keyword rule"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — range-literal branch)_ — `Range` at `a..b` and `RangeFrom` at `a..`
// both align under the range-literal rule, per the closed shape correspondence.
#[test]
fn range_literal_accepted_under_shape_correspondence() {
    let source = "fn f(a: usize, b: usize) -> usize { let _r1 = a..b; let _r2 = a..; a }\n";
    let dotdot_1 = source.find("..").unwrap();
    let (l1, c1) = line_col(source, dotdot_1);
    let dotdot_2 = source[dotdot_1 + 2..].find("..").unwrap() + dotdot_1 + 2;
    let (l2, c2) = line_col(source, dotdot_2);

    let range_ref = one_occ_symbol(
        "core",
        &[("ops", SegmentKind::Module), ("Range", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::External,
        "m.rs",
        SourceRange::new(l1, c1, l1, c1 + 2),
        OccurrenceRole::Reference,
    );
    let range_from_ref = one_occ_symbol(
        "core",
        &[("ops", SegmentKind::Module), ("RangeFrom", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::External,
        "m.rs",
        SourceRange::new(l2, c2, l2, c2 + 2),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![range_ref, range_from_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::RangeLiteral),
        2,
        "`Range` at `a..b` and `RangeFrom` at `a..` both accepted"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — range-literal negative branch)_ — `RangeInclusive` at a plain `a..b`
// operator (exclusive, not `..=`) stays refused: the shape must match exactly.
#[test]
fn range_occurrence_with_mismatched_shape_stays_refused() {
    let source = "fn f(a: usize, b: usize) -> usize { let _r = a..b; a }\n";
    let dotdot = source.find("..").unwrap();
    let (line, col) = line_col(source, dotdot);
    let mismatched_ref = one_occ_symbol(
        "core",
        &[("ops", SegmentKind::Module), ("RangeInclusive", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::External,
        "m.rs",
        SourceRange::new(line, col, line, col + 2),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![mismatched_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::RangeLiteral),
        0,
        "`RangeInclusive` does not match the exclusive `a..b` shape"
    );
    assert_eq!(acc.aligned_total(), 0);
    assert_eq!(
        acc.text_mismatch, 1,
        "the mismatched occurrence is refused and surfaced"
    );
}

// _(Guarded positional join — use-list-self branch)_ — a module occurrence at the `self` in
// `use crate::walk::{self};` aligns under the use-list-self rule when it spells the enclosing path's
// terminal segment.
#[test]
fn use_list_self_token_accepted_for_path_module() {
    let source = "use crate::walk::{self};\n";
    let self_tok = source.find("self").unwrap();
    let (line, col) = line_col(source, self_tok);
    let walk_ref = one_occ_symbol(
        "mycrate",
        &[("walk", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(line, col, line, col + 4),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![walk_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::UseListSelf),
        1,
        "the use-list `self` token accepted for the path module `walk`"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — use-list-self negative branch)_ — a module occurrence resolving to a
// different module than the enclosing use path's terminal segment stays refused.
#[test]
fn use_list_self_for_different_module_stays_refused() {
    let source = "use crate::walk::{self};\n";
    let self_tok = source.find("self").unwrap();
    let (line, col) = line_col(source, self_tok);
    let other_ref = one_occ_symbol(
        "mycrate",
        &[("other", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(line, col, line, col + 4),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![other_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::UseListSelf),
        0,
        "a module occurrence naming a different module is not accepted"
    );
    assert_eq!(acc.aligned_total(), 0);
    assert_eq!(
        acc.text_mismatch, 1,
        "the mismatched occurrence is refused and surfaced"
    );
}

// _(Guarded positional join — use-list-self and import-alias composition)_ — the module occurrence
// at the `self` of an aliased self-import aligns in pass 1 at the `self` token itself, which is the
// alias binding's target token, so alias-name reference tokens accept under the import-alias rule
// in pass 2.
#[test]
fn aliased_use_list_self_composes_with_import_alias() {
    let source = "\
use crate::walk::{self as w};
fn f() { w::go(); }
";
    let self_tok = source.find("self").unwrap();
    let (l1, c1) = line_col(source, self_tok);
    let w_tok = source.find("w::go").unwrap();
    let (l2, c2) = line_col(source, w_tok);
    // One module symbol `walk` with two reference occurrences: the `self` target token and the
    // aliased `w` token.
    let mut walk_module = one_occ_symbol(
        "mycrate",
        &[("walk", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(l1, c1, l1, c1 + 4),
        OccurrenceRole::Reference,
    );
    walk_module.occurrences.push(ExtractedOccurrence {
        document_path: "m.rs".to_string(),
        range: SourceRange::new(l2, c2, l2, c2 + 1),
        role: OccurrenceRole::Reference,
    });
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![walk_module]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::UseListSelf),
        1,
        "the `self` target token aligns under the use-list-self rule"
    );
    assert_eq!(
        acc.accepted(AlignmentRule::ImportAlias),
        1,
        "the aliased `w` token verifies against the pass-1 alignment at the binding target"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — path-start-self branch, riding the self-name bucket)_ — a module
// occurrence at a path-start `self` token accepts when the expected module is the containing
// module: the document's own module at file level, or its inline-extended chain inside a `mod`
// block.
#[test]
fn path_start_self_token_accepted_for_containing_module() {
    let source = "\
use self::x;
mod m {
    use self::y;
}
";
    // Document module `a::b`, referenced by the file-level `self` as a second occurrence of the
    // same symbol.
    let first_self = source.find("self").unwrap();
    let (l1, c1) = line_col(source, first_self);
    let mut doc_module = one_occ_symbol(
        "mycrate",
        &[("a", SegmentKind::Module), ("b", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(0, 0, 4, 0),
        OccurrenceRole::Definition,
    );
    doc_module.occurrences.push(ExtractedOccurrence {
        document_path: "m.rs".to_string(),
        range: SourceRange::new(l1, c1, l1, c1 + 4),
        role: OccurrenceRole::Reference,
    });
    // Inside `mod m`, `self::` names the inline module `a::b::m`.
    let second_self = source.match_indices("self").nth(1).unwrap().0;
    let (l2, c2) = line_col(source, second_self);
    let inline_ref = one_occ_symbol(
        "mycrate",
        &[
            ("a", SegmentKind::Module),
            ("b", SegmentKind::Module),
            ("m", SegmentKind::Module),
        ],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(l2, c2, l2, c2 + 4),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![doc_module, inline_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::SelfName),
        2,
        "file-level and inline-module path-start `self` both accept under the self-name bucket"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — path-start-self negative branch)_ — a path-start `self` occurrence
// resolving to a module that is not the containing module stays refused.
#[test]
fn path_start_self_for_foreign_module_stays_refused() {
    let source = "use self::x;\n";
    let doc_module = one_occ_symbol(
        "mycrate",
        &[("a", SegmentKind::Module), ("b", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(0, 0, 1, 0),
        OccurrenceRole::Definition,
    );
    let self_tok = source.find("self").unwrap();
    let (line, col) = line_col(source, self_tok);
    // Sibling module `a::d`, not the containing module `a::b`.
    let foreign_ref = one_occ_symbol(
        "mycrate",
        &[("a", SegmentKind::Module), ("d", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(line, col, line, col + 4),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![doc_module, foreign_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::SelfName),
        0,
        "a foreign module is never accepted at a path-start `self`"
    );
    assert_eq!(
        acc.text_mismatch, 1,
        "the mismatched occurrence is refused and surfaced"
    );
}

// _(Guarded positional join — super-keyword branch)_ — a `super` token resolving to the document's
// own module's parent aligns, and a `super::super` token (depth 2) resolving to the grandparent
// aligns too.
#[test]
fn super_token_accepted_for_parent_module() {
    let source = "\
use super::x;
use super::super::y;
";
    // The document's own module is `a::b::c` (a three-segment Rust module chain), per the
    // whole-document module definition the module-span rule and `module_by_document` both key on.
    let doc_module = one_occ_symbol(
        "mycrate",
        &[
            ("a", SegmentKind::Module),
            ("b", SegmentKind::Module),
            ("c", SegmentKind::Module),
        ],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(0, 0, 2, 0),
        OccurrenceRole::Definition,
    );
    // Line 1 (`use super::x;`) carries the depth-1 `super`; line 2 (`use super::super::y;`) carries
    // depth 1 then depth 2 — its second `super` is the one under test here.
    let first_super = source.find("super").unwrap();
    let (l1, c1) = line_col(source, first_super);
    let line2_start = source.find("use super::super").unwrap();
    let second_super = source[line2_start + 5..].find("super").unwrap() + line2_start + 5;
    let (l2, c2) = line_col(source, second_super);

    // depth 1: `a::b` (the parent of `a::b::c`).
    let parent_ref = one_occ_symbol(
        "mycrate",
        &[("a", SegmentKind::Module), ("b", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(l1, c1, l1, c1 + 5),
        OccurrenceRole::Reference,
    );
    // depth 2: `a` (the grandparent).
    let grandparent_ref = one_occ_symbol(
        "mycrate",
        &[("a", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(l2, c2, l2, c2 + 5),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![doc_module, parent_ref, grandparent_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::SuperKeyword),
        2,
        "both `super` (depth 1) and `super::super` (depth 2) accepted"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — super-keyword negative branch)_ — a `super` token resolving to a
// sibling module (not an ancestor of the document's own module) stays refused.
#[test]
fn super_token_for_non_parent_module_stays_refused() {
    let source = "use super::x;\n";
    let doc_module = one_occ_symbol(
        "mycrate",
        &[
            ("a", SegmentKind::Module),
            ("b", SegmentKind::Module),
            ("c", SegmentKind::Module),
        ],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(0, 0, 1, 0),
        OccurrenceRole::Definition,
    );
    let super_tok = source.find("super").unwrap();
    let (line, col) = line_col(source, super_tok);
    // Sibling module `a::d`, not an ancestor of `a::b::c`.
    let sibling_ref = one_occ_symbol(
        "mycrate",
        &[("a", SegmentKind::Module), ("d", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(line, col, line, col + 5),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![doc_module, sibling_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::SuperKeyword),
        0,
        "a sibling module is never accepted as an ancestor"
    );
    assert_eq!(
        acc.text_mismatch, 1,
        "the mismatched occurrence is refused and surfaced"
    );
}

// _(Guarded positional join — super-keyword inline-module branch)_ — a `super` token inside an
// inline `mod` block resolves from the containing module (the document's module extended by the
// inline chain), so depth 1 reaches the document module itself and depth 2 its parent.
#[test]
fn super_inside_inline_module_resolves_from_the_inline_chain() {
    let source = "\
mod tests {
    use super::x;
    use super::super::y;
}
";
    // Document module `a::b`; inside `mod tests` the containing module is `a::b::tests`, so the
    // depth-1 `super` resolves to `a::b` — the document module itself, referenced here as a second
    // occurrence of the same symbol.
    let first_super = source.find("super").unwrap();
    let (l1, c1) = line_col(source, first_super);
    let mut doc_module = one_occ_symbol(
        "mycrate",
        &[("a", SegmentKind::Module), ("b", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(0, 0, 4, 0),
        OccurrenceRole::Definition,
    );
    doc_module.occurrences.push(ExtractedOccurrence {
        document_path: "m.rs".to_string(),
        range: SourceRange::new(l1, c1, l1, c1 + 5),
        role: OccurrenceRole::Reference,
    });
    // The depth-2 `super::super` reaches the document module's parent `a`.
    let line3_start = source.find("use super::super").unwrap();
    let second_super = source[line3_start + 5..].find("super").unwrap() + line3_start + 5;
    let (l2, c2) = line_col(source, second_super);
    let grandparent_ref = one_occ_symbol(
        "mycrate",
        &[("a", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(l2, c2, l2, c2 + 5),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![doc_module, grandparent_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::SuperKeyword),
        2,
        "depth 1 resolves to the document module, depth 2 to its parent, through the inline chain"
    );
    assert_eq!(acc.text_mismatch, 0);
}

/// Ingest one reference occurrence of desugar-correspondence `method` at the first occurrence of
/// `token` in `source`, returning the build's accounting. Each family test pins its own method and
/// construct so a regression narrowing any single family's match fails independently.
fn desugar_case(source: &str, token: &str, method: &str) -> silent_cartographer::graph::join::JoinAccounting {
    let pos = source.find(token).unwrap();
    let (line, col) = line_col(source, pos);
    let sym = one_occ_symbol(
        "core",
        &[
            ("ops", SegmentKind::Module),
            ("Op", SegmentKind::Type),
            (method, SegmentKind::Method),
        ],
        SymbolKind::Method,
        SymbolClass::External,
        "m.rs",
        SourceRange::new(line, col, line, col + token.len() as u32),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![sym]),
        &src,
    )
    .unwrap()
}

// _(Guarded positional join — operator branch, equality family)_
#[test]
fn equality_operator_aligns_for_eq() {
    let acc = desugar_case("fn f(a: u8, b: u8) -> bool { a == b }\n", "==", "eq");
    assert_eq!(
        acc.accepted(AlignmentRule::OperatorDesugar),
        1,
        "`==` accepted for `eq`"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — operator branch, ordered-comparison family)_
#[test]
fn ordered_comparison_aligns_for_lt() {
    let acc = desugar_case("fn f(a: u8, b: u8) -> bool { a < b }\n", "<", "lt");
    assert_eq!(acc.accepted(AlignmentRule::OperatorDesugar), 1, "`<` accepted for `lt`");
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — operator branch, ordered-comparison family)_ — `>` is anchored with its
// surrounding spaces because `desugar_case` locates the token by `find`, and the signature's own `->`
// contains a `>`.
#[test]
fn ordered_comparison_aligns_for_gt() {
    let acc = desugar_case("fn f(a: u8, b: u8) -> bool { a > b }\n", " > ", "gt");
    assert_eq!(acc.accepted(AlignmentRule::OperatorDesugar), 1, "`>` accepted for `gt`");
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — operator branch, compound-assignment family)_
#[test]
fn compound_assignment_aligns_for_add_assign() {
    let acc = desugar_case("fn f(mut a: u8) { a += 1; }\n", "+=", "add_assign");
    assert_eq!(
        acc.accepted(AlignmentRule::OperatorDesugar),
        1,
        "`+=` accepted for `add_assign`"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — operator branch, bitwise and shift families)_ — both parse as binary
// expressions; each sub-family is sampled at its own sigil.
#[test]
fn bitwise_and_shift_align_for_bitand_and_shl() {
    let bitand = desugar_case("fn f(a: u8, b: u8) -> u8 { a & b }\n", "&", "bitand");
    assert_eq!(
        bitand.accepted(AlignmentRule::OperatorDesugar),
        1,
        "`&` accepted for `bitand`"
    );
    assert_eq!(bitand.text_mismatch, 0);

    let shl = desugar_case("fn f(a: u8) -> u8 { a << 1 }\n", "<<", "shl");
    assert_eq!(
        shl.accepted(AlignmentRule::OperatorDesugar),
        1,
        "`<<` accepted for `shl`"
    );
    assert_eq!(shl.text_mismatch, 0);
}

// _(Guarded positional join — operator branch, unary family)_
#[test]
fn unary_not_aligns_for_not() {
    let acc = desugar_case("fn f(a: bool) -> bool { !a }\n", "!", "not");
    assert_eq!(
        acc.accepted(AlignmentRule::OperatorDesugar),
        1,
        "`!` accepted for `not`"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — operator branch, index family)_
#[test]
fn index_expression_aligns_for_index() {
    let acc = desugar_case("fn f(v: &[u8]) -> u8 { v[0] }\n", "[0]", "index");
    assert_eq!(
        acc.accepted(AlignmentRule::OperatorDesugar),
        1,
        "the index expression accepted for `index`"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — operator branch, deref family)_ — the explicit unary `*` only.
#[test]
fn explicit_deref_aligns_for_deref() {
    let acc = desugar_case("fn f(p: &u8) -> u8 { *p }\n", "*", "deref");
    assert_eq!(
        acc.accepted(AlignmentRule::OperatorDesugar),
        1,
        "explicit `*` accepted for `deref`"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — operator branch, call family)_ — a call expression on a callable
// value.
#[test]
fn call_expression_aligns_for_call() {
    let acc = desugar_case("fn f(g: fn(u8) -> u8) -> u8 { g(1) }\n", "g(1)", "call");
    assert_eq!(
        acc.accepted(AlignmentRule::OperatorDesugar),
        1,
        "the call expression accepted for `call`"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — operator branch, for-loop family)_ — accepted only on the loop
// construct itself.
#[test]
fn for_loop_aligns_for_into_iter() {
    let acc = desugar_case("fn f(v: Vec<u8>) { for _x in v {} }\n", "for", "into_iter");
    assert_eq!(
        acc.accepted(AlignmentRule::OperatorDesugar),
        1,
        "the `for` construct accepted for `into_iter`"
    );
    assert_eq!(acc.text_mismatch, 0);
}

/// Like [`desugar_case`], but the occurrence covers exactly `token`, located inside the first
/// occurrence of `anchor` — so an operator method is placed at its own operator, and a different
/// method can be placed at the same site.
fn desugar_case_at(
    source: &str,
    anchor: &str,
    token: &str,
    method: &str,
) -> silent_cartographer::graph::join::JoinAccounting {
    let pos = source.find(anchor).unwrap() + anchor.find(token).unwrap();
    let (line, col) = line_col(source, pos);
    let sym = one_occ_symbol(
        "core",
        &[
            ("ops", SegmentKind::Module),
            ("Op", SegmentKind::Type),
            (method, SegmentKind::Method),
        ],
        SymbolKind::Method,
        SymbolClass::External,
        "m.rs",
        SourceRange::new(line, col, line, col + token.len() as u32),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![sym]),
        &src,
    )
    .unwrap()
}

// _(Guarded positional join — operator branch, closed correspondence)_ — every arithmetic,
// comparison, bitwise, shift, compound-assignment, and unary operator method is accepted at its own
// operator construct, and refused at a construct of a different operator in the same family.
#[test]
fn every_operator_method_is_accepted_only_at_its_own_operator() {
    // (method, operator token) pairs; the operator is placed in a binary expression, a compound
    // assignment, or a unary expression according to its shape.
    let binary = [
        ("eq", "=="),
        ("ne", "!="),
        ("lt", "<"),
        ("le", "<="),
        ("gt", ">"),
        ("ge", ">="),
        ("add", "+"),
        ("sub", "-"),
        ("mul", "*"),
        ("div", "/"),
        ("rem", "%"),
        ("bitand", "&"),
        ("bitor", "|"),
        ("bitxor", "^"),
        ("shl", "<<"),
        ("shr", ">>"),
    ];
    let compound = [
        ("add_assign", "+="),
        ("sub_assign", "-="),
        ("mul_assign", "*="),
        ("div_assign", "/="),
        ("rem_assign", "%="),
        ("bitand_assign", "&="),
        ("bitor_assign", "|="),
        ("bitxor_assign", "^="),
        ("shl_assign", "<<="),
        ("shr_assign", ">>="),
    ];
    let unary = [("neg", "-"), ("not", "!")];

    let binary_source = |op: &str| format!("fn f(a: u8, b: u8) {{ let _x = a {op} b; }}\n");
    let compound_source = |op: &str| format!("fn f(mut a: u8, b: u8) {{ a {op} b; }}\n");
    let unary_source = |op: &str| format!("fn f(a: u8) {{ let _x = {op}a; }}\n");
    let accepted = |acc: &silent_cartographer::graph::join::JoinAccounting| {
        (acc.accepted(AlignmentRule::OperatorDesugar), acc.text_mismatch)
    };

    for (method, op) in binary {
        let acc = desugar_case_at(&binary_source(op), &format!(" {op} "), op, method);
        assert_eq!(accepted(&acc), (1, 0), "`{op}` accepted for `{method}`");
    }
    for (method, op) in compound {
        let acc = desugar_case_at(&compound_source(op), &format!(" {op} "), op, method);
        assert_eq!(accepted(&acc), (1, 0), "`{op}` accepted for `{method}`");
    }
    for (method, op) in unary {
        let acc = desugar_case_at(&unary_source(op), &format!("{op}a"), op, method);
        assert_eq!(accepted(&acc), (1, 0), "`{op}` accepted for `{method}`");
    }

    // One wrong-operator refusal per family: the method's construct kind is present, but it carries a
    // different operator.
    let add_at_sub = desugar_case_at(&binary_source("-"), " - ", "-", "add");
    assert_eq!(accepted(&add_at_sub), (0, 1), "`add` is refused at `a - b`");
    let not_at_neg = desugar_case_at(&unary_source("-"), "-a", "-", "not");
    assert_eq!(accepted(&not_at_neg), (0, 1), "`not` is refused at unary `-`");
    let add_assign_at_sub_assign = desugar_case_at(&compound_source("-="), " -= ", "-=", "add_assign");
    assert_eq!(
        accepted(&add_assign_at_sub_assign),
        (0, 1),
        "`add_assign` is refused at `a -= b`"
    );
}

// _(Guarded positional join — operator branch, index family)_ — rust-analyzer emits one `index`
// occurrence per bracket token; both independently accept under the operator-desugar rule (no
// dedup), while an `index` occurrence away from any index expression stays refused.
#[test]
fn indexing_occurrences_accepted_at_both_brackets() {
    let source = "fn f(v: &[u8]) -> u8 { v[0] }\nfn g() {}\n";
    let bracket_open = source.find('[').unwrap() + 1; // `v[0]`'s '[' (skip past `&[u8]`'s own '[')
    let bracket_open = source[bracket_open..].find('[').unwrap() + bracket_open;
    let bracket_close = source.find(']').unwrap() + 1;
    let bracket_close = source[bracket_close..].find(']').unwrap() + bracket_close;
    let (ol, oc) = line_col(source, bracket_open);
    let (cl, cc) = line_col(source, bracket_close);
    let elsewhere = source.find("fn g").unwrap();
    let (el, ec) = line_col(source, elsewhere);

    let make = |line: u32, col: u32| {
        one_occ_symbol(
            "core",
            &[
                ("ops", SegmentKind::Module),
                ("Index", SegmentKind::Type),
                ("index", SegmentKind::Method),
            ],
            SymbolKind::Method,
            SymbolClass::External,
            "m.rs",
            SourceRange::new(line, col, line, col + 1),
            OccurrenceRole::Reference,
        )
    };
    let at_open = make(ol, oc);
    let at_close = make(cl, cc);
    let elsewhere_occ = make(el, ec);

    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![at_open, at_close, elsewhere_occ]),
        &src,
    )
    .unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::OperatorDesugar),
        2,
        "both bracket occurrences accepted independently, no dedup"
    );
    assert_eq!(acc.text_mismatch, 1, "the off-index occurrence stays refused");
}

// _(Guarded positional join — default rule, tuple-field branch)_ — a field occurrence named `0` at
// the `0` token of `x.0` aligns under the default (exact) rule, via the tuple-field name-node
// extension.
#[test]
fn tuple_field_index_accepted_under_default_rule() {
    let source = "fn f(x: (u8, u8)) -> u8 { x.0 }\n";
    let field_tok = source.find(".0").unwrap() + 1;
    let (line, col) = line_col(source, field_tok);
    let field_ref = one_occ_symbol(
        "mycrate",
        &[("0", SegmentKind::Term)],
        SymbolKind::Field,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(line, col, line, col + 1),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![field_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::Exact),
        1,
        "the tuple-field index accepted under the default rule"
    );
    assert_eq!(acc.text_mismatch, 0);
}

// _(Guarded positional join — self-keyword branch, qualifier arm)_ — an impl header spelling a
// path-qualified self type compares by base name: `impl output::Answer` accepts expected `Answer`.
#[test]
fn path_qualified_impl_header_compares_by_base_name() {
    let source = "\
mod output {
    pub struct Answer;
}
impl output::Answer {
    fn wrap() -> Self {
        output::Answer
    }
}
";
    let self_tok = source.find("Self").unwrap();
    let (sl, sc) = line_col(source, self_tok);
    let answer_ref = one_occ_symbol(
        "mycrate",
        &[("output", SegmentKind::Module), ("Answer", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(sl, sc, sl, sc + 4),
        OccurrenceRole::Reference,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![answer_ref]),
        &src,
    )
    .unwrap();
    assert_eq!(
        acc.accepted(AlignmentRule::SelfKeyword),
        1,
        "the qualified impl header compares by base name"
    );
    assert_eq!(acc.text_mismatch, 0);
}

/// A twin symbol carrying only its own definition occurrence, for a group-addressed duplicate index.
fn twin(descriptor: Descriptor, kind: SymbolKind, doc: &str, def_range: SourceRange) -> ExtractedSymbol {
    ExtractedSymbol {
        descriptor: Some(descriptor),
        kind,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: doc.to_string(),
            range: def_range,
            role: OccurrenceRole::Definition,
        }],
    }
}

/// A group reference occurrence at `doc`/`range`, for a [`DuplicateGroup`].
fn group_ref(doc: &str, range: SourceRange) -> ExtractedOccurrence {
    ExtractedOccurrence {
        document_path: doc.to_string(),
        range,
        role: OccurrenceRole::Reference,
    }
}

/// A multi-document index carrying `symbols` and one duplicate group over `descriptor` with
/// `group_occurrences`.
fn duplicate_group_index(
    documents: &[&str],
    symbols: Vec<ExtractedSymbol>,
    descriptor: Descriptor,
    group_occurrences: Vec<ExtractedOccurrence>,
) -> ExtractedIndex {
    ExtractedIndex {
        provenance: support::provenance(),
        documents: documents
            .iter()
            .map(|p| SourceDocument {
                path: p.to_string(),
                encoding: PositionEncoding::Utf8,
            })
            .collect(),
        symbols,
        duplicate_groups: vec![DuplicateGroup {
            descriptor,
            occurrences: group_occurrences,
        }],
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    }
}

fn widget_descriptor() -> Descriptor {
    Descriptor::new("dupcrate", vec![DescriptorSegment::new("Widget", SegmentKind::Type)])
}

// _(A reference in one duplicate's unit is attributed to it — defining-document branch)_ — a
// group reference sitting in a twin's own defining document attributes to that twin, carrying
// `defining_document` locality provenance.
#[test]
fn reference_in_twins_defining_document_attributes_via_defining_document_locality() {
    // twin_a defines and is referenced again in a.rs; twin_b defines in b.rs.
    let a_source = "struct Widget;\nfn use_a() { let _w: Widget = Widget; }\n";
    let b_source = "struct Widget;\n";

    let twin_a = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "a.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    let twin_b = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "b.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    // The reference: the second "Widget" token on line 1 of a.rs.
    let ref_pos = a_source.match_indices("Widget").nth(1).unwrap().0;
    let (rl, rc) = line_col(a_source, ref_pos);
    let group_occ = group_ref("a.rs", SourceRange::new(rl, rc, rl, rc + "Widget".len() as u32));

    let index = duplicate_group_index(
        &["a.rs", "b.rs"],
        vec![twin_a, twin_b],
        widget_descriptor(),
        vec![group_occ],
    );
    let src = vec![
        ("a.rs".to_string(), a_source.to_string()),
        ("b.rs".to_string(), b_source.to_string()),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(acc.duplicate_ambiguous, 0, "the reference is settled, not ambiguous");
    assert_eq!(
        acc.accepted(AlignmentRule::Exact),
        3,
        "two definitions plus the settled reference align exactly"
    );

    // The reference attributed to the a.rs twin specifically, carrying defining_document provenance.
    let twins = store.symbols_by_shortname("Widget").unwrap();
    let a_twin = twins
        .iter()
        .find(|t| t.document_path.as_deref() == Some("a.rs"))
        .expect("the a.rs twin is persisted");
    let b_twin = twins
        .iter()
        .find(|t| t.document_path.as_deref() == Some("b.rs"))
        .expect("the b.rs twin is persisted");
    let a_refs = store.references_of(&a_twin.canonical_id).unwrap();
    let b_refs = store.references_of(&b_twin.canonical_id).unwrap();
    assert_eq!(
        a_refs.len(),
        1,
        "the reference attributes to the twin in whose document it sits"
    );
    assert_eq!(
        a_refs[0].locality.as_deref(),
        Some("defining_document"),
        "the attribution carries defining_document locality provenance: {a_refs:?}"
    );
    assert!(b_refs.is_empty(), "the other twin owns no reference");
}

// _(A reference in one duplicate's unit is attributed to it — provenance round-trip)_ — the
// locality rule that selected a group reference's twin is persisted alongside the attribution and
// retrieved unchanged; an ordinary (non-duplicated) attribution's locality is absent.
#[test]
fn locality_provenance_round_trips_through_the_store() {
    let a_source = "struct Widget;\nfn use_a() { let _w: Widget = Widget; }\n";
    let b_source = "struct Widget;\n";

    let twin_a = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "a.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    let twin_b = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "b.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    let ref_pos = a_source.match_indices("Widget").nth(1).unwrap().0;
    let (rl, rc) = line_col(a_source, ref_pos);
    let group_occ = group_ref("a.rs", SourceRange::new(rl, rc, rl, rc + "Widget".len() as u32));

    let index = duplicate_group_index(
        &["a.rs", "b.rs"],
        vec![twin_a, twin_b],
        widget_descriptor(),
        vec![group_occ],
    );
    let src = vec![
        ("a.rs".to_string(), a_source.to_string()),
        ("b.rs".to_string(), b_source.to_string()),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let twins = store.symbols_by_shortname("Widget").unwrap();
    let a_twin = twins
        .iter()
        .find(|t| t.document_path.as_deref() == Some("a.rs"))
        .unwrap();
    let refs = store.references_of(&a_twin.canonical_id).unwrap();
    assert_eq!(
        refs[0].locality.as_deref(),
        Some("defining_document"),
        "the locality provenance is retrieved unchanged after persistence: {refs:?}"
    );

    // An ordinary attribution (no duplicated descriptor involved) carries no locality tag.
    let ordinary_store = ingest_fixture();
    let connect_refs = ordinary_store.references_of(&connect_id()).unwrap();
    assert_eq!(connect_refs.len(), 1);
    assert_eq!(
        connect_refs[0].locality, None,
        "an ordinary attribution's locality is absent, not a stray tag"
    );
}

// _(A reference in one duplicate's unit is attributed to it — module-chain branch)_ — a group
// reference sitting in a document reachable only through one twin's module-declaration chain
// attributes to that twin, carrying `module_chain` locality provenance.
#[test]
fn reference_reachable_only_through_one_twins_module_chain_attributes_via_module_chain_locality() {
    // Two Widget twins define from their own crate-root documents; crate_a.rs additionally declares
    // a submodule `sub` living in sub_a.rs. The group reference sits in sub_a.rs, reachable only
    // through crate_a.rs's module chain — crate_b.rs has no such submodule.
    let crate_a_source = "struct Widget;\nmod sub;\n";
    let crate_b_source = "struct Widget;\n";
    let sub_a_source = "fn use_widget() { let _w: Widget = Widget; }\n";

    let twin_a = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "crate_a.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    let twin_b = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "crate_b.rs",
        SourceRange::new(0, 7, 0, 13),
    );

    // The module-declaration evidence `parent_document_map` walks: module `sub`'s definition
    // document is sub_a.rs, and its one reference occurrence (the `mod sub;` declaration) sits in
    // crate_a.rs, so `parent_of["sub_a.rs"] == "crate_a.rs"`. The definition occurrence spans the
    // whole sub_a.rs document (the module-span alignment rule's shape); the reference occurrence
    // sits at `sub` in line 1 of crate_a.rs (`mod sub;`, after the `struct Widget;` line).
    let sub_descriptor = Descriptor::new("dupcrate", vec![DescriptorSegment::new("sub", SegmentKind::Module)]);
    let sub_a_lines = sub_a_source.matches('\n').count() as u32;
    let sub_def = ExtractedSymbol {
        descriptor: Some(sub_descriptor),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            ExtractedOccurrence {
                document_path: "sub_a.rs".to_string(),
                range: SourceRange::new(0, 0, sub_a_lines, 0),
                role: OccurrenceRole::Definition,
            },
            ExtractedOccurrence {
                document_path: "crate_a.rs".to_string(),
                range: SourceRange::new(1, 4, 1, 7),
                role: OccurrenceRole::Reference,
            },
        ],
    };

    let ref_pos = sub_a_source.match_indices("Widget").nth(1).unwrap().0;
    let (rl, rc) = line_col(sub_a_source, ref_pos);
    let group_occ = group_ref("sub_a.rs", SourceRange::new(rl, rc, rl, rc + "Widget".len() as u32));

    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec!["crate_a.rs", "crate_b.rs", "sub_a.rs"]
            .into_iter()
            .map(|p| SourceDocument {
                path: p.to_string(),
                encoding: PositionEncoding::Utf8,
            })
            .collect(),
        symbols: vec![twin_a, twin_b, sub_def],
        duplicate_groups: vec![DuplicateGroup {
            descriptor: widget_descriptor(),
            occurrences: vec![group_occ],
        }],
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };

    let src = vec![
        ("crate_a.rs".to_string(), crate_a_source.to_string()),
        ("crate_b.rs".to_string(), crate_b_source.to_string()),
        ("sub_a.rs".to_string(), sub_a_source.to_string()),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.duplicate_ambiguous, 0,
        "the reference resolves through the module chain, not ambiguous"
    );

    let twins = store.symbols_by_shortname("Widget").unwrap();
    let a_twin = twins
        .iter()
        .find(|t| t.document_path.as_deref() == Some("crate_a.rs"))
        .expect("the crate_a.rs Widget twin is persisted");
    let b_twin = twins
        .iter()
        .find(|t| t.document_path.as_deref() == Some("crate_b.rs"))
        .expect("the crate_b.rs Widget twin is persisted");
    let a_refs = store.references_of(&a_twin.canonical_id).unwrap();
    let b_refs = store.references_of(&b_twin.canonical_id).unwrap();
    assert_eq!(
        a_refs.len(),
        1,
        "the reference attributes to the twin reachable through the module chain"
    );
    assert_eq!(
        a_refs[0].locality.as_deref(),
        Some("module_chain"),
        "the attribution carries module_chain locality provenance: {a_refs:?}"
    );
    assert!(
        b_refs.is_empty(),
        "the other twin, unreachable from sub_a.rs, owns no reference"
    );
}

// _(Module-chain evidence is declaration-site only)_ — a module referenced only through use-style
// path segments (no `mod name;` declaration site anywhere) derives no parent document, so a group
// reference in that module's document stays duplicate-ambiguous instead of walking an arbitrary
// reference to the wrong twin.
#[test]
fn use_style_module_references_derive_no_parent_and_group_reference_stays_ambiguous() {
    // twin_a's own defining document (crate_a.rs) carries a use-style reference to module `sub` —
    // the misattribution bait: a first-reference-wins derivation would walk sub.rs → crate_a.rs and
    // hand the reference to twin_a. Neither reference is a `mod sub;` declaration.
    let crate_a_source = "struct Widget;\nuse sub::thing;\n";
    let crate_b_source = "struct Widget;\n";
    let other_source = "use sub::other;\n";
    let sub_source = "fn use_widget() { let _w: Widget = Widget; }\n";

    let twin_a = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "crate_a.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    let twin_b = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "crate_b.rs",
        SourceRange::new(0, 7, 0, 13),
    );

    // Module `sub` defined in sub.rs, referenced from crate_a.rs and other.rs — both use-style path
    // segments, neither a declaration site.
    let a_ref_pos = crate_a_source.find("sub").unwrap();
    let (al, ac) = line_col(crate_a_source, a_ref_pos);
    let o_ref_pos = other_source.find("sub").unwrap();
    let (ol, oc) = line_col(other_source, o_ref_pos);
    let sub_lines = sub_source.matches('\n').count() as u32;
    let sub_def = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "dupcrate",
            vec![DescriptorSegment::new("sub", SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            ExtractedOccurrence {
                document_path: "sub.rs".to_string(),
                range: SourceRange::new(0, 0, sub_lines, 0),
                role: OccurrenceRole::Definition,
            },
            ExtractedOccurrence {
                document_path: "crate_a.rs".to_string(),
                range: SourceRange::new(al, ac, al, ac + 3),
                role: OccurrenceRole::Reference,
            },
            ExtractedOccurrence {
                document_path: "other.rs".to_string(),
                range: SourceRange::new(ol, oc, ol, oc + 3),
                role: OccurrenceRole::Reference,
            },
        ],
    };

    let ref_pos = sub_source.match_indices("Widget").nth(1).unwrap().0;
    let (rl, rc) = line_col(sub_source, ref_pos);
    let group_occ = group_ref("sub.rs", SourceRange::new(rl, rc, rl, rc + "Widget".len() as u32));

    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec!["crate_a.rs", "crate_b.rs", "other.rs", "sub.rs"]
            .into_iter()
            .map(|p| SourceDocument {
                path: p.to_string(),
                encoding: PositionEncoding::Utf8,
            })
            .collect(),
        symbols: vec![twin_a, twin_b, sub_def],
        duplicate_groups: vec![DuplicateGroup {
            descriptor: widget_descriptor(),
            occurrences: vec![group_occ],
        }],
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };

    let src = vec![
        ("crate_a.rs".to_string(), crate_a_source.to_string()),
        ("crate_b.rs".to_string(), crate_b_source.to_string()),
        ("other.rs".to_string(), other_source.to_string()),
        ("sub.rs".to_string(), sub_source.to_string()),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.duplicate_ambiguous, 1,
        "no declaration-site evidence connects sub.rs to any twin, so the reference is refused"
    );
    let twins = store.symbols_by_shortname("Widget").unwrap();
    for t in &twins {
        assert!(
            store.references_of(&t.canonical_id).unwrap().is_empty(),
            "no twin is attributed through use-style reference evidence"
        );
    }
}

// _(A reference by package name with no unit list is ambiguous)_ — a package-name token
// denotes the package's library target no matter which document it sits in, so containing-document
// locality must never hand it to the containing file's own crate root; with no authoritative target
// description available (the index's target inventory is not applicable), it is refused to
// duplicate-ambiguous. The `crate`-keyword form in the same document is target-relative by
// construction and keeps its locality attribution.
#[test]
fn package_name_reference_among_duplicated_crate_roots_is_ambiguous_while_crate_keyword_attributes() {
    // Two crate-root twins sharing descriptor `dupcrate` + terminal segment `crate` (package name
    // differs from the terminal name). root_a.rs carries BOTH reference forms. the target inventory is
    // not applicable (the `duplicate_group_index` helper's default): no target metadata is available.
    let root_a_source = "use dupcrate::thing;\nuse crate::other;\n";
    let root_b_source = "fn placeholder() {}\n";

    let crate_descriptor = || Descriptor::new("dupcrate", vec![DescriptorSegment::new("crate", SegmentKind::Module)]);
    let a_lines = root_a_source.matches('\n').count() as u32;
    let b_lines = root_b_source.matches('\n').count() as u32;
    // Crate-root twin definitions span their whole documents (the module-span rule's shape).
    let twin_a = twin(
        crate_descriptor(),
        SymbolKind::Module,
        "root_a.rs",
        SourceRange::new(0, 0, a_lines, 0),
    );
    let twin_b = twin(
        crate_descriptor(),
        SymbolKind::Module,
        "root_b.rs",
        SourceRange::new(0, 0, b_lines, 0),
    );

    // Group references, both in twin_a's own defining document: the package-name token and the
    // `crate` keyword token.
    let pkg_pos = root_a_source.find("dupcrate").unwrap();
    let (pl, pc) = line_col(root_a_source, pkg_pos);
    let pkg_occ = group_ref("root_a.rs", SourceRange::new(pl, pc, pl, pc + "dupcrate".len() as u32));
    let kw_pos = root_a_source.find("crate::other").unwrap();
    let (kl, kc) = line_col(root_a_source, kw_pos);
    let kw_occ = group_ref("root_a.rs", SourceRange::new(kl, kc, kl, kc + "crate".len() as u32));

    let index = duplicate_group_index(
        &["root_a.rs", "root_b.rs"],
        vec![twin_a, twin_b],
        crate_descriptor(),
        vec![pkg_occ, kw_occ],
    );
    let src = vec![
        ("root_a.rs".to_string(), root_a_source.to_string()),
        ("root_b.rs".to_string(), root_b_source.to_string()),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.duplicate_ambiguous, 1,
        "the package-name token is refused to duplicate-ambiguous, never attributed by locality"
    );
    assert_eq!(
        acc.accepted(AlignmentRule::CrateRoot),
        1,
        "the crate-keyword token still attributes under the crate-root rule"
    );

    let roots = store.symbols_by_shortname("crate").unwrap();
    let a_root = roots
        .iter()
        .find(|r| r.document_path.as_deref() == Some("root_a.rs"))
        .expect("the root_a.rs twin is persisted");
    let b_root = roots
        .iter()
        .find(|r| r.document_path.as_deref() == Some("root_b.rs"))
        .expect("the root_b.rs twin is persisted");
    let a_refs = store.references_of(&a_root.canonical_id).unwrap();
    assert_eq!(
        a_refs.len(),
        1,
        "only the crate-keyword reference attributes to the containing twin: {a_refs:?}"
    );
    assert_eq!(a_refs[0].rule, "crate_root");
    assert_eq!(
        a_refs[0].locality.as_deref(),
        Some("defining_document"),
        "the keyword attribution keeps its locality provenance: {a_refs:?}"
    );
    assert!(
        store.references_of(&b_root.canonical_id).unwrap().is_empty(),
        "the other twin owns nothing"
    );

    // The refused package-name occurrence is inspectable as a duplicate-ambiguous discrepancy.
    let rows = store.all_discrepancies().unwrap();
    assert!(
        rows.iter()
            .any(|r| r.outcome == "duplicate_ambiguous" && r.expected_name == "crate"),
        "the package-name refusal is surfaced: {rows:?}"
    );
}

// _(A reference by package name is attributed to the library)_ — with the build system's target
// description available, a package-name token attributes to the twin defined at the package's
// library root — never to the containing document's own crate root — under `target_metadata`
// locality provenance; the `crate`-keyword token in the same document keeps ordinary locality.
#[test]
fn package_name_reference_resolves_to_the_library_twin_via_target_metadata() {
    // Two crate-root twins; the build metadata names root_b.rs as the library target's root. The
    // package-name token sits in root_a.rs — the OTHER twin's document, the misattribution bait.
    let root_a_source = "use dupcrate::thing;\nuse crate::other;\n";
    let root_b_source = "fn placeholder() {}\n";

    let crate_descriptor = || Descriptor::new("dupcrate", vec![DescriptorSegment::new("crate", SegmentKind::Module)]);
    let a_lines = root_a_source.matches('\n').count() as u32;
    let b_lines = root_b_source.matches('\n').count() as u32;
    let twin_a = twin(
        crate_descriptor(),
        SymbolKind::Module,
        "root_a.rs",
        SourceRange::new(0, 0, a_lines, 0),
    );
    let twin_b = twin(
        crate_descriptor(),
        SymbolKind::Module,
        "root_b.rs",
        SourceRange::new(0, 0, b_lines, 0),
    );

    let pkg_pos = root_a_source.find("dupcrate").unwrap();
    let (pl, pc) = line_col(root_a_source, pkg_pos);
    let pkg_occ = group_ref("root_a.rs", SourceRange::new(pl, pc, pl, pc + "dupcrate".len() as u32));
    let kw_pos = root_a_source.find("crate::other").unwrap();
    let (kl, kc) = line_col(root_a_source, kw_pos);
    let kw_occ = group_ref("root_a.rs", SourceRange::new(kl, kc, kl, kc + "crate".len() as u32));

    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec!["root_a.rs", "root_b.rs"]
            .into_iter()
            .map(|p| SourceDocument {
                path: p.to_string(),
                encoding: PositionEncoding::Utf8,
            })
            .collect(),
        symbols: vec![twin_a, twin_b],
        duplicate_groups: vec![DuplicateGroup {
            descriptor: crate_descriptor(),
            occurrences: vec![pkg_occ, kw_occ],
        }],
        targets: TargetInventory::Available {
            targets: vec![
                BuildTarget {
                    package: "dupcrate".to_string(),
                    kind: "bin".to_string(),
                    name: "other".to_string(),
                    root: "root_a.rs".to_string(),
                    manifest: "Cargo.toml".to_string(),
                },
                BuildTarget {
                    package: "dupcrate".to_string(),
                    kind: "lib".to_string(),
                    name: "dupcrate".to_string(),
                    root: "root_b.rs".to_string(),
                    manifest: "Cargo.toml".to_string(),
                },
            ],
            manifests: Default::default(),
        },
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let src = vec![
        ("root_a.rs".to_string(), root_a_source.to_string()),
        ("root_b.rs".to_string(), root_b_source.to_string()),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.duplicate_ambiguous, 0,
        "both reference forms resolve — nothing is left ambiguous"
    );
    assert_eq!(
        acc.accepted(AlignmentRule::CrateRoot),
        2,
        "package-name and crate-keyword tokens both align under the crate-root rule"
    );

    let roots = store.symbols_by_shortname("crate").unwrap();
    let a_root = roots
        .iter()
        .find(|r| r.document_path.as_deref() == Some("root_a.rs"))
        .expect("the root_a.rs twin is persisted");
    let b_root = roots
        .iter()
        .find(|r| r.document_path.as_deref() == Some("root_b.rs"))
        .expect("the root_b.rs twin is persisted");

    // The package-name token attributes to the LIBRARY twin (root_b.rs), never to the containing
    // document's own crate root, and carries the target-description evidence as provenance.
    let b_refs = store.references_of(&b_root.canonical_id).unwrap();
    assert_eq!(
        b_refs.len(),
        1,
        "the package-name reference attributes to the library twin: {b_refs:?}"
    );
    assert_eq!(b_refs[0].rule, "crate_root");
    assert_eq!(
        b_refs[0].locality.as_deref(),
        Some("target_metadata"),
        "the attribution carries the target-metadata evidence: {b_refs:?}"
    );

    // The crate-keyword token keeps ordinary locality: it attributes to its containing twin.
    let a_refs = store.references_of(&a_root.canonical_id).unwrap();
    assert_eq!(
        a_refs.len(),
        1,
        "the crate-keyword reference attributes to the containing twin: {a_refs:?}"
    );
    assert_eq!(
        a_refs[0].locality.as_deref(),
        Some("defining_document"),
        "the keyword attribution keeps ordinary locality provenance: {a_refs:?}"
    );
}

// _(A reference in one duplicate's unit is not attributed if no alignment rule accepts it)_ — a
// group reference in exactly one twin's defining document, whose source text does not spell the
// expected name, is refused as text-mismatch rather than attributed.
#[test]
fn locality_selected_occurrence_with_mismatched_text_is_refused_not_attributed() {
    let a_source = "struct Widget;\nfn use_a() { let _w = OTHER; }\n";
    let b_source = "struct Widget;\n";

    let twin_a = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "a.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    let twin_b = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "b.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    // The group occurrence's range points at "OTHER", not "Widget" — a text mismatch even though
    // a.rs is uniquely twin_a's defining document.
    let other_pos = a_source.find("OTHER").unwrap();
    let (rl, rc) = line_col(a_source, other_pos);
    let group_occ = group_ref("a.rs", SourceRange::new(rl, rc, rl, rc + "OTHER".len() as u32));

    let index = duplicate_group_index(
        &["a.rs", "b.rs"],
        vec![twin_a, twin_b],
        widget_descriptor(),
        vec![group_occ],
    );
    let src = vec![
        ("a.rs".to_string(), a_source.to_string()),
        ("b.rs".to_string(), b_source.to_string()),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.text_mismatch, 1,
        "locality selects the twin but the text still refuses"
    );
    assert_eq!(
        acc.duplicate_ambiguous, 0,
        "locality found a unique twin, so it is not ambiguous"
    );

    let twins = store.symbols_by_shortname("Widget").unwrap();
    for t in &twins {
        assert!(
            store.references_of(&t.canonical_id).unwrap().is_empty(),
            "no twin is attributed the mismatched reference"
        );
    }
    let rows = store.all_discrepancies().unwrap();
    assert!(
        rows.iter()
            .any(|r| r.outcome == "text_mismatch" && r.expected_name == "Widget"),
        "the refusal is surfaced as a text-mismatch discrepancy: {rows:?}"
    );
}

/// The canonical identity of the fixture's `size`-property `self` param twin at collision rank
/// `rank` (the getter's twin ranks 0 — its definition precedes the setter's in `pkg/shapes.py`).
fn py_size_self_twin_id(rank: u32) -> CanonicalId {
    CanonicalId::from_raw(format!(
        "py-ws::python-conformance::pkg::shapes::Widget::size::self#{rank}"
    ))
}

// _(A reference in a declaration that holds exactly one duplicate is attributed to it)_ — the
// fixture's `size` property getter/setter pair share one `self`-param descriptor (a real
// same-document twin group in the committed index); the getter-body `self` reference attributes to
// the getter's twin and the setter-body `self` reference to the setter's twin, each carrying
// `declaration_scope` locality provenance.
#[test]
fn same_document_reference_inside_one_twin_scope_attributes() {
    let mut store = GraphStore::open_in_memory().unwrap();
    let index = support::python_fixture_index();
    let sources = support::python_fixture_sources();
    let acc = ingest(&mut store, &py_ws(), Some(WS_ROOT), &index, &sources).unwrap();

    // Both twin-group references resolve by declaration scope: the ambiguous bucket is empty, and
    // the duplicated-group disclosure still reports the twin group itself (attribution settles
    // references, it does not un-disclose the duplicate).
    assert_eq!(
        acc.duplicate_ambiguous, 0,
        "the scope-resolved references left the ambiguous bucket"
    );
    let groups = store.duplicated_groups().unwrap();
    assert_eq!(
        groups.len(),
        1,
        "the size-property self twin group is still disclosed: {groups:?}"
    );

    // Getter twin (#0): its definition is the `self` in `def size(self):`; the scope-attributed
    // reference is the `self` in the getter body (`return self._size`).
    let getter_refs = store.references_of(&py_size_self_twin_id(0)).unwrap();
    assert_eq!(
        getter_refs.len(),
        1,
        "the getter-body self reference attributes to the getter twin: {getter_refs:?}"
    );
    assert_eq!(getter_refs[0].document_path, "pkg/shapes.py");
    assert_eq!(
        getter_refs[0].locality.as_deref(),
        Some("declaration_scope"),
        "the attribution carries declaration_scope locality provenance: {getter_refs:?}"
    );

    // Setter twin (#1): the `self` in the setter body (`self._size = value`).
    let setter_refs = store.references_of(&py_size_self_twin_id(1)).unwrap();
    assert_eq!(
        setter_refs.len(),
        1,
        "the setter-body self reference attributes to the setter twin: {setter_refs:?}"
    );
    assert_eq!(setter_refs[0].document_path, "pkg/shapes.py");
    assert_eq!(
        setter_refs[0].locality.as_deref(),
        Some("declaration_scope"),
        "the attribution carries declaration_scope locality provenance: {setter_refs:?}"
    );

    // The two references are distinct sites (getter body precedes setter body).
    assert_ne!(getter_refs[0].span, setter_refs[0].span, "distinct reference sites");
    assert!(
        getter_refs[0].span.0 < setter_refs[0].span.0,
        "the getter-body reference precedes the setter-body reference"
    );
}

// _(A reference in a declaration that holds several duplicates is ambiguous)_ —
// two twin definitions inside one declaration (a module block) and a reference in a sibling
// function of that block: the innermost twin-bearing declaration (the block) holds both twins, so
// the reference stays duplicate-ambiguous.
#[test]
fn same_document_reference_with_shared_deciding_scope_stays_ambiguous() {
    let source = "\
mod holder {
    struct Widget;
    struct Widget;
    fn sib() { let _w: Widget = Widget; }
}
";
    let twin_a = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "dup.rs",
        SourceRange::new(1, 11, 1, 17),
    );
    let twin_b = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "dup.rs",
        SourceRange::new(2, 11, 2, 17),
    );
    // The reference: the first "Widget" token inside `sib` (line 3).
    let group_occ = group_ref("dup.rs", SourceRange::new(3, 23, 3, 29));

    let index = duplicate_group_index(&["dup.rs"], vec![twin_a, twin_b], widget_descriptor(), vec![group_occ]);
    let src = vec![("dup.rs".to_string(), source.to_string())];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.duplicate_ambiguous, 1,
        "the deciding scope holds both twins, so the reference stays ambiguous"
    );
    let twins = store.symbols_by_shortname("Widget").unwrap();
    for t in &twins {
        assert!(
            store.references_of(&t.canonical_id).unwrap().is_empty(),
            "no twin is attributed the ambiguous reference"
        );
    }
}

// _(A reference outside every declaration that holds a duplicate is ambiguous)_ —
// two twins at document top level and a reference inside a function: no enclosing declaration
// contains a twin definition (the document itself is not a deciding scope), so the reference stays
// duplicate-ambiguous.
#[test]
fn same_document_reference_outside_any_twin_scope_stays_ambiguous() {
    let source = "\
struct Widget;
struct Widget;
fn use_widget() { let _w: Widget = Widget; }
";
    let twin_a = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "dup.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    let twin_b = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "dup.rs",
        SourceRange::new(1, 7, 1, 13),
    );
    // The reference: the first "Widget" token inside `use_widget` (line 2).
    let group_occ = group_ref("dup.rs", SourceRange::new(2, 26, 2, 32));

    let index = duplicate_group_index(&["dup.rs"], vec![twin_a, twin_b], widget_descriptor(), vec![group_occ]);
    let src = vec![("dup.rs".to_string(), source.to_string())];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.duplicate_ambiguous, 1,
        "no enclosing declaration contains a twin, so the reference stays ambiguous"
    );
    let twins = store.symbols_by_shortname("Widget").unwrap();
    for t in &twins {
        assert!(
            store.references_of(&t.canonical_id).unwrap().is_empty(),
            "no twin is attributed the ambiguous reference"
        );
    }
}

// _(Scenario: Scope locality does not bypass the guarded join)_ — a reference inside exactly one
// twin's scope whose source token satisfies no alignment rule is refused with zero aligned rows;
// scope locality selects the target, it never overrides a text refusal.
#[test]
fn scope_locality_does_not_bypass_alignment() {
    let source = "\
fn a() {
    struct Widget;
    let _x = OTHER;
}
fn b() {
    struct Widget;
}
";
    let twin_a = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "dup.rs",
        SourceRange::new(1, 11, 1, 17),
    );
    let twin_b = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "dup.rs",
        SourceRange::new(5, 11, 5, 17),
    );
    // The reference: the "OTHER" token inside `a` — exactly one twin (twin_a) is in scope, but the
    // token does not spell "Widget".
    let group_occ = group_ref("dup.rs", SourceRange::new(2, 13, 2, 18));

    let index = duplicate_group_index(&["dup.rs"], vec![twin_a, twin_b], widget_descriptor(), vec![group_occ]);
    let src = vec![("dup.rs".to_string(), source.to_string())];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.text_mismatch, 1,
        "scope locality selects the twin but the text still refuses"
    );
    assert_eq!(
        acc.duplicate_ambiguous, 0,
        "scope locality found a unique twin, so it is not ambiguous"
    );
    let twins = store.symbols_by_shortname("Widget").unwrap();
    for t in &twins {
        assert!(
            store.references_of(&t.canonical_id).unwrap().is_empty(),
            "no twin is attributed the mismatched reference"
        );
    }
}

// _(A reference outside every duplicate's unit is ambiguous)_ — a group reference whose
// document is associated with no twin (no defining-document match, no module-chain path) is typed
// duplicate-ambiguous.
#[test]
fn reference_outside_every_twins_territory_is_ambiguous() {
    let a_source = "struct Widget;\n";
    let b_source = "struct Widget;\n";
    let c_source = "fn use_c() { let _w: Widget = Widget; }\n";

    let twin_a = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "a.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    let twin_b = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "b.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    // c.rs is neither twin's defining document, and no module-chain evidence connects it to either.
    let ref_pos = c_source.match_indices("Widget").nth(1).unwrap().0;
    let (rl, rc) = line_col(c_source, ref_pos);
    let group_occ = group_ref("c.rs", SourceRange::new(rl, rc, rl, rc + "Widget".len() as u32));

    let index = duplicate_group_index(
        &["a.rs", "b.rs", "c.rs"],
        vec![twin_a, twin_b],
        widget_descriptor(),
        vec![group_occ],
    );
    let src = vec![
        ("a.rs".to_string(), a_source.to_string()),
        ("b.rs".to_string(), b_source.to_string()),
        ("c.rs".to_string(), c_source.to_string()),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.duplicate_ambiguous, 1,
        "the reference lies outside every twin's territory"
    );
    let twins = store.symbols_by_shortname("Widget").unwrap();
    for t in &twins {
        assert!(store.references_of(&t.canonical_id).unwrap().is_empty());
    }
}

// _(A reference outside every duplicate's unit is ambiguous — inspectability)_ — the persisted
// duplicate-ambiguous discrepancy names the refused reference's document and expected name, and is linked
// to every twin the reference may denote, so an inspecting consumer sees which group it belongs to.
#[test]
fn group_ambiguous_discrepancy_is_persisted_and_linked_to_every_twin() {
    let a_source = "struct Widget;\n";
    let b_source = "struct Widget;\n";
    let c_source = "fn use_c() { let _w: Widget = Widget; }\n";

    let twin_a = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "a.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    let twin_b = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "b.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    let ref_pos = c_source.match_indices("Widget").nth(1).unwrap().0;
    let (rl, rc) = line_col(c_source, ref_pos);
    let group_occ = group_ref("c.rs", SourceRange::new(rl, rc, rl, rc + "Widget".len() as u32));

    let index = duplicate_group_index(
        &["a.rs", "b.rs", "c.rs"],
        vec![twin_a, twin_b],
        widget_descriptor(),
        vec![group_occ],
    );
    let src = vec![
        ("a.rs".to_string(), a_source.to_string()),
        ("b.rs".to_string(), b_source.to_string()),
        ("c.rs".to_string(), c_source.to_string()),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let ambiguous: Vec<_> = store
        .all_discrepancies()
        .unwrap()
        .into_iter()
        .filter(|d| d.outcome == "duplicate_ambiguous")
        .collect();
    assert_eq!(
        ambiguous.len(),
        1,
        "one persisted duplicate-ambiguous row: {ambiguous:?}"
    );
    assert_eq!(ambiguous[0].document_path, "c.rs");
    assert_eq!(ambiguous[0].expected_name, "Widget");

    let mut twin_ids: Vec<CanonicalId> = store
        .symbols_by_shortname("Widget")
        .unwrap()
        .into_iter()
        .map(|t| t.canonical_id)
        .collect();
    twin_ids.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    assert_eq!(twin_ids.len(), 2, "both twins are persisted");
    for id in &twin_ids {
        let uses = store.unconfirmed_uses_of(id).unwrap();
        assert_eq!(uses.len(), 1, "each twin lists the refused reference: {uses:?}");
        assert_eq!(uses[0].discrepancy, ambiguous[0]);
        assert_eq!(
            uses[0].candidates, twin_ids,
            "the discrepancy is linked to every twin it may denote"
        );
    }
}

// _(A reference outside every declaration that holds a duplicate is ambiguous)_ — a group reference whose
// document is the defining document of more than one twin (a genuinely shared document) is typed
// duplicate-ambiguous.
#[test]
fn reference_in_shared_territory_is_ambiguous() {
    // Both twins define from the same document (a file compiled into two targets, the design's
    // known hard case) — the defining-document rule finds two matches, not one.
    let source = "struct Widget;\nfn use_shared() { let _w: Widget = Widget; }\n";
    let twin_a = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "shared.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    let twin_b = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "shared.rs",
        SourceRange::new(0, 7, 0, 13),
    );

    let ref_pos = source.match_indices("Widget").nth(1).unwrap().0;
    let (rl, rc) = line_col(source, ref_pos);
    let group_occ = group_ref("shared.rs", SourceRange::new(rl, rc, rl, rc + "Widget".len() as u32));

    let index = duplicate_group_index(
        &["shared.rs"],
        vec![twin_a, twin_b],
        widget_descriptor(),
        vec![group_occ],
    );
    let src = vec![("shared.rs".to_string(), source.to_string())];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.duplicate_ambiguous, 1,
        "a document that is both twins' defining document settles to ambiguous, not a guess"
    );
}

// _(Join alignment accounting — conservation, locality-attributed input shape)_ — with a mix of
// locality-attributed group references and duplicate-ambiguous refusals, the per-rule acceptance
// counts and refusal counts still conserve the total occurrence count.
#[test]
fn conservation_holds_with_locality_attributed_and_ambiguous_group_references() {
    let a_source = "struct Widget;\nfn use_a() { let _w: Widget = Widget; }\n";
    let b_source = "struct Widget;\n";
    let c_source = "fn use_c() { let _w: Widget = Widget; }\n";

    let twin_a = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "a.rs",
        SourceRange::new(0, 7, 0, 13),
    );
    let twin_b = twin(
        widget_descriptor(),
        SymbolKind::Type,
        "b.rs",
        SourceRange::new(0, 7, 0, 13),
    );

    let a_ref_pos = a_source.match_indices("Widget").nth(1).unwrap().0;
    let (arl, arc) = line_col(a_source, a_ref_pos);
    let settled_occ = group_ref("a.rs", SourceRange::new(arl, arc, arl, arc + "Widget".len() as u32));

    let c_ref_pos = c_source.match_indices("Widget").nth(1).unwrap().0;
    let (crl, crc) = line_col(c_source, c_ref_pos);
    let ambiguous_occ = group_ref("c.rs", SourceRange::new(crl, crc, crl, crc + "Widget".len() as u32));

    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec!["a.rs", "b.rs", "c.rs"]
            .into_iter()
            .map(|p| SourceDocument {
                path: p.to_string(),
                encoding: PositionEncoding::Utf8,
            })
            .collect(),
        symbols: vec![twin_a, twin_b],
        duplicate_groups: vec![DuplicateGroup {
            descriptor: widget_descriptor(),
            occurrences: vec![settled_occ, ambiguous_occ],
        }],
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let total_occurrences = 2 /* definitions */ + 2 /* group references */;

    let src = vec![
        ("a.rs".to_string(), a_source.to_string()),
        ("b.rs".to_string(), b_source.to_string()),
        ("c.rs".to_string(), c_source.to_string()),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(acc.duplicate_ambiguous, 1, "the unsettled reference is ambiguous");
    assert_eq!(
        acc.accepted(AlignmentRule::Exact),
        3,
        "two definitions plus the locality-settled reference align"
    );
    assert_eq!(
        acc.total_semantic(),
        total_occurrences,
        "per-rule acceptances plus refusals conserve the total occurrence count"
    );
}

// _(Store & Schema — per-target imports edges)_ — after normalization splits twin crate roots into
// distinct symbols, each target's own module-scope reference produces an `imports` edge from that
// target's own crate-root identity, not a shared/collapsed one (each twin's imports stay
// independently attributable rather than collapsing into a shared blast radius).
#[test]
fn twin_crate_roots_produce_per_target_imports_edges_after_normalization() {
    // Two crate roots sharing an identical descriptor (the rust-analyzer true-duplicate defect),
    // each with its own module-scope `use` reference to a distinct external symbol.
    let source_a = "use ext::Alpha;";
    let source_b = "use ext::Beta;";
    let alpha_tok = source_a.find("Alpha").unwrap();
    let (al, ac) = line_col(source_a, alpha_tok);
    let beta_tok = source_b.find("Beta").unwrap();
    let (bl, bc) = line_col(source_b, beta_tok);

    let crate_descriptor = || Descriptor::new("dupcrate", vec![DescriptorSegment::new("crate", SegmentKind::Module)]);
    // Both definition occurrences land on the same merged symbol, as a backend that has not yet
    // learned to split twins would emit — `normalize` is what performs the split under test.
    let merged_root = ExtractedSymbol {
        descriptor: Some(crate_descriptor()),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            ExtractedOccurrence {
                document_path: "a.rs".to_string(),
                range: SourceRange::new(0, 0, 0, source_a.len() as u32),
                role: OccurrenceRole::Definition,
            },
            ExtractedOccurrence {
                document_path: "b.rs".to_string(),
                range: SourceRange::new(0, 0, 0, source_b.len() as u32),
                role: OccurrenceRole::Definition,
            },
        ],
    };
    let alpha = one_occ_symbol(
        "ext",
        &[("Alpha", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::External,
        "a.rs",
        SourceRange::new(al, ac, al, ac + 5),
        OccurrenceRole::Reference,
    );
    let beta = one_occ_symbol(
        "ext",
        &[("Beta", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::External,
        "b.rs",
        SourceRange::new(bl, bc, bl, bc + 4),
        OccurrenceRole::Reference,
    );

    let raw_index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![
            SourceDocument {
                path: "a.rs".to_string(),
                encoding: PositionEncoding::Utf8,
            },
            SourceDocument {
                path: "b.rs".to_string(),
                encoding: PositionEncoding::Utf8,
            },
        ],
        symbols: vec![merged_root, alpha, beta],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    // The normalization pass every backend flows through: splits the merged crate root into two
    // distinct twin symbols, one per definition document.
    let index = normalize(raw_index);
    assert_eq!(
        index.symbols.iter().filter(|s| s.kind == SymbolKind::Module).count(),
        2,
        "the merged crate root split into two distinct module symbols"
    );

    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![
        ("a.rs".to_string(), source_a.to_string()),
        ("b.rs".to_string(), source_b.to_string()),
    ];
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let roots = store.symbols_by_shortname("crate").unwrap();
    assert_eq!(roots.len(), 2, "two distinct crate-root symbols persisted: {roots:?}");
    let a_root = roots
        .iter()
        .find(|r| r.document_path.as_deref() == Some("a.rs"))
        .expect("the a.rs crate root is persisted");
    let b_root = roots
        .iter()
        .find(|r| r.document_path.as_deref() == Some("b.rs"))
        .expect("the b.rs crate root is persisted");

    let alpha_id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("ext", vec![DescriptorSegment::new("Alpha", SegmentKind::Type)]),
    );
    let beta_id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("ext", vec![DescriptorSegment::new("Beta", SegmentKind::Type)]),
    );

    let imports = store.edges(EdgeKind::Imports).unwrap();
    assert!(
        imports.contains(&(a_root.canonical_id.clone(), alpha_id.clone())),
        "a.rs's own crate root imports Alpha: {imports:?}"
    );
    assert!(
        imports.contains(&(b_root.canonical_id.clone(), beta_id.clone())),
        "b.rs's own crate root imports Beta: {imports:?}"
    );
    assert!(
        !imports.contains(&(a_root.canonical_id.clone(), beta_id)),
        "a.rs's crate root does not import b.rs's target: {imports:?}"
    );
    assert!(
        !imports.contains(&(b_root.canonical_id.clone(), alpha_id)),
        "b.rs's crate root does not import a.rs's target: {imports:?}"
    );
}

// _(Duplicated descriptors are disclosed — retrievable branch, store surface)_ — a store with a
// duplicated descriptor's twins returns one group naming the shared descriptor's base and both
// definitions.
#[test]
fn store_duplicated_groups_returns_the_shared_descriptor_and_its_definitions() {
    let mut store = GraphStore::open_in_memory().unwrap();
    let index = duplicate_index();
    let src = vec![("dup.rs".to_string(), DUP_SOURCE.to_string())];
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let groups = store.duplicated_groups().unwrap();
    assert_eq!(groups.len(), 1, "one duplicated-descriptor group: {groups:?}");
    let group = &groups[0];
    assert_eq!(
        group.descriptor_base, "test-ws::dupcrate::Widget",
        "the group names the shared descriptor's base identity"
    );
    assert_eq!(group.definitions.len(), 2, "both twins listed: {group:?}");
    for d in &group.definitions {
        assert_eq!(
            d.display_name, "Widget",
            "each group member is a Widget definition: {group:?}"
        );
        assert_eq!(d.kind, "type", "each group member is a type definition: {group:?}");
    }
}

// _(Duplicated descriptors are disclosed — no-duplicates branch, store surface)_ — a store with no
// duplicated descriptor returns a definite empty set, not a failure.
#[test]
fn store_duplicated_groups_is_a_definite_empty_set_without_duplicates() {
    let store = ingest_fixture();
    let groups = store.duplicated_groups().unwrap();
    assert!(
        groups.is_empty(),
        "no duplicated descriptors on the standard fixture: {groups:?}"
    );
}

// _(Duplicated descriptors are disclosed — collision-vs-duplicate boundary)_ — two DISTINCT
// descriptors whose canonical base projections collide (same names, different segment kinds) receive
// `#<rank>` disambiguators from identity projection but are NOT duplicated descriptors: their
// references attribute normally, and `duplicated_groups` must not report them as twins.
#[test]
fn canonical_collision_groups_are_not_reported_as_duplicated_descriptors() {
    // `m::f` as a Term and `m::f` as a Method: distinct descriptors, identical base projection.
    let source = "const f: u8 = 1;\nfn f() {}\n";
    let const_pos = source.find('f').unwrap();
    let (cl, cc) = line_col(source, const_pos);
    let fn_pos = source
        .match_indices('f')
        .find(|(i, _)| source[..*i].ends_with("fn "))
        .unwrap()
        .0;
    let (fl, fc) = line_col(source, fn_pos);

    let as_term = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "c",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("f", SegmentKind::Term),
            ],
        )),
        kind: SymbolKind::Constant,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "m.rs".to_string(),
            range: SourceRange::new(cl, cc, cl, cc + 1),
            role: OccurrenceRole::Definition,
        }],
    };
    let as_method = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "c",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("f", SegmentKind::Method),
            ],
        )),
        kind: SymbolKind::Method,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "m.rs".to_string(),
            range: SourceRange::new(fl, fc, fl, fc + 1),
            role: OccurrenceRole::Definition,
        }],
    };

    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![as_term, as_method]),
        &src,
    )
    .unwrap();

    // Sanity: the pair really collided in projection (both carry a disambiguator) — otherwise this
    // test would be vacuous.
    let members = store.symbols_by_shortname("f").unwrap();
    assert_eq!(members.len(), 2, "both colliding symbols persisted: {members:?}");
    assert!(
        members.iter().all(|m| m.canonical_id.as_str().contains('#')),
        "the canonical collision was disambiguated: {members:?}"
    );

    // The contract: canonical-collision groups are not duplicated descriptors.
    let groups = store.duplicated_groups().unwrap();
    assert!(
        groups.is_empty(),
        "a canonical-collision pair must not be reported as a duplicated-descriptor group: {groups:?}"
    );
}

// Python (fixture-level): the guarded join and derived edges over the committed python-conformance
// fixture — no live tool.

fn py_ws() -> WorkspaceId {
    WorkspaceId::new("py-ws")
}

fn py_id(segments: &[(&str, SegmentKind)]) -> CanonicalId {
    let segs: Vec<DescriptorSegment> = segments.iter().map(|(n, k)| DescriptorSegment::new(*n, *k)).collect();
    silent_cartographer::identity::project_one(&py_ws(), &Descriptor::new("python-conformance", segs))
}

fn py_widget_id() -> CanonicalId {
    py_id(&[
        ("pkg", SegmentKind::Module),
        ("shapes", SegmentKind::Module),
        ("Widget", SegmentKind::Type),
    ])
}

fn py_base_id() -> CanonicalId {
    py_id(&[
        ("pkg", SegmentKind::Module),
        ("shapes", SegmentKind::Module),
        ("Base", SegmentKind::Type),
    ])
}

fn py_mixin_id() -> CanonicalId {
    py_id(&[
        ("pkg", SegmentKind::Module),
        ("shapes", SegmentKind::Module),
        ("Mixin", SegmentKind::Type),
    ])
}

fn py_gadget_id() -> CanonicalId {
    py_id(&[
        ("pkg", SegmentKind::Module),
        ("shapes", SegmentKind::Module),
        ("Gadget", SegmentKind::Type),
    ])
}

fn py_consumer_module_id() -> CanonicalId {
    py_id(&[("pkg", SegmentKind::Module), ("consumer", SegmentKind::Module)])
}

fn py_shapes_module_id() -> CanonicalId {
    py_id(&[("pkg", SegmentKind::Module), ("shapes", SegmentKind::Module)])
}

/// Run `check` over the store built from each committed Python fixture index, so a scenario holds
/// for every Python indexer, not only the first. The index file is printed so a failure names it.
fn for_each_python_fixture(check: impl Fn(&GraphStore)) {
    for file in PYTHON_FIXTURE_INDEXES {
        eprintln!("python fixture index: {file}");
        check(&ingest_python_fixture_from(file));
    }
}

// _(Python declaration in a package initializer belongs to the package)_ — a class declared in
// `pkg/__init__.py` projects under the package, with no `__init__` segment.
#[test]
fn package_initializer_declaration_belongs_to_package() {
    for_each_python_fixture(|store| {
        let client = py_id(&[("pkg", SegmentKind::Module), ("Client", SegmentKind::Type)]);
        assert_eq!(client.as_str(), "py-ws::python-conformance::pkg::Client");
        let row = store
            .symbol(&client)
            .unwrap()
            .expect("Client is persisted under the package");
        assert_eq!(row.document_path.as_deref(), Some("pkg/__init__.py"));
    });
}

// _(Python module global is one segment)_ — an annotated module global, which scip-python names
// twice, projects with its name once.
#[test]
fn annotated_module_global_projects_with_one_segment() {
    for_each_python_fixture(|store| {
        let global = py_id(&[
            ("pkg", SegmentKind::Module),
            ("consumer", SegmentKind::Module),
            ("current_app", SegmentKind::Term),
        ]);
        assert!(store.symbol(&global).unwrap().is_some(), "{global} is persisted");
    });
}

// Python modules are named by their module, not by scip-python's `__init__` terminal segment, and a
// module-level function is a function while a class member is a method; identity is unchanged.
#[test]
fn python_module_and_callable_display_and_kind() {
    for_each_python_fixture(|store| {
        let shapes = store.symbol(&py_shapes_module_id()).unwrap().unwrap();
        assert_eq!(
            (shapes.display_name.as_str(), shapes.kind.as_str()),
            ("shapes", "module")
        );
        let package = store.symbol(&py_id(&[("pkg", SegmentKind::Module)])).unwrap().unwrap();
        assert_eq!(package.display_name, "pkg");
        assert!(store.symbols_by_shortname("__init__").unwrap().is_empty());
        let found: Vec<_> = store
            .symbols_by_shortname("shapes")
            .unwrap()
            .into_iter()
            .map(|r| r.canonical_id)
            .collect();
        assert_eq!(found, vec![py_shapes_module_id()]);

        let build = store
            .symbol(&py_id(&[
                ("pkg", SegmentKind::Module),
                ("consumer", SegmentKind::Module),
                ("build", SegmentKind::Method),
            ]))
            .unwrap()
            .unwrap();
        assert_eq!(build.kind, "function");
        let render = store
            .symbol(&py_id(&[
                ("pkg", SegmentKind::Module),
                ("shapes", SegmentKind::Module),
                ("Widget", SegmentKind::Type),
                ("render", SegmentKind::Method),
            ]))
            .unwrap()
            .unwrap();
        assert_eq!(render.kind, "method");
    });
}

// _(Scenario: Python name token accepted under the default rule)_ — a Python occurrence whose
// location spells the symbol's own name aligns under the default rule; a Widget occurrence at any
// other token (the fixture's `W` alias use) carries the rule that actually accepted it, never a
// mislabeled default acceptance.
#[test]
fn python_name_token_aligns_under_default_rule() {
    for_each_python_fixture(|store| {
        let sources: std::collections::HashMap<String, String> =
            support::python_fixture_sources().into_iter().collect();
        let occs = store.occurrences_of(&py_widget_id()).unwrap();
        assert!(!occs.is_empty(), "Widget occurrences aligned");
        assert!(
            occs.iter().any(|o| o.role == "definition"),
            "the definition site aligns: {occs:?}"
        );
        assert!(
            occs.iter().any(|o| o.role == "reference"),
            "reference sites align: {occs:?}"
        );
        for occ in &occs {
            let text = &sources[&occ.document_path][occ.span.0..occ.span.1];
            if text == "Widget" {
                assert_eq!(
                    occ.rule, "exact",
                    "every acceptance at the symbol's own name token carries the default rule: {occ:?}"
                );
            } else {
                assert_eq!(
                    (text, occ.rule.as_str()),
                    ("W", "import_alias"),
                    "the only non-name-token acceptance is the alias use, with its own provenance: {occ:?}"
                );
            }
        }
    });
}

// _(Scenario: Python occurrence outside every rule stays refused)_ — an occurrence of symbol A at
// a token spelling unrelated symbol B's name (the star-re-export misattribution shape scip-python
// emits for all-star `__init__` packages) satisfies no rule: it lands in a typed discrepancy with
// zero aligned rows, never an aligned attribution.
#[test]
fn python_occurrence_outside_every_rule_stays_refused() {
    let source = "Beta\n";
    let alpha = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("Alpha", SegmentKind::Type),
            ],
        )),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        // Symbol A's occurrence points at the `Beta` token — a site spelling an unrelated symbol.
        occurrences: vec![py_occ("m.py", 0, 0, 4, OccurrenceRole::Reference)],
    };
    let index = py_synthetic_index(vec![alpha]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    // Zero aligned rows: no rule accepts the misattributed token.
    assert_eq!(acc.aligned_total(), 0, "no rule accepts the misattributed token");

    // Surfaced: the refusal is a typed discrepancy disclosing both sides of the mismatch.
    let rows = store.all_discrepancies().unwrap();
    let refused = rows
        .iter()
        .find(|r| r.document_path == "m.py" && r.expected_name == "Alpha")
        .unwrap_or_else(|| panic!("the misattributed occurrence surfaces as a discrepancy: {rows:?}"));
    assert_eq!(refused.outcome, "text_mismatch", "typed refusal outcome: {refused:?}");
    assert_eq!(
        refused.found_text.as_deref(),
        Some("Beta"),
        "the found token is disclosed: {refused:?}"
    );
}

// _(Scenario: Python import produces an imports edge)_ — a module-scope reference occurrence (the
// `from pkg.shapes import Widget` line) is attributed to the importing module itself and yields an
// `imports` edge from that module to the symbol.
#[test]
fn python_import_produces_imports_edge() {
    for_each_python_fixture(|store| {
        let imports = store.edges(EdgeKind::Imports).unwrap();
        assert!(
            imports.contains(&(py_consumer_module_id(), py_widget_id())),
            "imports edge from the importing module to Widget: {imports:?}"
        );
    });
}

// _(Scenario: Python import produces an imports edge)_ — a module whose origin marker the join
// refuses (a descriptor with no name to compare the token against) is still the importing module:
// the edge keeps that module as its source.
#[test]
fn python_import_edge_keeps_its_module_source_when_the_join_refused_the_marker() {
    let source = "from pkg import Widget\n";
    let module_descriptor = Descriptor::new("synthetic", Vec::new());
    let widget_descriptor = Descriptor::new(
        "synthetic",
        vec![
            DescriptorSegment::new("pkg", SegmentKind::Module),
            DescriptorSegment::new("Widget", SegmentKind::Type),
        ],
    );
    let module = ExtractedSymbol {
        descriptor: Some(module_descriptor.clone()),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", 0, 0, 0, OccurrenceRole::Definition)],
    };
    let widget = ExtractedSymbol {
        descriptor: Some(widget_descriptor.clone()),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", 0, 16, 22, OccurrenceRole::Reference)],
    };
    let index = py_synthetic_index(vec![module, widget]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];

    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::ModuleMarker),
        0,
        "the join refused the marker"
    );
    let module_id = silent_cartographer::identity::project_one(&ws(), &module_descriptor);
    let widget_id = silent_cartographer::identity::project_one(&ws(), &widget_descriptor);
    let imports = store.edges(EdgeKind::Imports).unwrap();
    assert!(
        imports.contains(&(module_id, widget_id)),
        "the importing module is the edge's source: {imports:?}"
    );
}

// _(Scenario: Python base class produces an edge)_ — the base-name token in the class definition
// header resolves through the aligned occurrence at exactly that location (as Rust impl headers
// do), yielding a `type_hierarchy` edge from the subclass to its base.
#[test]
fn python_base_class_produces_type_hierarchy_edge() {
    for_each_python_fixture(|store| {
        let edges = store.edges(EdgeKind::TypeHierarchy).unwrap();
        assert!(
            edges.contains(&(py_widget_id(), py_base_id())),
            "Widget(Base) yields Widget → Base: {edges:?}"
        );
    });
}

// _(Scenario: Multiple bases each produce an edge)_ — `class Gadget(Base, Mixin)` yields one edge
// per declared base; and the whole fixture yields exactly one edge per declared base across the
// file (skip-never-guess: nothing fabricated beyond the declared bases).
#[test]
fn python_multiple_bases_produce_one_edge_each() {
    for_each_python_fixture(|store| {
        let mut edges = store.edges(EdgeKind::TypeHierarchy).unwrap();
        edges.sort();
        let mut expected = vec![
            (py_widget_id(), py_base_id()),
            (py_gadget_id(), py_base_id()),
            (py_gadget_id(), py_mixin_id()),
        ];
        expected.sort();
        assert_eq!(edges, expected, "exactly one edge per declared base");
    });
}

// _(Scenario: Python module reference accepted under the module-name rule)_ — the `from pkg.shapes
// import Widget` line's module token (`shapes`, the terminal component of `pkg.shapes`) aligns under
// the module-name rule, with that rule as its persisted provenance.
#[test]
fn python_module_reference_aligns_under_module_name_rule() {
    for_each_python_fixture(|store| {
        let occs = store.occurrences_of(&py_shapes_module_id()).unwrap();
        assert!(
            occs.iter().any(|o| o.role == "reference" && o.rule == "module_name"),
            "the import-site module reference aligns under the module-name rule: {occs:?}"
        );
    });
}

// _(Module kind classification)_ — every `__init__`-terminal symbol in the committed fixture index
// carries `SymbolKind::Module`, as does the bare-namespace shape a `__name__`/`__file__` self-name
// token resolves to (a single `Module`-kind segment spelling the document's own dotted name, with no
// `__init__` terminal); no class/function/parameter symbol carries `SymbolKind::Module` under either
// shape. Classification keys off kind everywhere downstream, not scip-python's naming convention.
#[test]
fn python_module_symbols_classify_as_module_kind() {
    let index = support::python_fixture_index();
    for symbol in &index.symbols {
        let last_segment = symbol.descriptor.as_ref().and_then(|d| d.segments.last());
        let is_init_terminal = last_segment.is_some_and(|seg| seg.name == "__init__");
        let is_bare_namespace = last_segment.is_some_and(|seg| seg.kind == SegmentKind::Module);
        if is_init_terminal || is_bare_namespace {
            assert_eq!(
                symbol.kind,
                SymbolKind::Module,
                "__init__-terminal and bare-namespace symbols classify as module kind: {symbol:?}"
            );
        } else {
            assert_ne!(
                symbol.kind,
                SymbolKind::Module,
                "a symbol carrying neither module shape does not classify as module kind: {symbol:?}"
            );
        }
    }
}

// _(Scenario: Python module import produces a module-to-module edge)_ — `from pkg import shapes`
// names another module by its terminal component; the aligned module-name occurrence is attributed
// to the importing module itself, yielding an `imports` edge from `pkg.consumer` to `pkg.shapes`.
#[test]
fn python_module_import_produces_module_to_module_edge() {
    for_each_python_fixture(|store| {
        let imports = store.edges(EdgeKind::Imports).unwrap();
        assert!(
            imports.contains(&(py_consumer_module_id(), py_shapes_module_id())),
            "imports edge from the importing module to the imported module: {imports:?}"
        );
    });
}

/// The committed Python fixture indexes, one per Python indexer: the relative-import scenarios hold
/// for both.
const PYTHON_FIXTURE_INDEXES: [&str; 2] = ["index.scip", "ty-scip.scip"];

fn ingest_python_fixture_from(file: &str) -> GraphStore {
    let mut store = GraphStore::open_in_memory().unwrap();
    let index = support::python_fixture_index_from(file);
    let sources = support::python_fixture_sources();
    ingest(&mut store, &py_ws(), Some(WS_ROOT), &index, &sources).unwrap();
    store
}

fn py_module_id(path: &[&str]) -> CanonicalId {
    let segments: Vec<_> = path.iter().map(|name| (*name, SegmentKind::Module)).collect();
    py_id(&segments)
}

/// The one-based lines of `document` holding a reference to `id`, in order.
fn reference_lines_in(store: &GraphStore, id: &CanonicalId, document: &str) -> Vec<u32> {
    let mut lines: Vec<u32> = store
        .references_of(id)
        .unwrap()
        .iter()
        .filter(|row| row.document_path == document)
        .map(|row| row.line_column.expect("a located reference").start.line)
        .collect();
    lines.sort();
    lines
}

/// The identities the `importers` relation reports for `subject`, through the query layer.
fn py_importers_of(store: &GraphStore, subject: &CanonicalId) -> Vec<CanonicalId> {
    use silent_cartographer::query::output::Outcome;
    use silent_cartographer::query::{QueryEngine, TraceItem, TraceRelation};

    let sources = support::python_fixture_sources();
    let engine = QueryEngine::new(store, support::provenance(), content_hash(&sources), None);
    let answer = engine
        .trace(subject.as_str(), TraceRelation::Importers, None, None)
        .unwrap();
    let Outcome::Found { results } = answer.outcome else {
        panic!("expected importers of {subject}, got {:?}", answer.outcome);
    };
    results
        .iter()
        .map(|item| match item {
            TraceItem::Symbol { symbol, .. } => symbol.canonical_id.clone(),
            other => panic!("expected a symbol row, got {other:?}"),
        })
        .collect()
}

// _(Python import from the same package)_ — `from .shapes import Widget` in `pkg/relative.py` is a
// reference to `pkg.shapes`, and `pkg.relative` is one of its importers.
#[test]
fn python_same_package_relative_import_references_the_sibling_module() {
    for file in PYTHON_FIXTURE_INDEXES {
        let store = ingest_python_fixture_from(file);
        let shapes = py_shapes_module_id();
        assert!(
            reference_lines_in(&store, &shapes, "pkg/relative.py").contains(&1),
            "{file}: the `.shapes` import is a reference to pkg.shapes"
        );
        let importers = py_importers_of(&store, &shapes);
        assert!(
            importers.contains(&py_module_id(&["pkg", "relative"])),
            "{file}: pkg.relative imports pkg.shapes: {importers:?}"
        );
    }
}

// _(Python import from a parent package)_ — `from ..shapes import Widget` in `pkg/sub/deep.py` is a
// reference to `pkg.shapes`.
#[test]
fn python_parent_package_relative_import_references_the_parent_sibling() {
    for file in PYTHON_FIXTURE_INDEXES {
        let store = ingest_python_fixture_from(file);
        assert_eq!(
            reference_lines_in(&store, &py_shapes_module_id(), "pkg/sub/deep.py"),
            vec![1],
            "{file}"
        );
    }
}

// _(Python name bound by a relative import)_ — `from . import shapes` and the later `shapes.Widget()`
// are both references to `pkg.shapes`.
#[test]
fn python_name_bound_by_relative_import_references_its_module() {
    for file in PYTHON_FIXTURE_INDEXES {
        let store = ingest_python_fixture_from(file);
        let lines = reference_lines_in(&store, &py_shapes_module_id(), "pkg/relative.py");
        assert!(
            lines.contains(&2) && lines.contains(&7),
            "{file}: the import (line 2) and the use (line 7) reference pkg.shapes: {lines:?}"
        );
    }
}

// _(Same relative name in two packages)_ — `from .app import run` refers to the `app` module of the
// importing module's own package.
#[test]
fn python_same_relative_name_in_two_packages_resolves_per_package() {
    for file in PYTHON_FIXTURE_INDEXES {
        let store = ingest_python_fixture_from(file);
        let own = |package: &[&str], document: &str| {
            let mut path = package.to_vec();
            path.push("app");
            reference_lines_in(&store, &py_module_id(&path), document)
        };
        assert_eq!(own(&["pkg"], "pkg/relative.py"), vec![3], "{file}");
        assert_eq!(own(&["pkg", "sub"], "pkg/sub/deep.py"), vec![2], "{file}");
        assert_eq!(own(&["pkg"], "pkg/sub/deep.py"), Vec::<u32>::new(), "{file}");
        assert_eq!(own(&["pkg", "sub"], "pkg/relative.py"), Vec::<u32>::new(), "{file}");
    }
}

// _(Scenario: Python function tiers carry the docstring)_ — a built Python function with a docstring
// persists a signature tier that is its header through the header-ending `:`, and an interface tier
// that additionally carries the docstring.
#[test]
fn python_build_persists_docstring_bearing_function_tiers() {
    let source = "def greet(name):\n    \"\"\"Greets somebody.\"\"\"\n    return f\"hi {name}\"\n";
    let name_pos = source.find("greet").unwrap();
    let (line, col) = line_col(source, name_pos);
    let greet = one_occ_symbol(
        "pkg",
        &[("m", SegmentKind::Module), ("greet", SegmentKind::Term)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        "m.py",
        SourceRange::new(line, col, line, col + 5),
        OccurrenceRole::Definition,
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let index = py_synthetic_index(vec![greet]);
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new(
            "pkg",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("greet", SegmentKind::Term),
            ],
        ),
    );
    let row = store.symbol(&id).unwrap().expect("greet persisted");
    assert_eq!(
        row.signature_text.as_deref(),
        Some("def greet(name):"),
        "the signature is the header through the header-ending colon: {row:?}"
    );
    assert_eq!(
        row.interface_text.as_deref(),
        Some("def greet(name):\n    \"\"\"Greets somebody.\"\"\""),
        "the interface carries the header together with the docstring: {row:?}"
    );
}

/// A synthetic Python-language index: one symbol, `provenance.analyzer_name` set to the Python
/// adapter's name so `ingest` selects `Language::Python` for the join.
fn py_synthetic_index(symbols: Vec<ExtractedSymbol>) -> ExtractedIndex {
    ExtractedIndex {
        provenance: AnalyzerProvenance {
            analyzer_name: PythonIndexer::ScipPython.analyzer_name().to_string(),
            analyzer_version: "0".to_string(),
        },
        documents: vec![SourceDocument {
            path: "m.py".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols,
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    }
}

fn py_occ(document_path: &str, line: u32, start: u32, end: u32, role: OccurrenceRole) -> ExtractedOccurrence {
    ExtractedOccurrence {
        document_path: document_path.to_string(),
        range: SourceRange::new(line, start, line, end),
        role,
    }
}

// _(Scenario: Nested module accepted at trailing component-runs only — bare-terminal instance)_ —
// in one build, a reference occurrence of a two-component module (`pkg.shapes`) at a token spelling
// the bare terminal component (`shapes`) aligns under the module-name rule while an occurrence of
// the same module at a leading-component token (`pkg`) is refused. The full-dotted-path acceptance
// and the standalone prefix refusal are pinned by `python_module_dotted_path_aligns_under_module_name_rule`
// and `python_module_prefix_token_stays_refused`.
#[test]
fn nested_module_bare_terminal_aligns_and_prefix_refused() {
    let source = "shapes\npkg\n";
    let module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("pkg", SegmentKind::Module),
                DescriptorSegment::new("shapes", SegmentKind::Module),
            ],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            // "shapes" at line 0, cols 0..6 — the terminal component.
            py_occ("m.py", 0, 0, 6, OccurrenceRole::Reference),
            // "pkg" at line 1, cols 0..3 — a non-terminal component.
            py_occ("m.py", 1, 0, 3, OccurrenceRole::Reference),
        ],
    };
    let index = py_synthetic_index(vec![module]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::ModuleName),
        1,
        "exactly the terminal-component token aligns"
    );
    assert_eq!(acc.text_mismatch, 1, "the non-terminal-component token is refused");
}

// _(Scenario: Module-kind symbol that is not module-only is outside the module-name rule)_ — the
// module-name rule reconciles only the module-only descriptor shape; any other
// descriptor shape refuses rather than reading a component from the wrong segment.
#[test]
fn module_kind_that_is_not_module_only_is_outside_module_name_rule() {
    let source = "pkg\n";
    let module = ExtractedSymbol {
        // A module segment followed by a type segment: were the rule to read the module segments
        // without checking that every segment is one, the `pkg` token would misalign here.
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("pkg", SegmentKind::Module),
                DescriptorSegment::new("shapes", SegmentKind::Type),
            ],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        // "pkg" at line 0, cols 0..3 — spells neither "shapes" (the default rule's expectation)
        // nor any admissible module-name component (the descriptor is not module-only).
        occurrences: vec![py_occ("m.py", 0, 0, 3, OccurrenceRole::Reference)],
    };
    let index = py_synthetic_index(vec![module]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::ModuleName),
        0,
        "the module-name rule refuses a descriptor that is not module-only"
    );
    assert_eq!(acc.aligned_total(), 0, "no rule accepts the occurrence");
    assert_eq!(acc.text_mismatch, 1, "the occurrence is refused");
}

// _(Scenario: Non-module occurrence is outside the module-name rule)_ — a class-kind occurrence at a
// non-matching token is refused, not rescued by the module-name rule (which is gated on module kind).
#[test]
fn non_module_occurrence_is_outside_module_name_rule() {
    let source = "shapes\n";
    let class_symbol = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![DescriptorSegment::new("Widget", SegmentKind::Type)],
        )),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        // Points at "shapes", which spells neither "Widget" (the default rule) nor any module-name
        // component (the symbol is not module-kind).
        occurrences: vec![py_occ("m.py", 0, 0, 6, OccurrenceRole::Reference)],
    };
    let index = py_synthetic_index(vec![class_symbol]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::ModuleName),
        0,
        "the module-name rule never fires for a non-module symbol"
    );
    assert_eq!(acc.aligned_total(), 0, "no rule accepts the mismatched token");
    assert_eq!(acc.text_mismatch, 1, "the occurrence is refused");
}

// _(Kind-scoped rules are language-gated)_ — the four Rust rules never evaluate for a Python
// document. The pinned leak: a zero-width Python module marker on an EMPTY document vacuously spans
// the whole (empty) document, which the un-gated module-span rule accepted. Gated, the marker
// aligns under Python's own module-marker rule — never the Rust module-span rule — so the
// provenance pins which language's rule family produced the acceptance.
#[test]
fn rust_kind_scoped_rules_do_not_fire_for_python() {
    let source = "";
    let module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![DescriptorSegment::new("pkg", SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        // scip-python's zero-width definition marker at the origin of an empty __init__.py.
        occurrences: vec![py_occ("pkg/__init__.py", 0, 0, 0, OccurrenceRole::Definition)],
    };
    let mut index = py_synthetic_index(vec![module]);
    index.documents[0].path = "pkg/__init__.py".to_string();
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("pkg/__init__.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::ModuleSpan),
        0,
        "the Rust module-span rule never accepts a Python occurrence"
    );
    assert_eq!(
        acc.accepted(AlignmentRule::ModuleMarker),
        1,
        "the marker aligns under Python's own module-marker rule"
    );
    assert_eq!(acc.aligned_total(), 1, "exactly the module-marker acceptance");
}

// _(Scenario: Relative-import module reference accepted)_ — a module occurrence whose span covers a
// relative-import token (leading dots plus a trailing component-run, `.shapes` for module
// `pkg.shapes`) aligns under the module-name rule.
#[test]
fn python_module_relative_import_aligns_under_module_name_rule() {
    let source = "from .shapes import Widget\n";
    let module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("pkg", SegmentKind::Module),
                DescriptorSegment::new("shapes", SegmentKind::Module),
            ],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        // The `.shapes` token: bytes 5..12 on line 0 (the dot plus the identifier — no single
        // identifier node contains this span, so the raw-span-text gate carries it).
        occurrences: vec![py_occ("m.py", 0, 5, 12, OccurrenceRole::Reference)],
    };
    let index = py_synthetic_index(vec![module]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::ModuleName),
        1,
        "the relative-import token aligns under the module-name rule"
    );
    assert_eq!(acc.text_mismatch, 0, "nothing refused");
}

// _(Scenario: Nested module accepted at trailing component-runs only — full-dotted-path half)_ —
// the fixture's `from pkg.shapes import Widget` line carries a module occurrence spanning the full
// dotted path `pkg.shapes`; it aligns under the module-name rule.
#[test]
fn python_module_dotted_path_aligns_under_module_name_rule() {
    for_each_python_fixture(|store| {
        let occs = store.occurrences_of(&py_shapes_module_id()).unwrap();
        let dotted = occs
            .iter()
            .find(|o| o.document_path == "pkg/consumer.py" && o.span == (5, 15))
            .unwrap_or_else(|| panic!("the full-dotted-path import occurrence aligns: {occs:?}"));
        assert_eq!(dotted.role, "reference");
        assert_eq!(
            dotted.rule, "module_name",
            "the dotted-path acceptance carries the module-name rule: {dotted:?}"
        );
    });
}

// _(Scenario: Nested module accepted at trailing component-runs only — refusal half)_ — a token
// spelling only a leading component of the module's dotted name (`pkg` for module `pkg.shapes`)
// breaks the trailing-run condition and is refused.
#[test]
fn python_module_prefix_token_stays_refused() {
    let source = "pkg\n";
    let module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("pkg", SegmentKind::Module),
                DescriptorSegment::new("shapes", SegmentKind::Module),
            ],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        // "pkg" at line 0, cols 0..3 — a leading component, not a trailing run.
        occurrences: vec![py_occ("m.py", 0, 0, 3, OccurrenceRole::Reference)],
    };
    let index = py_synthetic_index(vec![module]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::ModuleName),
        0,
        "a leading-component token is not evidence for the module"
    );
    assert_eq!(acc.aligned_total(), 0, "no rule accepts the prefix token");
    assert_eq!(acc.text_mismatch, 1, "the occurrence is refused");
}

// _(Scenario: Module reference accepted through its enclosing dotted construct)_ — an occurrence of
// module `pkg.sub` whose span covers only the leading `pkg` token inside the dotted expression
// `pkg.sub` aligns under the module-name rule (the enclosing construct's text is the evidence the
// span quirk hid); the same prefix token standing alone, with no enclosing dotted construct
// spelling the module, stays refused.
#[test]
fn module_reference_accepted_through_enclosing_dotted_construct() {
    let source = "pkg.sub\npkg\n";
    let module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("pkg", SegmentKind::Module),
                DescriptorSegment::new("sub", SegmentKind::Module),
            ],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            // The `pkg` token inside `pkg.sub` — line 0, cols 0..3.
            py_occ("m.py", 0, 0, 3, OccurrenceRole::Reference),
            // A bare `pkg` token with no enclosing dotted construct — line 1, cols 0..3.
            py_occ("m.py", 1, 0, 3, OccurrenceRole::Reference),
        ],
    };
    let index = py_synthetic_index(vec![module]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::ModuleName),
        1,
        "the prefix token inside the dotted construct aligns under the module-name rule"
    );
    assert_eq!(
        acc.text_mismatch, 1,
        "the bare prefix token with no enclosing dotted construct stays refused"
    );
}

/// The canonical identity of the bare-namespace module symbol a `__name__` token's occurrence
/// resolves to in the committed fixture (a single Module-kind segment, no `__init__` terminal).
fn py_consumer_namespace_id() -> CanonicalId {
    py_id(&[("pkg", SegmentKind::Module), ("consumer", SegmentKind::Module)])
}

// _(Scenario: Module self-name token accepted for its own module)_ — the fixture's
// `MODULE_NAME = __name__` line carries an occurrence resolving to `pkg.consumer` (the containing
// document's own module) at the `__name__` token; it aligns under the self-name rule with that rule
// as provenance. Only the scip-python index carries that occurrence: the ty-scip index emits none at
// `__name__`, so there is nothing for the rule to accept there.
#[test]
fn self_name_token_accepted_for_own_module() {
    let store = ingest_python_fixture_from("index.scip");
    let occs = store.occurrences_of(&py_consumer_namespace_id()).unwrap();
    let self_name = occs
        .iter()
        .find(|o| o.document_path == "pkg/consumer.py" && o.role == "reference")
        .unwrap_or_else(|| panic!("the __name__ occurrence aligns: {occs:?}"));
    assert_eq!(
        self_name.rule, "self_name",
        "the acceptance carries the self-name rule as provenance: {self_name:?}"
    );
}

// _(Scenario: Self-name token for a foreign module stays refused)_ — a `__name__` token whose
// occurrence resolves to a module other than the containing document's own module fails the
// identity equality and stays refused; the equality is the whole guard.
#[test]
fn self_name_token_for_foreign_module_stays_refused() {
    let source = "MODULE_NAME = __name__\n";
    // The document's own module, per the zero-width origin marker: `pkg.m`.
    let own_module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("pkg", SegmentKind::Module),
                DescriptorSegment::new("m", SegmentKind::Module),
            ],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", 0, 0, 0, OccurrenceRole::Definition)],
    };
    // A foreign module, in the bare-namespace shape `__name__` occurrences carry.
    let foreign_module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("pkg", SegmentKind::Module),
                DescriptorSegment::new("other", SegmentKind::Module),
            ],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::External,
        // The `__name__` token — line 0, cols 14..22 — resolving to the foreign module.
        occurrences: vec![py_occ("m.py", 0, 14, 22, OccurrenceRole::Reference)],
    };
    let index = py_synthetic_index(vec![own_module, foreign_module]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::SelfName),
        0,
        "a foreign module's __name__ occurrence fails the own-module equality"
    );
    assert_eq!(acc.text_mismatch, 1, "the foreign occurrence is refused");
    assert_eq!(
        acc.accepted(AlignmentRule::ModuleMarker),
        1,
        "only the document's own marker aligns (under the marker rule)"
    );
}

/// A module symbol in ty-scip's descriptor shape: one Module-kind segment per dotted component and
/// no `__init__` terminal.
fn ty_scip_module(components: &[&str], class: SymbolClass, occurrences: Vec<ExtractedOccurrence>) -> ExtractedSymbol {
    ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            components
                .iter()
                .map(|c| DescriptorSegment::new(*c, SegmentKind::Module))
                .collect(),
        )),
        kind: SymbolKind::Module,
        class,
        occurrences,
    }
}

// _(Scenario: Module reference accepted under the module-name rule, namespace-segment shape)_ — a
// module whose descriptor is a run of namespace segments (`pkg`, `shapes`) accepts the terminal
// component, the full dotted name, and a relative-import token, and refuses a leading component.
#[test]
fn module_name_rule_reads_the_namespace_segment_shape() {
    let source = "shapes\npkg.shapes\nfrom .shapes import W\npkg\n";
    let module = ty_scip_module(
        &["pkg", "shapes"],
        SymbolClass::InWorkspace,
        vec![
            // The terminal component `shapes` — line 0, cols 0..6.
            py_occ("m.py", 0, 0, 6, OccurrenceRole::Reference),
            // The full dotted name `pkg.shapes` — line 1, cols 0..10.
            py_occ("m.py", 1, 0, 10, OccurrenceRole::Reference),
            // The relative-import token `.shapes` — line 2, cols 5..12.
            py_occ("m.py", 2, 5, 12, OccurrenceRole::Reference),
            // A leading component `pkg` standing alone — line 3, cols 0..3.
            py_occ("m.py", 3, 0, 3, OccurrenceRole::Reference),
        ],
    );
    let index = py_synthetic_index(vec![module]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(acc.aligned_total(), 3, "terminal, dotted, and relative tokens align");
    assert_eq!(acc.text_mismatch, 1, "the leading-component token is refused");
}

// _(Scenario: Module self-name token accepted for its own module, namespace-segment shape)_ — the
// document's own module and the module a `__name__` token resolves to share the namespace-segment
// shape; the token is accepted for the own module and refused for another.
#[test]
fn self_name_rule_reads_the_namespace_segment_shape() {
    let source = "MODULE_NAME = __name__\nOTHER = __name__\n";
    let own = ty_scip_module(
        &["pkg", "m"],
        SymbolClass::InWorkspace,
        vec![
            py_occ("m.py", 0, 0, 0, OccurrenceRole::Definition),
            py_occ("m.py", 0, 14, 22, OccurrenceRole::Reference),
        ],
    );
    let foreign = ty_scip_module(
        &["pkg", "other"],
        SymbolClass::External,
        vec![py_occ("m.py", 1, 8, 16, OccurrenceRole::Reference)],
    );
    let index = py_synthetic_index(vec![own, foreign]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::SelfName),
        1,
        "the own module's __name__ token aligns"
    );
    assert_eq!(acc.text_mismatch, 1, "the foreign module's __name__ token is refused");
}

// _(Scenario: Module origin marker accepted as its definition)_ — the committed fixture's
// zero-width document-origin markers (one per module) align under the module-marker rule as each
// module's definition attribution; and no `contains` edge is fabricated from those empty spans (a
// document whose first byte sits inside a declaration must not make that declaration "contain" the
// module — pkg/shapes.py opens with `class Base:` at byte 0).
#[test]
fn module_origin_marker_accepted_as_definition() {
    for_each_python_fixture(|store| {
        for module_id in [py_consumer_module_id(), py_shapes_module_id()] {
            let occs = store.occurrences_of(&module_id).unwrap();
            let marker = occs
                .iter()
                .find(|o| o.role == "definition")
                .unwrap_or_else(|| panic!("the origin marker aligns as the module's definition: {occs:?}"));
            assert_eq!(
                marker.rule, "module_marker",
                "the acceptance carries the module-marker rule: {marker:?}"
            );
            assert_eq!(marker.span, (0, 0), "the marker is the empty span at the origin");
        }

        // Empty spans fabricate no enclosure: no declaration "contains" a module.
        let contains = store.edges(EdgeKind::Contains).unwrap();
        for module_id in [py_consumer_module_id(), py_shapes_module_id()] {
            assert!(
                !contains.iter().any(|(_, dst)| *dst == module_id),
                "no contains edge is fabricated into a module from its empty marker span: {contains:?}"
            );
        }
    });
}

// _(Scenario: Zero-width occurrence of a non-module stays refused)_ — the module-marker rule is
// gated on module kind: a class symbol carrying an empty-span origin occurrence is refused.
#[test]
fn zero_width_non_module_stays_refused() {
    let source = "class Widget:\n    pass\n";
    let class_symbol = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("Widget", SegmentKind::Type),
            ],
        )),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        // A zero-width definition occurrence at the document origin — the marker shape on a
        // non-module symbol.
        occurrences: vec![py_occ("m.py", 0, 0, 0, OccurrenceRole::Definition)],
    };
    let index = py_synthetic_index(vec![class_symbol]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::ModuleMarker),
        0,
        "the module-marker rule never accepts a non-module symbol"
    );
    assert_eq!(acc.aligned_total(), 0, "no rule accepts the zero-width occurrence");
    assert_eq!(
        acc.text_mismatch + acc.semantic_only,
        1,
        "the occurrence is refused with a typed outcome"
    );
}

// _(Marker-rule ripple: module definition location)_ — an aligned module marker gives the module a
// definition location: the symbol row reads back with its document at offset 0, spanning the whole
// document (not the marker's own empty span — persistence widens a module's aligned zero-width
// marker to the whole document, so `get` on a module answers with real body content rather than
// typed absence or an empty span).
#[test]
fn module_definition_location_is_document_origin() {
    for_each_python_fixture(|store| {
        let sources: std::collections::HashMap<String, String> =
            support::python_fixture_sources().into_iter().collect();
        let row = store
            .symbol(&py_consumer_module_id())
            .unwrap()
            .expect("the consumer module symbol is persisted");
        assert_eq!(
            row.document_path.as_deref(),
            Some("pkg/consumer.py"),
            "the module's definition names its document: {row:?}"
        );
        let source = &sources["pkg/consumer.py"];
        assert_eq!(
            row.span,
            Some((0, source.len())),
            "the module's definition location spans the whole document: {row:?}"
        );
        assert_eq!(
            row.span_text.as_deref(),
            Some(source.as_str()),
            "the module's persisted body is the document byte-for-byte: {row:?}"
        );
        // The signature tier is the module's qualified name: its canonical identity with the leading
        // workspace segment stripped.
        let id = py_consumer_module_id();
        let expected_qualified = id.as_str().split_once("::").map(|(_, rest)| rest).unwrap();
        assert_eq!(
            row.signature_text.as_deref(),
            Some(expected_qualified),
            "the module's signature tier is its qualified name: {row:?}"
        );
    });
}

// _(Scenario: Python module interface carries its module docstring)_ — a Python module whose zero-
// width origin marker aligns as its definition persists a whole-document body, its qualified name as
// its signature, and its signature followed by its module docstring as its interface (the committed
// fixture's modules carry no docstring, so the docstring-present path is exercised here on a
// synthetic module).
#[test]
fn python_module_marker_persists_whole_document_and_docstring() {
    let source = "\"\"\"Module docs.\"\"\"\n\ndef helper():\n    pass\n";
    let module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![DescriptorSegment::new("m", SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", 0, 0, 0, OccurrenceRole::Definition)],
    };
    let index = py_synthetic_index(vec![module]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let id = silent_cartographer::identity::project_one(
        &ws(),
        &Descriptor::new("synthetic", vec![DescriptorSegment::new("m", SegmentKind::Module)]),
    );
    let row = store.symbol(&id).unwrap().expect("module symbol persisted");
    assert_eq!(
        row.span,
        Some((0, source.len())),
        "the module span widens the marker to the whole document: {row:?}"
    );
    assert_eq!(
        row.span_text.as_deref(),
        Some(source),
        "the module body is the document byte-for-byte: {row:?}"
    );
    let expected_qualified = id.as_str().split_once("::").map(|(_, rest)| rest).unwrap();
    assert_eq!(
        row.signature_text.as_deref(),
        Some(expected_qualified),
        "the module's signature tier is its qualified name: {row:?}"
    );
    assert_eq!(
        row.interface_text,
        Some(format!("{expected_qualified}\n\"\"\"Module docs.\"\"\"")),
        "the module's interface tier is its signature followed by its module docstring: {row:?}"
    );
}

// _(Scenario: Binding-site occurrence accepted at its binding's target token)_ — scip-python emits
// the occurrence at `from pkg.shapes import Widget as W` with a span covering the whole
// `Widget as W` binding text; the join re-evaluates it at the binding's target token, where it
// aligns under the default rule (the token spells `Widget`).
#[test]
fn binding_site_occurrence_accepted_at_target_token() {
    for_each_python_fixture(|store| {
        let consumer_source = support::python_fixture_sources()
            .into_iter()
            .find(|(path, _)| path == "pkg/consumer.py")
            .expect("consumer.py in the fixture sources")
            .1;
        let binding_start = consumer_source
            .find("Widget as W")
            .expect("the aliased import is in the fixture");
        let target_span = (binding_start, binding_start + "Widget".len());

        let occs = store.occurrences_of(&py_widget_id()).unwrap();
        let narrowed = occs
            .iter()
            .find(|o| o.document_path == "pkg/consumer.py" && o.span == target_span)
            .unwrap_or_else(|| panic!("the binding-site occurrence aligns at the target token: {occs:?}"));
        assert_eq!(narrowed.role, "reference");
        assert_eq!(
            narrowed.rule, "exact",
            "the narrowed evidence satisfies the default rule, which is the provenance: {narrowed:?}"
        );
    });
}

// _(Scenario: Binding-site occurrence with a foreign target stays refused)_ — an occurrence
// spanning a whole alias binding whose target token spells a different symbol's name fails the
// narrowed re-evaluation and stays refused.
#[test]
fn binding_site_with_foreign_target_stays_refused() {
    let source = "from m import n as c\n";
    let other = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("Other", SegmentKind::Type),
            ],
        )),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        // The whole binding text `n as c` — line 0, cols 14..20 — whose target token `n` does not
        // spell `Other`.
        occurrences: vec![py_occ("m.py", 0, 14, 20, OccurrenceRole::Reference)],
    };
    let index = py_synthetic_index(vec![other]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.aligned_total(),
        0,
        "the narrowed target token is not this symbol's evidence"
    );
    assert_eq!(acc.text_mismatch, 1, "the binding-site occurrence is refused");
}

// _(Scenario: Alias token accepted under its document's binding)_ — the fixture's `W()` use site
// resolves straight through to `Widget`'s symbol; the token spells the alias the document declares
// for that symbol (`from pkg.shapes import Widget as W`), whose binding site verified in the first
// pass, so the occurrence aligns under the import-alias rule with that rule as provenance.
#[test]
fn alias_token_accepted_under_document_binding() {
    for_each_python_fixture(|store| {
        let consumer_source = support::python_fixture_sources()
            .into_iter()
            .find(|(path, _)| path == "pkg/consumer.py")
            .expect("consumer.py in the fixture sources")
            .1;
        let w_use = consumer_source
            .find("= W()")
            .expect("the aliased use is in the fixture")
            + 2;

        let occs = store.occurrences_of(&py_widget_id()).unwrap();
        let alias_use = occs
            .iter()
            .find(|o| o.document_path == "pkg/consumer.py" && o.span == (w_use, w_use + 1))
            .unwrap_or_else(|| panic!("the W-use occurrence aligns: {occs:?}"));
        assert_eq!(alias_use.role, "reference");
        assert_eq!(
            alias_use.rule, "import_alias",
            "the acceptance carries the import-alias rule as provenance: {alias_use:?}"
        );
    });
}

// _(Scenario: Alias bound to a different symbol stays refused)_ — a token spelling a declared alias
// whose occurrence resolves to a symbol other than the one the binding's target token aligned to
// fails the identity verification and stays refused.
#[test]
fn alias_bound_to_different_symbol_stays_refused() {
    let source = "from m import n as c\nc\n";
    // The binding's target symbol: aligned at the `n` token in the first pass.
    let n_symbol = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("n", SegmentKind::Term),
            ],
        )),
        kind: SymbolKind::Constant,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", 0, 14, 15, OccurrenceRole::Reference)],
    };
    // A different symbol whose occurrence sits at the `c` use token.
    let other_symbol = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("x", SegmentKind::Term),
            ],
        )),
        kind: SymbolKind::Constant,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", 1, 0, 1, OccurrenceRole::Reference)],
    };
    let index = py_synthetic_index(vec![n_symbol, other_symbol]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::ImportAlias),
        0,
        "the alias binds a different symbol, so the verification fails"
    );
    assert_eq!(acc.text_mismatch, 1, "the alias-token occurrence stays refused");
}

// _(Scenario: Alias binding outside the containing document is not evidence)_ — a refused token in
// one document never aligns through an alias binding declared in another document.
#[test]
fn alias_binding_outside_document_is_not_evidence() {
    // The binding (and its verified target) live in a.py; the refused `c` token sits in b.py.
    let a_source = "from m import n as c\n";
    let b_source = "c\n";
    let n_symbol = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("n", SegmentKind::Term),
            ],
        )),
        kind: SymbolKind::Constant,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            // Aligned at a.py's binding target token `n`.
            py_occ("a.py", 0, 14, 15, OccurrenceRole::Reference),
            // The `c` token in b.py — a document declaring no binding.
            py_occ("b.py", 0, 0, 1, OccurrenceRole::Reference),
        ],
    };
    let index = ExtractedIndex {
        provenance: AnalyzerProvenance {
            analyzer_name: PythonIndexer::ScipPython.analyzer_name().to_string(),
            analyzer_version: "0".to_string(),
        },
        documents: vec![
            SourceDocument {
                path: "a.py".to_string(),
                encoding: PositionEncoding::Utf8,
            },
            SourceDocument {
                path: "b.py".to_string(),
                encoding: PositionEncoding::Utf8,
            },
        ],
        symbols: vec![n_symbol],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![
        ("a.py".to_string(), a_source.to_string()),
        ("b.py".to_string(), b_source.to_string()),
    ];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::ImportAlias),
        0,
        "a binding in another document is not evidence"
    );
    assert_eq!(acc.text_mismatch, 1, "the foreign-document alias token stays refused");
}

// _(Design risk pin: alias-of-alias stays refused)_ — a binding whose own target token only aligns
// via the alias pass contributes nothing: the verification reads first-pass alignments only, so
// both the intermediate alias token and the chained alias token stay refused.
#[test]
fn alias_of_alias_stays_refused() {
    let source = "from m import n as c\nfrom p import c as d\nd\n";
    // Nothing aligns at the first binding's target token (`n` carries no occurrence at all), so the
    // `c` token could at best have aligned through the alias pass itself — which never feeds the
    // verification of the second binding.
    let n_symbol = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("n", SegmentKind::Term),
            ],
        )),
        kind: SymbolKind::Constant,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            // The second binding's target token `c` — line 1, cols 14..15.
            py_occ("m.py", 1, 14, 15, OccurrenceRole::Reference),
            // The chained alias use `d` — line 2, cols 0..1.
            py_occ("m.py", 2, 0, 1, OccurrenceRole::Reference),
        ],
    };
    let index = py_synthetic_index(vec![n_symbol]);
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.py".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::ImportAlias),
        0,
        "an unverified binding chain contributes nothing"
    );
    assert_eq!(acc.aligned_total(), 0, "no rule accepts either occurrence");
    assert_eq!(acc.text_mismatch, 2, "both occurrences stay refused");
}

// _(Import-alias rule, Rust leg)_ — the pass is language-neutral once bindings exist: a `c` token
// whose occurrence resolves to `b`'s symbol aligns through the document's `use a::b as c;` binding,
// verified by the first-pass aligned occurrence at the binding's target token. Conservation holds:
// the acceptance leaves the refusal buckets.
#[test]
fn rust_use_alias_accepted_under_document_binding() {
    let source = "use a::b as c;\nfn f() { c(); }\n";
    let b_symbol = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "a",
            vec![DescriptorSegment::new("b", SegmentKind::Method)],
        )),
        kind: SymbolKind::Function,
        class: SymbolClass::External,
        occurrences: vec![
            // The binding target token `b` — line 0, cols 7..8 — aligns exact in the first pass.
            ExtractedOccurrence {
                document_path: "m.rs".to_string(),
                range: SourceRange::new(0, 7, 0, 8),
                role: OccurrenceRole::Reference,
            },
            // The alias use `c` — line 1, cols 9..10 — refused in the first pass.
            ExtractedOccurrence {
                document_path: "m.rs".to_string(),
                range: SourceRange::new(1, 9, 1, 10),
                role: OccurrenceRole::Reference,
            },
        ],
    };
    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "m.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![b_symbol],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("m.rs".to_string(), source.to_string())];
    let acc = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    assert_eq!(
        acc.accepted(AlignmentRule::Exact),
        1,
        "the binding target token aligns exact"
    );
    assert_eq!(
        acc.accepted(AlignmentRule::ImportAlias),
        1,
        "the alias use aligns under the import-alias rule"
    );
    assert_eq!(
        acc.text_mismatch, 0,
        "the acceptance left the refusal bucket (conservation)"
    );
    assert_eq!(
        acc.total_semantic(),
        2,
        "acceptances plus refusals still sum to the occurrences"
    );

    let id = id_of_pkg("a", &[("b", SegmentKind::Method)]);
    let occs = store.occurrences_of(&id).unwrap();
    assert!(
        occs.iter().any(|o| o.rule == "import_alias" && o.role == "reference"),
        "the persisted attribution carries the import-alias provenance: {occs:?}"
    );
}

/// An index over several documents, for classification fixtures spanning more than one file.
fn docs_index(paths: &[&str], symbols: Vec<ExtractedSymbol>) -> ExtractedIndex {
    ExtractedIndex {
        provenance: support::provenance(),
        documents: paths
            .iter()
            .map(|p| SourceDocument {
                path: p.to_string(),
                encoding: PositionEncoding::Utf8,
            })
            .collect(),
        symbols,
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    }
}

/// A function symbol defined at the `occurrence`-th appearance of `token` in `source` under `doc`.
fn fn_def_at(package: &str, name: &str, doc: &str, source: &str, token: &str, occurrence: usize) -> ExtractedSymbol {
    let pos = source
        .match_indices(token)
        .nth(occurrence - 1)
        .expect("token present")
        .0;
    sym_multi(
        package,
        &[(name, SegmentKind::Method)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        doc,
        &[(pos, token.len(), OccurrenceRole::Definition)],
        source,
    )
}

/// The persisted `test_rule` of a symbol, by package and segments.
fn rule_of(store: &GraphStore, package: &str, segments: &[(&str, SegmentKind)]) -> Option<String> {
    store
        .symbol(&id_of_pkg(package, segments))
        .unwrap()
        .expect("symbol persisted")
        .test_rule
}

// _(Per-symbol test classification — test-attribute rule)_ — a plain `#[test]` function and a
// composed `#[tokio::test]`-shaped attribute are both classified with test-attribute provenance,
// while a production function with no signal stays non-test.
#[test]
fn test_attribute_classifies_plain_and_composed_forms() {
    let source = "\
#[test]
fn plain_case() {}

#[tokio::test]
async fn composed_case() {}

fn production() {}
";
    let symbols = vec![
        fn_def_at("c", "plain_case", "src/lib.rs", source, "plain_case", 1),
        fn_def_at("c", "composed_case", "src/lib.rs", source, "composed_case", 1),
        fn_def_at("c", "production", "src/lib.rs", source, "production", 1),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("src/lib.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("src/lib.rs", symbols),
        &src,
    )
    .unwrap();

    assert_eq!(
        rule_of(&store, "c", &[("plain_case", SegmentKind::Method)]).as_deref(),
        Some("test_attribute")
    );
    assert_eq!(
        rule_of(&store, "c", &[("composed_case", SegmentKind::Method)]).as_deref(),
        Some("test_attribute")
    );
    assert_eq!(rule_of(&store, "c", &[("production", SegmentKind::Method)]), None);
}

// _(Per-symbol test classification — test-configuration rule, transitive)_ — a helper without a test
// attribute inside a `#[cfg(test)]` module classifies under the test-configuration rule, including
// one nested more than one level deep.
#[test]
fn cfg_test_module_classifies_transitively() {
    let source = "\
#[cfg(test)]
mod tests {
    fn helper() {}
    mod inner {
        fn deep_helper() {}
    }
}

fn production() {}
";
    let tests_pos = source.find("tests {").unwrap();
    let inner_pos = source.find("inner").unwrap();
    let symbols = vec![
        sym_multi(
            "c",
            &[("tests", SegmentKind::Module)],
            SymbolKind::Module,
            SymbolClass::InWorkspace,
            "src/lib.rs",
            &[(tests_pos, 5, OccurrenceRole::Definition)],
            source,
        ),
        sym_multi(
            "c",
            &[("tests", SegmentKind::Module), ("inner", SegmentKind::Module)],
            SymbolKind::Module,
            SymbolClass::InWorkspace,
            "src/lib.rs",
            &[(inner_pos, 5, OccurrenceRole::Definition)],
            source,
        ),
        fn_def_at("c", "helper", "src/lib.rs", source, "helper", 1),
        fn_def_at("c", "deep_helper", "src/lib.rs", source, "deep_helper", 1),
        fn_def_at("c", "production", "src/lib.rs", source, "production", 1),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("src/lib.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("src/lib.rs", symbols),
        &src,
    )
    .unwrap();

    assert_eq!(
        rule_of(&store, "c", &[("helper", SegmentKind::Method)]).as_deref(),
        Some("test_configuration"),
        "a direct child helper is test-configured"
    );
    assert_eq!(
        rule_of(&store, "c", &[("deep_helper", SegmentKind::Method)]).as_deref(),
        Some("test_configuration"),
        "a helper nested more than one level deep is test-configured"
    );
    assert_eq!(
        rule_of(&store, "c", &[("tests", SegmentKind::Module)]).as_deref(),
        Some("test_configuration"),
        "the gated module classifies itself"
    );
    assert_eq!(rule_of(&store, "c", &[("production", SegmentKind::Method)]), None);
}

// _(Per-symbol test classification — test-configuration across documents)_ — a `#[cfg(test)]` module
// declaration whose body lives in its own document classifies that document's symbols through its
// gated declaration.
#[test]
fn out_of_line_cfg_test_module_classifies_its_document() {
    let lib_source = "\
#[cfg(test)]
mod tests;

pub fn production() {}
";
    let tests_source = "\
pub fn helper() {}
";
    let mod_ref_pos = lib_source.find("tests;").unwrap();
    let mut module = one_occ_symbol(
        "c",
        &[("tests", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        "src/tests_mod.rs",
        // The whole-document definition occurrence a file module carries: line 1, char 0 is one
        // past the final newline.
        SourceRange::new(0, 0, 1, 0),
        OccurrenceRole::Definition,
    );
    // The `mod tests;` declaration site in the parent document references the module.
    module.occurrences.push(ExtractedOccurrence {
        document_path: "src/lib.rs".to_string(),
        range: {
            let (l, c) = line_col(lib_source, mod_ref_pos);
            SourceRange::new(l, c, l, c + 5)
        },
        role: OccurrenceRole::Reference,
    });
    let symbols = vec![
        module,
        fn_def_at("c", "helper", "src/tests_mod.rs", tests_source, "helper", 1),
        fn_def_at("c", "production", "src/lib.rs", lib_source, "production", 1),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![
        ("src/lib.rs".to_string(), lib_source.to_string()),
        ("src/tests_mod.rs".to_string(), tests_source.to_string()),
    ];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &docs_index(&["src/lib.rs", "src/tests_mod.rs"], symbols),
        &src,
    )
    .unwrap();

    assert_eq!(
        rule_of(&store, "c", &[("helper", SegmentKind::Method)]).as_deref(),
        Some("test_configuration"),
        "the out-of-line module body's symbols are test-configured"
    );
    assert_eq!(rule_of(&store, "c", &[("production", SegmentKind::Method)]), None);
}

// _(Per-symbol test classification — test-directory rule)_ — an attribute-less helper in an
// integration-test directory classifies under the test-directory rule, including one in a
// `tests/common/`-style subdirectory module.
#[test]
fn tests_directory_classifies_attribute_less_helpers() {
    let integration_source = "\
pub fn integration_helper() {}
";
    let common_source = "\
pub fn shared_helper() {}
";
    let symbols = vec![
        fn_def_at(
            "c",
            "integration_helper",
            "tests/api.rs",
            integration_source,
            "integration_helper",
            1,
        ),
        fn_def_at(
            "c",
            "shared_helper",
            "tests/common/mod.rs",
            common_source,
            "shared_helper",
            1,
        ),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![
        ("tests/api.rs".to_string(), integration_source.to_string()),
        ("tests/common/mod.rs".to_string(), common_source.to_string()),
    ];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &docs_index(&["tests/api.rs", "tests/common/mod.rs"], symbols),
        &src,
    )
    .unwrap();

    assert_eq!(
        rule_of(&store, "c", &[("integration_helper", SegmentKind::Method)]).as_deref(),
        Some("test_directory")
    );
    assert_eq!(
        rule_of(&store, "c", &[("shared_helper", SegmentKind::Method)]).as_deref(),
        Some("test_directory"),
        "a tests/common/-style subdirectory module is test-directory classified"
    );
}

/// A Python-language index over several documents, for classification fixtures.
fn py_docs_index(paths: &[&str], symbols: Vec<ExtractedSymbol>) -> ExtractedIndex {
    ExtractedIndex {
        provenance: AnalyzerProvenance {
            analyzer_name: PythonIndexer::ScipPython.analyzer_name().to_string(),
            analyzer_version: "0".to_string(),
        },
        documents: paths
            .iter()
            .map(|p| SourceDocument {
                path: p.to_string(),
                encoding: PositionEncoding::Utf8,
            })
            .collect(),
        symbols,
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    }
}

// _(Per-symbol test classification — Python test-file rule)_ — every accepted file-name form
// classifies its symbols (a helper without a test-prefixed name in `test_*.py`, a root-level
// `conftest.py`, and a `tests.py`), while a `testimony.py`-style near-miss stays non-test.
#[test]
fn python_test_file_forms_classify_and_near_miss_stays_non_test() {
    let helper_source = "def make_client():\n    pass\n";
    let suffix_source = "def suffix_check():\n    pass\n";
    let conftest_source = "def fixture_client():\n    pass\n";
    let tests_py_source = "def check():\n    pass\n";
    let near_miss_source = "def witness():\n    pass\n";
    let symbols = vec![
        fn_def_at("p", "make_client", "pkg/test_api.py", helper_source, "make_client", 1),
        fn_def_at("p", "suffix_check", "pkg/api_test.py", suffix_source, "suffix_check", 1),
        fn_def_at(
            "p",
            "fixture_client",
            "conftest.py",
            conftest_source,
            "fixture_client",
            1,
        ),
        fn_def_at("p", "check", "pkg/tests.py", tests_py_source, "check", 1),
        fn_def_at("p", "witness", "pkg/testimony.py", near_miss_source, "witness", 1),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![
        ("pkg/test_api.py".to_string(), helper_source.to_string()),
        ("pkg/api_test.py".to_string(), suffix_source.to_string()),
        ("conftest.py".to_string(), conftest_source.to_string()),
        ("pkg/tests.py".to_string(), tests_py_source.to_string()),
        ("pkg/testimony.py".to_string(), near_miss_source.to_string()),
    ];
    let paths = [
        "pkg/test_api.py",
        "pkg/api_test.py",
        "conftest.py",
        "pkg/tests.py",
        "pkg/testimony.py",
    ];
    ingest(&mut store, &ws(), Some(WS_ROOT), &py_docs_index(&paths, symbols), &src).unwrap();

    assert_eq!(
        rule_of(&store, "p", &[("make_client", SegmentKind::Method)]).as_deref(),
        Some("test_file"),
        "a helper without a test-prefixed name classifies through its test file"
    );
    assert_eq!(
        rule_of(&store, "p", &[("suffix_check", SegmentKind::Method)]).as_deref(),
        Some("test_file"),
        "the test-suffixed file form (`*_test.py`) classifies"
    );
    assert_eq!(
        rule_of(&store, "p", &[("fixture_client", SegmentKind::Method)]).as_deref(),
        Some("test_file"),
        "conftest.py is test infrastructure wherever it sits"
    );
    assert_eq!(
        rule_of(&store, "p", &[("check", SegmentKind::Method)]).as_deref(),
        Some("test_file"),
        "the conventional single-file module tests.py classifies"
    );
    assert_eq!(
        rule_of(&store, "p", &[("witness", SegmentKind::Method)]),
        None,
        "a file name merely beginning with the word test matches no form"
    );
}

// _(Per-symbol test classification — Python test-directory rule)_ — a fixture module under `tests/`
// whose file name matches no test-file pattern classifies under the test-directory rule.
#[test]
fn python_tests_directory_classifies_fixture_modules() {
    let source = "def shared_fixture():\n    pass\n";
    let symbols = vec![fn_def_at(
        "p",
        "shared_fixture",
        "pkg/tests/fixtures.py",
        source,
        "shared_fixture",
        1,
    )];
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("pkg/tests/fixtures.py".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &py_docs_index(&["pkg/tests/fixtures.py"], symbols),
        &src,
    )
    .unwrap();

    assert_eq!(
        rule_of(&store, "p", &[("shared_fixture", SegmentKind::Method)]).as_deref(),
        Some("test_directory")
    );
}

// _(Per-symbol test classification — unaligned definitions still classify by document)_ — a symbol
// whose definition occurrence the join refused (text mismatch) still classifies under the
// document-scoped rules: the extracted definition's document is trustworthy even when its span is
// not, so file and directory rules apply while the span-dependent attribute rule stays out.
#[test]
fn unaligned_rust_definition_still_classifies_by_document() {
    // The extracted definition names `renamed_helper` but the source token spells `helper`, so the
    // join refuses the definition; the tests/ directory rule must still classify the symbol.
    let source = "pub fn helper() {}\n";
    let symbols = vec![fn_def_at("c", "renamed_helper", "tests/api.rs", source, "helper", 1)];
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("tests/api.rs".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("tests/api.rs", symbols),
        &src,
    )
    .unwrap();
    assert_eq!(acc.text_mismatch, 1, "the drifted definition is refused by the join");

    assert_eq!(
        rule_of(&store, "c", &[("renamed_helper", SegmentKind::Method)]).as_deref(),
        Some("test_directory"),
        "the refused definition's document still classifies the symbol"
    );
}

// _(Per-symbol test classification — unaligned definitions still classify by document, Python)_ —
// the same guarantee for a Python symbol whose definition the join refused inside a test file.
#[test]
fn unaligned_python_definition_still_classifies_by_document() {
    let source = "def make_thing():\n    pass\n";
    let symbols = vec![fn_def_at("p", "renamed_fn", "pkg/test_api.py", source, "make_thing", 1)];
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("pkg/test_api.py".to_string(), source.to_string())];
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &py_docs_index(&["pkg/test_api.py"], symbols),
        &src,
    )
    .unwrap();
    assert_eq!(acc.text_mismatch, 1, "the drifted definition is refused by the join");

    assert_eq!(
        rule_of(&store, "p", &[("renamed_fn", SegmentKind::Method)]).as_deref(),
        Some("test_file"),
        "the refused definition's document still classifies the symbol"
    );
}

// _(Per-symbol test classification — rule precedence)_ — when several rules accept one symbol, the
// recorded rule is the first in the fixed order attribute > configuration > file > directory: a
// `#[test]` function inside a `#[cfg(test)]` module records test-attribute, not test-configuration.
#[test]
fn test_attribute_takes_precedence_over_test_configuration() {
    let source = "\
#[cfg(test)]
mod tests {
    #[test]
    fn attributed_case() {}
}
";
    let tests_pos = source.find("tests {").unwrap();
    let symbols = vec![
        sym_multi(
            "c",
            &[("tests", SegmentKind::Module)],
            SymbolKind::Module,
            SymbolClass::InWorkspace,
            "src/lib.rs",
            &[(tests_pos, 5, OccurrenceRole::Definition)],
            source,
        ),
        fn_def_at("c", "attributed_case", "src/lib.rs", source, "attributed_case", 1),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("src/lib.rs".to_string(), source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("src/lib.rs", symbols),
        &src,
    )
    .unwrap();

    assert_eq!(
        rule_of(&store, "c", &[("attributed_case", SegmentKind::Method)]).as_deref(),
        Some("test_attribute"),
        "the strongest evidence wins over the enclosing gate"
    );
    assert_eq!(
        rule_of(&store, "c", &[("tests", SegmentKind::Module)]).as_deref(),
        Some("test_configuration"),
        "the module itself still records its own rule"
    );
}

// _(Per-symbol test classification — negatives)_ — a production Rust function with no signal, and a
// `test_`-prefixed Python function in a document no rule accepts, both persist no classification: a
// declaration-name convention alone never classifies.
#[test]
fn no_signal_and_name_only_convention_stay_non_test() {
    let rust_source = "pub fn plain() {}\n";
    let rust_symbols = vec![fn_def_at("c", "plain", "src/lib.rs", rust_source, "plain", 1)];
    let mut rust_store = GraphStore::open_in_memory().unwrap();
    let rust_src = vec![("src/lib.rs".to_string(), rust_source.to_string())];
    ingest(
        &mut rust_store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("src/lib.rs", rust_symbols),
        &rust_src,
    )
    .unwrap();
    assert_eq!(rule_of(&rust_store, "c", &[("plain", SegmentKind::Method)]), None);

    let py_source = "def test_connection():\n    pass\n";
    let py_symbols = vec![fn_def_at(
        "p",
        "test_connection",
        "pkg/health.py",
        py_source,
        "test_connection",
        1,
    )];
    let mut py_store = GraphStore::open_in_memory().unwrap();
    let py_src = vec![("pkg/health.py".to_string(), py_source.to_string())];
    ingest(
        &mut py_store,
        &ws(),
        Some(WS_ROOT),
        &py_docs_index(&["pkg/health.py"], py_symbols),
        &py_src,
    )
    .unwrap();
    assert_eq!(
        rule_of(&py_store, "p", &[("test_connection", SegmentKind::Method)]),
        None,
        "a test-prefixed name in a production document is not classified"
    );
}

// _(Per-symbol test classification — every classification carries its rule)_ — a mixed build firing
// several rules stamps each classified symbol with exactly the rule that accepted it, and no
// classified symbol lacks provenance.
#[test]
fn mixed_build_carries_a_rule_on_every_classification() {
    let lib_source = "\
#[test]
fn attributed_case() {}

#[cfg(test)]
mod tests {
    fn config_helper() {}
}

fn production() {}
";
    let integration_source = "pub fn dir_helper() {}\n";
    let tests_pos = lib_source.find("tests {").unwrap();
    let symbols = vec![
        fn_def_at("c", "attributed_case", "src/lib.rs", lib_source, "attributed_case", 1),
        sym_multi(
            "c",
            &[("tests", SegmentKind::Module)],
            SymbolKind::Module,
            SymbolClass::InWorkspace,
            "src/lib.rs",
            &[(tests_pos, 5, OccurrenceRole::Definition)],
            lib_source,
        ),
        fn_def_at("c", "config_helper", "src/lib.rs", lib_source, "config_helper", 1),
        fn_def_at("c", "production", "src/lib.rs", lib_source, "production", 1),
        fn_def_at("c", "dir_helper", "tests/api.rs", integration_source, "dir_helper", 1),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![
        ("src/lib.rs".to_string(), lib_source.to_string()),
        ("tests/api.rs".to_string(), integration_source.to_string()),
    ];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &docs_index(&["src/lib.rs", "tests/api.rs"], symbols),
        &src,
    )
    .unwrap();

    let expected = [
        (&[("attributed_case", SegmentKind::Method)][..], Some("test_attribute")),
        (
            &[("config_helper", SegmentKind::Method)][..],
            Some("test_configuration"),
        ),
        (&[("dir_helper", SegmentKind::Method)][..], Some("test_directory")),
        (&[("production", SegmentKind::Method)][..], None),
    ];
    for (segments, rule) in expected {
        assert_eq!(
            rule_of(&store, "c", segments).as_deref(),
            rule,
            "each classification carries exactly its accepting rule: {segments:?}"
        );
    }
}

// _(Per-symbol test classification — builds wholly supersede)_ — a symbol classified in one build
// whose source moves out of test territory reads back non-test after the rebuild.
#[test]
fn reclassification_is_wholly_superseded_by_rebuild() {
    let test_source = "\
#[test]
fn mover() {}
";
    let symbols = vec![fn_def_at("c", "mover", "src/lib.rs", test_source, "mover", 1)];
    let mut store = GraphStore::open_in_memory().unwrap();
    let src = vec![("src/lib.rs".to_string(), test_source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("src/lib.rs", symbols),
        &src,
    )
    .unwrap();
    assert_eq!(
        rule_of(&store, "c", &[("mover", SegmentKind::Method)]).as_deref(),
        Some("test_attribute")
    );

    // The attribute is gone in the next build's sources: the classification must not survive.
    let plain_source = "fn mover() {}\n";
    let symbols = vec![fn_def_at("c", "mover", "src/lib.rs", plain_source, "mover", 1)];
    let src = vec![("src/lib.rs".to_string(), plain_source.to_string())];
    ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("src/lib.rs", symbols),
        &src,
    )
    .unwrap();
    assert_eq!(
        rule_of(&store, "c", &[("mover", SegmentKind::Method)]),
        None,
        "the rebuild wholly supersedes the prior classification"
    );
}

// _(Per-symbol test classification — classification does not alter the graph)_ — a test-classified
// function referencing a production symbol yields the same attribution and `uses` edge as an
// identical non-test function.
#[test]
fn classification_does_not_alter_attribution_or_edges() {
    let make_source = |attr: &str| format!("{attr}fn caller() {{ helper(); }}\n\nfn helper() {{}}\n");
    let build = |source: &str| {
        let helper_def_pos = source.rfind("helper").unwrap();
        let helper_ref_pos = source.find("helper()").unwrap();
        let symbols = vec![
            fn_def_at("c", "caller", "src/lib.rs", source, "caller", 1),
            sym_multi(
                "c",
                &[("helper", SegmentKind::Method)],
                SymbolKind::Function,
                SymbolClass::InWorkspace,
                "src/lib.rs",
                &[
                    (helper_def_pos, 6, OccurrenceRole::Definition),
                    (helper_ref_pos, 6, OccurrenceRole::Reference),
                ],
                source,
            ),
        ];
        let mut store = GraphStore::open_in_memory().unwrap();
        let src = vec![("src/lib.rs".to_string(), source.to_string())];
        ingest(
            &mut store,
            &ws(),
            Some(WS_ROOT),
            &one_doc_index("src/lib.rs", symbols),
            &src,
        )
        .unwrap();
        store
    };

    let test_store = build(&make_source("#[test]\n"));
    let plain_store = build(&make_source(""));

    // Same reference attribution: the helper's reference site attributes to the caller in both.
    let helper = id_of_pkg("c", &[("helper", SegmentKind::Method)]);
    let caller = id_of_pkg("c", &[("caller", SegmentKind::Method)]);
    for store in [&test_store, &plain_store] {
        let refs = store.references_of(&helper).unwrap();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].enclosing_id.as_ref(), Some(&caller), "attribution unchanged");
        assert!(
            store
                .edges(EdgeKind::Uses)
                .unwrap()
                .contains(&(caller.clone(), helper.clone())),
            "the uses edge derives identically"
        );
    }
    // The only difference is the classification itself.
    assert_eq!(
        rule_of(&test_store, "c", &[("caller", SegmentKind::Method)]).as_deref(),
        Some("test_attribute")
    );
    assert_eq!(rule_of(&plain_store, "c", &[("caller", SegmentKind::Method)]), None);
}

// _(Recorded locations carry line and column)_ — the build records each location's line and column
// beside its byte offsets, and both forms denote the same positions.

/// The byte offset of 1-based `(line, column)` in `text`, counting lines and columns the way an
/// editor does: lines end at LF, CRLF, or a lone CR, and a column is one Unicode character. An
/// independent oracle for the converter the build uses.
fn byte_at(text: &str, line: i64, column: i64) -> usize {
    let bytes = text.as_bytes();
    let (mut l, mut c) = (1, 1);
    for (offset, ch) in text.char_indices() {
        if (l, c) == (line, column) {
            return offset;
        }
        match ch {
            '\r' if bytes.get(offset + 1) == Some(&b'\n') => c += 1,
            '\r' | '\n' => (l, c) = (l + 1, 1),
            _ => c += 1,
        }
    }
    assert_eq!((l, c), (line, column), "position {line}:{column} is not in the text");
    text.len()
}

/// `(document_path, span, line_column)` for every row of `table`, read from the store file.
type StoredLocation = (String, Option<(i64, i64)>, Option<[i64; 4]>);

fn stored_locations(db: &std::path::Path, table: &str) -> Vec<StoredLocation> {
    let conn = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut stmt = conn
        .prepare(&format!(
            "SELECT document_path, span_start, span_end, start_line, start_column, end_line, end_column
             FROM {table}"
        ))
        .unwrap();
    stmt.query_map([], |r| {
        let span = match (r.get::<_, Option<i64>>(1)?, r.get::<_, Option<i64>>(2)?) {
            (Some(s), Some(e)) => Some((s, e)),
            _ => None,
        };
        let line_column = match (
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, Option<i64>>(4)?,
            r.get::<_, Option<i64>>(5)?,
            r.get::<_, Option<i64>>(6)?,
        ) {
            (Some(a), Some(b), Some(c), Some(d)) => Some([a, b, c, d]),
            _ => None,
        };
        Ok((r.get::<_, Option<String>>(0)?.unwrap_or_default(), span, line_column))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

/// Assert every stored location's line and column denote its byte offsets in `sources`, and that
/// a location without byte offsets has no line and column. Returns how many locations carried both.
fn assert_locations_agree(rows: &[StoredLocation], sources: &[(String, String)]) -> usize {
    let mut located = 0;
    for (document, span, line_column) in rows {
        match (span, line_column) {
            (Some((start, end)), Some([sl, sc, el, ec])) => {
                let text = &sources
                    .iter()
                    .find(|(p, _)| p == document)
                    .expect("document in sources")
                    .1;
                assert_eq!(byte_at(text, *sl, *sc) as i64, *start, "start of {document}");
                assert_eq!(byte_at(text, *el, *ec) as i64, *end, "end of {document}");
                located += 1;
            }
            (None, None) => {}
            other => panic!("byte offsets and line/column disagree on presence in {document}: {other:?}"),
        }
    }
    located
}

fn ingest_into_file(
    dir: &std::path::Path,
    workspace: &WorkspaceId,
    index: &ExtractedIndex,
    src: &[(String, String)],
) -> (std::path::PathBuf, GraphStore) {
    let db = dir.join("index.db");
    let mut store = GraphStore::open_or_replace(&db).unwrap();
    ingest(&mut store, workspace, Some(WS_ROOT), index, src).unwrap();
    (db, store)
}

#[test]
fn stored_symbol_locations_denote_their_byte_offsets() {
    let dir = tempfile::tempdir().unwrap();
    let (rust_db, _rust) = ingest_into_file(dir.path(), &ws(), &support::fixture_index(), &sources());
    let rows = stored_locations(&rust_db, "symbols");
    assert!(
        assert_locations_agree(&rows, &sources()) > 0,
        "the Rust fixture stores definitions"
    );

    let py_dir = tempfile::tempdir().unwrap();
    let py_sources = support::python_fixture_sources();
    let (py_db, _py) = ingest_into_file(py_dir.path(), &py_ws(), &support::python_fixture_index(), &py_sources);
    let rows = stored_locations(&py_db, "symbols");
    assert!(
        assert_locations_agree(&rows, &py_sources) > 0,
        "the Python fixture stores definitions"
    );
    assert!(
        rows.iter().any(|(_, span, _)| span.is_none()),
        "the Python fixture holds a symbol with no span, whose line and column stay absent"
    );
}

#[test]
fn stored_occurrence_columns_count_characters() {
    for language in support::LANGUAGES {
        // Both references follow a multi-byte character on their line; the start column counts it once.
        let (doc, source, reference_column) = match language {
            silent_cartographer::graph::syntax::Language::Rust => (
                "m.rs",
                "fn target() {}\nfn a() { let _s = \"\u{e9}\"; target(); }\nfn b() { let _s = \"\u{1F600}\"; target(); }\n",
                24,
            ),
            silent_cartographer::graph::syntax::Language::Python => (
                "m.py",
                "def target(): pass\ndef a(): s = \"\u{e9}\"; target()\ndef b(): s = \"\u{1F600}\"; target()\n",
                19,
            ),
        };
        let at = |needle: &str, skip: usize| {
            let start = source.match_indices(needle).nth(skip).unwrap().0;
            let (line, col) = line_col(source, start);
            SourceRange::new(line, col, line, col + needle.len() as u32)
        };
        let target = |range: SourceRange, role: OccurrenceRole| ExtractedOccurrence {
            document_path: doc.to_string(),
            range,
            role,
        };
        let mut symbol = one_occ_symbol(
            "c",
            &[("target", SegmentKind::Method)],
            SymbolKind::Function,
            SymbolClass::InWorkspace,
            doc,
            at("target", 0),
            OccurrenceRole::Definition,
        );
        symbol
            .occurrences
            .push(target(at("target", 1), OccurrenceRole::Reference));
        symbol
            .occurrences
            .push(target(at("target", 2), OccurrenceRole::Reference));
        let src = vec![(doc.to_string(), source.to_string())];
        let mut index = one_doc_index(doc, vec![symbol]);
        index.provenance = support::backend_provenance(language);

        let dir = tempfile::tempdir().unwrap();
        let (db, store) = ingest_into_file(dir.path(), &ws(), &index, &src);

        let rows = stored_locations(&db, "occurrences");
        assert_eq!(assert_locations_agree(&rows, &src), 3, "{language:?}");
        let id = id_of_pkg("c", &[("target", SegmentKind::Method)]);
        let columns: Vec<(i64, i64)> = rows
            .iter()
            .filter_map(|(_, _, lc)| lc.map(|[line, column, ..]| (line, column)))
            .collect();
        assert_eq!(store.occurrences_of(&id).unwrap().len(), 3, "{language:?}");
        assert!(
            columns.contains(&(2, reference_column)),
            "{language:?}, after \u{e9}: {columns:?}"
        );
        assert!(
            columns.contains(&(3, reference_column)),
            "{language:?}, after the emoji: {columns:?}"
        );
    }
}

#[test]
fn discrepancy_line_and_column_follow_the_byte_span() {
    for language in support::LANGUAGES {
        let (doc, source, beta, expected) = match language {
            silent_cartographer::graph::syntax::Language::Rust => (
                "m.rs",
                "let alpha = 1;\nlet beta = 2;\n",
                SourceRange::new(1, 4, 1, 8),
                (2, 5, 2, 9),
            ),
            silent_cartographer::graph::syntax::Language::Python => (
                "m.py",
                "alpha = 1\nbeta = 2\n",
                SourceRange::new(1, 0, 1, 4),
                (2, 1, 2, 5),
            ),
        };
        let src = vec![(doc.to_string(), source.to_string())];
        let symbol = |name: &str, range: SourceRange| {
            one_occ_symbol(
                "c",
                &[(name, SegmentKind::Term)],
                SymbolKind::Constant,
                SymbolClass::InWorkspace,
                doc,
                range,
                OccurrenceRole::Definition,
            )
        };
        let mut index = one_doc_index(
            doc,
            vec![
                // Points at `beta`, which does not spell `alpha`: refused with a normalizable span.
                symbol("alpha", beta),
                // Points far past the end of the text: refused with no span.
                symbol("ghost", SourceRange::new(50, 0, 50, 5)),
            ],
        );
        index.provenance = support::backend_provenance(language);
        let dir = tempfile::tempdir().unwrap();
        let (db, store) = ingest_into_file(dir.path(), &ws(), &index, &src);

        let rows = stored_locations(&db, "join_discrepancies");
        assert_eq!(rows.len(), 2, "{language:?}");
        assert_eq!(assert_locations_agree(&rows, &src), 1, "{language:?}");
        let located = store
            .all_discrepancies()
            .unwrap()
            .into_iter()
            .find(|row| row.span.is_some())
            .unwrap();
        let line_column = located.line_column.expect("a normalizable span stores line and column");
        assert_eq!(
            (
                line_column.start.line,
                line_column.start.column,
                line_column.end.line,
                line_column.end.column
            ),
            expected,
            "{language:?}"
        );
    }
}

#[test]
fn each_line_ending_style_records_a_definition_on_line_five() {
    let src: Vec<(String, String)> = [("lf.rs", "\n"), ("crlf.rs", "\r\n"), ("cr.rs", "\r")]
        .into_iter()
        .map(|(path, ending)| {
            (
                path.to_string(),
                format!("const A: u8 = 1;{ending}const B: u8 = 2;{ending}const C: u8 = 3;{ending}const D: u8 = 4;{ending}fn target() {{}}{ending}"),
            )
        })
        .collect();
    // SCIP counts lines by LF alone: a lone-CR file is one line, so its definition sits at
    // character 3 + the bytes before line five.
    let symbols = src
        .iter()
        .map(|(path, text)| {
            let start = text.find("target").unwrap();
            let range = if path == "cr.rs" {
                SourceRange::new(0, start as u32, 0, start as u32 + 6)
            } else {
                let (line, col) = line_col(text, start);
                SourceRange::new(line, col, line, col + 6)
            };
            one_occ_symbol(
                path.trim_end_matches(".rs"),
                &[("target", SegmentKind::Method)],
                SymbolKind::Function,
                SymbolClass::InWorkspace,
                path,
                range,
                OccurrenceRole::Definition,
            )
        })
        .collect();
    let mut index = one_doc_index("lf.rs", symbols);
    index.documents = src
        .iter()
        .map(|(path, _)| SourceDocument {
            path: path.clone(),
            encoding: PositionEncoding::Utf8,
        })
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let (db, _store) = ingest_into_file(dir.path(), &ws(), &index, &src);

    let rows = stored_locations(&db, "symbols");
    assert_eq!(assert_locations_agree(&rows, &src), 3);
    for (document, _, line_column) in &rows {
        let [start_line, start_column, end_line, _] = line_column.expect("every definition is located");
        assert_eq!((start_line, start_column, end_line), (5, 1, 5), "{document}");
    }
}

#[test]
fn a_span_ending_between_cr_and_lf_is_recorded_at_the_cr() {
    let source = "fn target() {}\r\nfn other() {}\r\n";
    let src = vec![("m.rs".to_string(), source.to_string())];
    // The range runs past the end of line 0; SCIP normalization clamps it to the LF-only line end,
    // which is between the CR and the LF.
    let index = one_doc_index(
        "m.rs",
        vec![one_occ_symbol(
            "c",
            &[("target", SegmentKind::Method)],
            SymbolKind::Function,
            SymbolClass::InWorkspace,
            "m.rs",
            SourceRange::new(0, 3, 0, 99),
            OccurrenceRole::Definition,
        )],
    );
    let dir = tempfile::tempdir().unwrap();
    let (_db, store) = ingest_into_file(dir.path(), &ws(), &index, &src);

    let row = store
        .all_discrepancies()
        .unwrap()
        .into_iter()
        .next()
        .expect("the span is refused");
    assert_eq!(row.span, Some((3, 15)), "the span ends between the CR and the LF");
    let line_column = row.line_column.unwrap();
    assert_eq!((line_column.end.line, line_column.end.column), (1, 15));
}

#[test]
fn a_definition_span_on_line_three_starts_at_column_one_and_ends_after_the_brace() {
    let source = "// a\n// b\nfn target() {}\n";
    let src = vec![("m.rs".to_string(), source.to_string())];
    let index = one_doc_index(
        "m.rs",
        vec![one_occ_symbol(
            "c",
            &[("target", SegmentKind::Method)],
            SymbolKind::Function,
            SymbolClass::InWorkspace,
            "m.rs",
            SourceRange::new(2, 3, 2, 9),
            OccurrenceRole::Definition,
        )],
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &src).unwrap();

    let row = store
        .symbol(&id_of_pkg("c", &[("target", SegmentKind::Method)]))
        .unwrap()
        .unwrap();
    let span = row.line_column.expect("the definition is located");
    assert_eq!((span.start.line, span.start.column), (3, 1));
    assert_eq!((span.end.line, span.end.column), (3, 15));
}

#[test]
fn source_file_rows_equal_the_analyzed_files_and_sum_to_the_aggregate_hash() {
    let py_sources = support::python_fixture_sources();
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(
        &mut store,
        &py_ws(),
        Some(WS_ROOT),
        &support::python_fixture_index(),
        &py_sources,
    )
    .unwrap();

    let mut expected: Vec<(String, String)> = py_sources
        .iter()
        .map(|(path, text)| (path.clone(), silent_cartographer::graph::text_hash(text)))
        .collect();
    expected.sort();
    assert_eq!(expected.len(), 8);
    assert_eq!(store.source_files().unwrap(), expected);
    assert_eq!(
        store.read_metadata().unwrap().unwrap().content_hash,
        content_hash(&py_sources)
    );
}

// _(Recorded declarations carry their header end)_ — the build records where each symbol's header
// ends, and the byte offset and the line and column denote the same position.

use silent_cartographer::graph::syntax::Language;

/// The stored row for the fixture declaration whose descriptor names are `path`.
fn header_row(fixture: &support::HeaderFixture, store: &GraphStore, path: &[&str]) -> SymbolRow {
    store
        .symbol(&fixture.id(path))
        .unwrap()
        .unwrap_or_else(|| panic!("{path:?} is stored"))
}

/// The stored header end of `row`: its byte offset and its 1-based line and column.
fn header_end_of(row: &SymbolRow) -> (usize, u32, u32) {
    let (offset, at) = row.header_end.expect("the symbol has a header end");
    (offset, at.line, at.column)
}

/// Run `check` once for every supported language over that language's header fixture and store.
fn for_each_backend(check: impl Fn(Language, &support::HeaderFixture, &GraphStore)) {
    for language in support::LANGUAGES {
        let fixture = support::header_fixture(language);
        let store = fixture.store(language);
        check(language, &fixture, &store);
    }
}

#[test]
fn a_functions_header_ends_where_its_body_begins() {
    for_each_backend(|language, fixture, store| {
        let (path, header_text): (&[&str], &str) = match language {
            Language::Rust => (&["P", "get"], "pub fn get(&self, a: u32) -> u32 "),
            Language::Python => (&["Q", "plain"], "def plain(self, a, b=1):"),
        };
        let row = header_row(fixture, store, path);
        let expected = fixture.source.find(header_text).unwrap() + header_text.len();
        let (offset, _, _) = header_end_of(&row);
        assert_eq!(offset, expected, "{language:?}");
        assert!(
            offset < row.span.unwrap().1,
            "{language:?}: the header ends before the span does"
        );
    });
}

#[test]
fn a_type_declaration_header_ends_at_its_body_delimiter() {
    for_each_backend(|language, fixture, store| {
        // (declaration, the header text up to the delimiter that opens the body)
        let cases: Vec<(&[&str], &str)> = match language {
            Language::Rust => vec![(&["P"], "pub struct P "), (&["Q"], "pub struct Q ")],
            Language::Python => vec![(&["P"], "class P:"), (&["Q"], "class Q:")],
        };
        for (path, header_text) in cases {
            let row = header_row(fixture, store, path);
            let start = fixture.source.find(header_text).unwrap();
            assert_eq!(
                header_end_of(&row),
                (
                    start + header_text.len(),
                    fixture.line(header_text),
                    header_text.chars().count() as u32 + 1
                ),
                "{language:?} {path:?}"
            );
        }
    });
}

#[test]
fn a_header_covers_every_line_of_its_declaration_form() {
    for_each_backend(|language, fixture, store| {
        // (declaration, first line of its form, last line of its form)
        let cases: Vec<(&[&str], u32, u32)> = match language {
            Language::Rust => vec![(
                &["P", "wide"],
                fixture.line("pub fn wide("),
                fixture.line("    ) -> u32 {"),
            )],
            Language::Python => vec![
                (&["Q", "area"], fixture.line("@property"), fixture.line("def area")),
                (
                    &["Q", "wide"],
                    fixture.line("async def wide("),
                    fixture.line(") -> None:"),
                ),
            ],
        };
        for (path, first, last) in cases {
            let row = header_row(fixture, store, path);
            let span = row.line_column.unwrap();
            let (_, end_line, _) = header_end_of(&row);
            assert_eq!(
                span.start.line, first,
                "{language:?} {path:?}: the header starts at the span"
            );
            assert_eq!(
                end_line, last,
                "{language:?} {path:?}: the header reaches the end of the form"
            );
        }
    });
}

#[test]
fn a_declaration_without_a_body_has_a_header_end_equal_to_its_span_end() {
    for_each_backend(|language, fixture, store| {
        let paths: Vec<&[&str]> = match language {
            Language::Rust => vec![&["K"], &["P", "x"]],
            Language::Python => vec![&["LIMIT"], &["Q", "size"], &["Q", "plain", "a"]],
        };
        for path in paths {
            let row = header_row(fixture, store, path);
            let span = row.line_column.unwrap();
            assert_eq!(
                header_end_of(&row),
                (row.span.unwrap().1, span.end.line, span.end.column),
                "{language:?} {path:?}"
            );
        }
    });
}

#[test]
fn a_documents_own_module_has_no_header_end_and_an_inline_module_has_one() {
    for_each_backend(|language, fixture, store| {
        let module = store.symbol(&fixture.module_id()).unwrap().unwrap();
        assert!(module.span.is_some(), "{language:?}: the module is stored with a span");
        assert_eq!(module.header_end, None, "{language:?}");
        match language {
            Language::Rust => {
                let inline = header_row(fixture, store, &["md"]);
                let open = fixture.source.find("pub mod md ").unwrap() + "pub mod md ".len();
                assert_eq!(header_end_of(&inline).0, open);
            }
            // Python has no module declared inside a file.
            Language::Python => {}
        }
    });
}

#[test]
fn a_symbol_without_a_definition_span_has_no_header_end() {
    for language in support::LANGUAGES {
        let fixture = support::header_fixture(language);
        let needle = match language {
            Language::Rust => "alpha",
            Language::Python => "ALPHA",
        };
        let mut index = support::declared_index(language, fixture.doc, fixture.source, &fixture.decls);
        index.symbols.push(one_occ_symbol(
            "thirdparty",
            &[("external", SegmentKind::Method)],
            SymbolKind::Function,
            SymbolClass::External,
            fixture.doc,
            range_of(fixture.source, needle),
            OccurrenceRole::Reference,
        ));
        let mut store = GraphStore::open_in_memory().unwrap();
        let sources = vec![(fixture.doc.to_string(), fixture.source.to_string())];
        ingest(&mut store, &ws(), Some(WS_ROOT), &index, &sources).unwrap();

        let external = store
            .symbol(&id_of_pkg("thirdparty", &[("external", SegmentKind::Method)]))
            .unwrap()
            .unwrap_or_else(|| panic!("{language:?}: the external symbol is stored"));
        assert_eq!(external.span, None, "{language:?}");
        assert_eq!(external.header_end, None, "{language:?}");
    }
}

/// The 0-based range of the first occurrence of `needle` in `source`.
fn range_of(source: &str, needle: &str) -> SourceRange {
    let (line, col) = line_col(source, source.find(needle).unwrap());
    SourceRange::new(line, col, line, col + needle.len() as u32)
}

#[test]
fn every_stored_header_end_denotes_its_byte_offset() {
    type Case = (String, GraphStore, Vec<(String, String)>);
    let mut cases: Vec<Case> = Vec::new();
    for language in support::LANGUAGES {
        let fixture = support::header_fixture(language);
        let sources = vec![(fixture.doc.to_string(), fixture.source.to_string())];
        cases.push((format!("{language:?} header fixture"), fixture.store(language), sources));
    }
    let mut rust = GraphStore::open_in_memory().unwrap();
    ingest(&mut rust, &ws(), Some(WS_ROOT), &support::fixture_index(), &sources()).unwrap();
    cases.push(("Rust exemplar".to_string(), rust, sources()));
    let mut python = GraphStore::open_in_memory().unwrap();
    let py_sources = support::python_fixture_sources();
    ingest(
        &mut python,
        &py_ws(),
        Some(WS_ROOT),
        &support::python_fixture_index(),
        &py_sources,
    )
    .unwrap();
    cases.push(("Python conformance fixture".to_string(), python, py_sources));

    for (name, store, sources) in cases {
        let mut checked = 0;
        for id in store.rank_projection().unwrap().nodes {
            let row = store.symbol(&id).unwrap().unwrap();
            let (Some((start, end)), Some((offset, at))) = (row.span, row.header_end) else {
                continue;
            };
            let text = &sources
                .iter()
                .find(|(path, _)| Some(path) == row.document_path.as_ref())
                .expect("document in sources")
                .1;
            assert_eq!(
                byte_at(text, at.line.into(), at.column.into()),
                offset,
                "{name}: {id:?}"
            );
            assert!(
                (start..=end).contains(&offset),
                "{name}: {id:?} header end lies within its span"
            );
            checked += 1;
        }
        assert!(checked > 0, "{name}: no header end was checked");
    }
}

// ---- Rust conformance project: unit units in identities ----

/// Ingest the Rust conformance fixture over `index`, returning the store and the unit disclosure.
fn ingest_rust_fixture_with(
    index: &ExtractedIndex,
) -> (GraphStore, silent_cartographer::graph::units::UndeterminedUnits) {
    let mut store = GraphStore::open_in_memory().unwrap();
    let (_, disclosure) = silent_cartographer::graph::ingest_with_params(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        index,
        &support::rust_fixture_sources(),
        &silent_cartographer::graph::chunk::ChunkParams::default(),
    )
    .unwrap();
    (store, disclosure)
}

/// The identities of the fixture's declarations named `name`, sorted.
fn rust_identities_named(store: &GraphStore, name: &str) -> Vec<String> {
    let mut ids: Vec<String> = store
        .symbols_by_shortname(name)
        .unwrap()
        .into_iter()
        .map(|row| row.canonical_id.as_str().to_string())
        .collect();
    ids.sort();
    ids
}

// _(Rust library declarations are unmarked)_, _(Rust binary declarations are marked by kind and
// name)_, _(Source compiled into two units has one shared identity)_ — over the Rust conformance
// project: the library's `Config` is unmarked, the binary's carries `+bin.tool`, and the helper
// both integration tests declare is `+shared`.
#[test]
fn rust_conformance_identities_carry_units() {
    let (store, _) = ingest_rust_fixture_with(&support::rust_fixture_index());
    assert_eq!(
        rust_identities_named(&store, "Config"),
        [
            "test-ws::libbin+bin.tool::util::Config",
            "test-ws::libbin::util::Config"
        ]
    );
    assert_eq!(
        rust_identities_named(&store, "fixture"),
        ["test-ws::libbin+shared::common::fixture"]
    );
    assert_eq!(
        rust_identities_named(&store, "a"),
        ["test-ws::libbin+test.a::a"],
        "a test target's own function carries the test target"
    );
}

// _(Same declaration in two units carries no disambiguator)_ — the library and binary `util::Config`
// are one twin group (the backend gives both the same symbol), so both are flagged duplicated and
// the group addresses the references to `load`, yet their identities differ by unit and carry no
// `#` suffix.
#[test]
fn cross_target_twins_stay_one_group_with_distinct_identities() {
    let index = support::rust_fixture_index();
    assert!(
        index
            .duplicate_groups
            .iter()
            .any(|group| { group.descriptor.terminal_name() == Some("load") }),
        "the references to the twins' `load` are addressed to one unit-free group"
    );
    let (store, _) = ingest_rust_fixture_with(&index);
    for name in ["Config", "load"] {
        let rows = store.symbols_by_shortname(name).unwrap();
        assert_eq!(rows.len(), 2, "{name}: one row per target");
        assert!(
            rows.iter().all(|row| row.duplicated),
            "{name}: both twins are flagged duplicated"
        );
        assert!(
            rows.iter().all(|row| !row.canonical_id.as_str().contains('#')),
            "{name}: distinct units need no disambiguator"
        );
    }
}

// _(Two duplicates keep separate definition locations)_ — each cross-target twin's row carries the
// document and line of its own definition: the library's from `src/lib.rs`, the binary's from
// `src/bin/tool.rs`.
#[test]
fn cross_target_twin_rows_carry_their_own_document_and_line() {
    let (store, _) = ingest_rust_fixture_with(&support::rust_fixture_index());
    // (identity, document, 1-based definition line)
    let expected = [
        ("test-ws::libbin::util::Config", "src/lib.rs", 2),
        ("test-ws::libbin+bin.tool::util::Config", "src/bin/tool.rs", 2),
        ("test-ws::libbin::util::load", "src/lib.rs", 3),
        ("test-ws::libbin+bin.tool::util::load", "src/bin/tool.rs", 3),
    ];
    for (id, document, line) in expected {
        let row = store
            .symbol(&CanonicalId::from_raw(id))
            .unwrap()
            .unwrap_or_else(|| panic!("{id} is stored"));
        assert_eq!(row.document_path.as_deref(), Some(document), "{id}: its own document");
        let span = row.line_column.unwrap_or_else(|| panic!("{id} is located"));
        assert_eq!(span.start.line, line, "{id}: its own definition line");
    }
}

// _(Duplicated descriptors are disclosed)_ — the library's and the binary's `util::Config` and
// `util::load` differ by unit, so no `#` suffix joins them, yet each pair is reported as one group
// holding both definitions.
#[test]
fn cross_target_twins_are_reported_as_duplicated_groups() {
    let (store, _) = ingest_rust_fixture_with(&support::rust_fixture_index());
    let groups = store.duplicated_groups().unwrap();
    for name in ["test-ws::libbin::util::Config", "test-ws::libbin::util::load"] {
        let group = groups
            .iter()
            .find(|group| group.descriptor_base == name)
            .unwrap_or_else(|| panic!("{name} is a duplicated group: {groups:?}"));
        let definitions: std::collections::BTreeSet<&str> =
            group.definitions.iter().map(|row| row.canonical_id.as_str()).collect();
        let binary = name.replace("libbin::", "libbin+bin.tool::");
        assert_eq!(definitions, std::collections::BTreeSet::from([name, binary.as_str()]));
    }
}

#[test]
fn unit_disclosure_is_empty_when_all_determined() {
    let (_, disclosure) = ingest_rust_fixture_with(&support::rust_fixture_index());
    assert_eq!(disclosure, Default::default());
}

// _(Package whose units cannot be listed has no markers)_ — with the
// inventory withheld, every `libbin` identity is unmarked and the disclosure names the package.
#[test]
fn missing_inventory_discloses_undetermined_package() {
    use silent_cartographer::semantic::model::InventoryFailure;

    let mut index = support::rust_fixture_index();
    index.targets = TargetInventory::Unavailable(InventoryFailure::MetadataTimeout);
    let (store, disclosure) = ingest_rust_fixture_with(&index);

    let marked: Vec<String> = ["Config", "load", "fixture", "util", "crate", "a"]
        .iter()
        .flat_map(|name| rust_identities_named(&store, name))
        .filter(|id| id.contains('+'))
        .collect();
    assert!(
        marked.is_empty(),
        "no libbin identity carries a unit marker: {marked:?}"
    );
    assert_eq!(
        serde_json::to_value(&disclosure).unwrap(),
        serde_json::json!({
            "packages": [{"package": "libbin", "reason": "metadata_timeout"}],
            "documents": []
        })
    );
}

/// The byte span of the `load` in `call` within the Rust fixture's `src/bin/tool.rs`.
fn tool_call_load_span(call: &str) -> (usize, usize) {
    let (_, text) = support::rust_fixture_sources()
        .into_iter()
        .find(|(path, _)| path == "src/bin/tool.rs")
        .unwrap();
    let start = text.find(call).expect("call present") + call.len() - "load()".len();
    (start, start + "load".len())
}

// _(A path that starts with the package name is attributed to the library)_ — `libbin::util::load()`
// in the binary's `main` attributes to the library's `load` under `target_metadata`, while the
// binary's own `util::load()` attributes to the binary's `load`.
#[test]
fn package_qualified_path_resolves_to_library() {
    let (store, _) = ingest_rust_fixture_with(&support::rust_fixture_index());
    let library = CanonicalId::from_raw("test-ws::libbin::util::load");
    let binary = CanonicalId::from_raw("test-ws::libbin+bin.tool::util::load");

    let library_refs = store.references_of(&library).unwrap();
    let qualified = tool_call_load_span("libbin::util::load()");
    assert_eq!(
        library_refs
            .iter()
            .map(|r| (r.document_path.as_str(), r.span))
            .collect::<Vec<_>>(),
        [("src/bin/tool.rs", qualified)],
        "the library's `load` is referenced exactly at the qualified call"
    );
    assert_eq!(library_refs[0].locality.as_deref(), Some("target_metadata"));

    let binary_refs = store.references_of(&binary).unwrap();
    let plain = tool_call_load_span("    util::load()");
    assert_eq!(
        binary_refs.iter().map(|r| r.span).collect::<Vec<_>>(),
        [plain],
        "the unqualified call attributes to the binary's own `load`"
    );
}

// _(A path that starts with the package name is attributed to the library)_ — without the target
// inventory no twin is known to be the library's, so the qualified call is duplicate-ambiguous and
// attributed to neither `load`.
#[test]
fn package_qualified_path_without_inventory_is_ambiguous() {
    use silent_cartographer::semantic::model::InventoryFailure;

    let mut index = support::rust_fixture_index();
    index.targets = TargetInventory::Unavailable(InventoryFailure::MetadataTimeout);
    let (store, _) = ingest_rust_fixture_with(&index);

    let qualified = tool_call_load_span("libbin::util::load()");
    let ambiguous = store
        .all_discrepancies()
        .unwrap()
        .into_iter()
        .filter(|r| r.outcome == "duplicate_ambiguous" && r.expected_name == "load")
        .map(|r| r.span)
        .collect::<Vec<_>>();
    assert!(
        ambiguous.contains(&Some(qualified)),
        "the qualified call is duplicate-ambiguous: {ambiguous:?}"
    );
    for id in rust_identities_named(&store, "load") {
        let refs = store.references_of(&CanonicalId::from_raw(&id)).unwrap();
        assert!(
            refs.iter().all(|r| r.span != qualified),
            "{id} is not handed the qualified call"
        );
    }
}

// _(Adding a binary changes no other unit's identities)_ — a real rust-analyzer build of a copy of
// the project, then a second binary added and the project rebuilt: every earlier identity is
// byte-identical and the new binary's declarations carry `+bin.second`. Skips explicitly when
// rust-analyzer is not installed.
#[test]
fn adding_a_binary_changes_no_other_identity() {
    use silent_cartographer::commands::collect_rust_sources;
    use silent_cartographer::semantic::SemanticEngine;
    use silent_cartographer::semantic::rust_adapter::RustAdapter;

    let Ok(adapter) = RustAdapter::new("rust-analyzer") else {
        support::tool_present_or_skip(false, "rust-analyzer not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let fixture = support::rust_fixture_root();
    std::fs::copy(fixture.join("Cargo.toml"), root.join("Cargo.toml")).unwrap();
    for rel in support::RUST_FIXTURE_FILES {
        let to = root.join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(fixture.join(rel), to).unwrap();
    }

    let identities = |root: &std::path::Path| -> std::collections::BTreeSet<String> {
        let index = adapter.analyze(root).expect("rust-analyzer indexes the project");
        let mut store = GraphStore::open_in_memory().unwrap();
        ingest(
            &mut store,
            &ws(),
            Some(WS_ROOT),
            &index,
            &collect_rust_sources(root).unwrap(),
        )
        .unwrap();
        ["Config", "load", "fixture", "util", "crate", "main", "a", "b", "common"]
            .iter()
            .flat_map(|name| rust_identities_named(&store, name))
            .collect()
    };

    let before = identities(root);
    std::fs::write(
        root.join("src/bin/second.rs"),
        "mod util {\n    pub struct Config;\n    pub fn load() {}\n}\n\nfn main() {}\n",
    )
    .unwrap();
    let after = identities(root);

    assert!(
        before.is_subset(&after),
        "no earlier identity changed: {before:?} vs {after:?}"
    );
    let added: Vec<&String> = after.difference(&before).collect();
    assert!(
        added.iter().all(|id| id.contains("+bin.second")),
        "only the new binary's declarations are new: {added:?}"
    );
    assert!(
        after.contains("test-ws::libbin+bin.second::util::Config"),
        "the new binary's Config: {after:?}"
    );
}

/// The `libbin` package of a library (`src/lib.rs` loading `util` and `caller`) and a binary `tool`
/// that holds its own `util::load`: the library's `load` and the binary's are one twin group, and the
/// only reference to it sits in the library's `src/caller.rs`.
fn sibling_caller_index() -> (ExtractedIndex, Vec<(String, String)>) {
    let sources = [
        ("src/lib.rs", "pub mod util;\npub mod caller;\n"),
        ("src/util.rs", "pub fn load() {}\n"),
        ("src/caller.rs", "pub fn call() {\n    crate::util::load();\n}\n"),
        ("src/bin/tool.rs", "mod util {\n    pub fn load() {}\n}\n"),
    ];
    let module = |name: &str| Descriptor::new("libbin", vec![DescriptorSegment::new(name, SegmentKind::Module)]);
    let load = Descriptor::new(
        "libbin",
        vec![
            DescriptorSegment::new("util", SegmentKind::Module),
            DescriptorSegment::new("load", SegmentKind::Method),
        ],
    );
    let mut module_util = twin(
        module("util"),
        SymbolKind::Module,
        "src/util.rs",
        SourceRange::new(0, 0, 1, 0),
    );
    module_util
        .occurrences
        .push(group_ref("src/lib.rs", SourceRange::new(0, 8, 0, 12)));
    let mut module_caller = twin(
        module("caller"),
        SymbolKind::Module,
        "src/caller.rs",
        SourceRange::new(0, 0, 3, 0),
    );
    module_caller
        .occurrences
        .push(group_ref("src/lib.rs", SourceRange::new(1, 8, 1, 14)));
    let library_load = twin(
        load.clone(),
        SymbolKind::Function,
        "src/util.rs",
        SourceRange::new(0, 7, 0, 11),
    );
    let binary_load = twin(
        load.clone(),
        SymbolKind::Function,
        "src/bin/tool.rs",
        SourceRange::new(1, 11, 1, 15),
    );
    let call = group_ref("src/caller.rs", SourceRange::new(1, 17, 1, 21));
    let mut index = duplicate_group_index(
        &sources.map(|(path, _)| path),
        vec![module_util, module_caller, library_load, binary_load],
        load,
        vec![call],
    );
    let target = |kind: &str, name: &str, root: &str| BuildTarget {
        package: "libbin".to_string(),
        kind: kind.to_string(),
        name: name.to_string(),
        root: root.to_string(),
        manifest: "Cargo.toml".to_string(),
    };
    index.targets = TargetInventory::Available {
        targets: vec![
            target("lib", "libbin", "src/lib.rs"),
            target("bin", "tool", "src/bin/tool.rs"),
        ],
        manifests: Default::default(),
    };
    let sources = sources
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .to_vec();
    (index, sources)
}

// _(A reference in one duplicate's unit is attributed to it)_ — the call to `load` sits in the
// library's `src/caller.rs`, a sibling of the file defining the library's `load`: no defining document
// or module chain reaches a twin, yet the call's document belongs to exactly the library target and
// one twin is the library's, so the call attributes to it with `unit_membership` locality.
#[test]
fn reference_in_a_sibling_file_of_one_target_attributes_to_that_targets_twin() {
    let (index, sources) = sibling_caller_index();
    let mut store = GraphStore::open_in_memory().unwrap();
    let accounting = ingest(&mut store, &ws(), Some(WS_ROOT), &index, &sources).unwrap();

    assert_eq!(accounting.duplicate_ambiguous, 0);
    let library = store
        .references_of(&CanonicalId::from_raw("test-ws::libbin::util::load"))
        .unwrap();
    assert_eq!(library.len(), 1, "{library:?}");
    assert_eq!(library[0].document_path, "src/caller.rs");
    assert_eq!(library[0].locality.as_deref(), Some("unit_membership"));
    assert!(
        store
            .references_of(&CanonicalId::from_raw("test-ws::libbin+bin.tool::util::load"))
            .unwrap()
            .is_empty()
    );
}

/// A `libbin` index whose `load` is defined in each of `load_docs` (one twin group), with one
/// reference to it in `reference_doc`.
///
/// `modules` lists `(name, definition document)`; each gets a module symbol referenced at every
/// `mod <name>;` declaration in `sources`, which gives the `mod` chain the unit reach follows.
/// `targets` lists `(kind, name, root)`. The reference is the last `load(` in `reference_doc`.
fn unit_rule_index(
    sources: &[(&str, &str)],
    modules: &[(&str, &str)],
    load_docs: &[&str],
    reference_doc: &str,
    targets: &[(&str, &str, &str)],
) -> (ExtractedIndex, Vec<(String, String)>) {
    let text_of = |path: &str| sources.iter().find(|(p, _)| *p == path).unwrap().1;
    let range_of = |path: &str, pos: usize, len: usize| {
        let (line, column) = line_col(text_of(path), pos);
        SourceRange::new(line, column, line, column + len as u32)
    };
    let mut symbols = Vec::new();
    for (name, document) in modules {
        let descriptor = Descriptor::new("libbin", vec![DescriptorSegment::new(*name, SegmentKind::Module)]);
        let lines = text_of(document).lines().count() as u32;
        let mut module = twin(
            descriptor,
            SymbolKind::Module,
            document,
            SourceRange::new(0, 0, lines, 0),
        );
        let declaration = format!("mod {name};");
        for (path, text) in sources {
            if let Some(at) = text.find(&declaration) {
                module
                    .occurrences
                    .push(group_ref(path, range_of(path, at + "mod ".len(), name.len())));
            }
        }
        symbols.push(module);
    }
    let load = Descriptor::new(
        "libbin",
        vec![
            DescriptorSegment::new("util", SegmentKind::Module),
            DescriptorSegment::new("load", SegmentKind::Method),
        ],
    );
    for document in load_docs {
        let at = text_of(document).find("fn load").unwrap() + "fn ".len();
        symbols.push(twin(
            load.clone(),
            SymbolKind::Function,
            document,
            range_of(document, at, "load".len()),
        ));
    }
    let reference_at = text_of(reference_doc).rfind("load(").unwrap();
    let reference = group_ref(reference_doc, range_of(reference_doc, reference_at, "load".len()));
    let mut index = duplicate_group_index(
        &sources.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
        symbols,
        load,
        vec![reference],
    );
    index.targets = TargetInventory::Available {
        targets: targets
            .iter()
            .map(|(kind, name, root)| BuildTarget {
                package: "libbin".to_string(),
                kind: kind.to_string(),
                name: name.to_string(),
                root: root.to_string(),
                manifest: "Cargo.toml".to_string(),
            })
            .collect(),
        manifests: Default::default(),
    };
    let sources = sources
        .iter()
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .collect();
    (index, sources)
}

/// Ingest `index` and assert its one group reference, in `reference_doc`, was recorded
/// duplicate-ambiguous and is stored on no `load` at all.
fn assert_group_reference_is_ambiguous(index: &ExtractedIndex, sources: &[(String, String)], reference_doc: &str) {
    let mut store = GraphStore::open_in_memory().unwrap();
    let accounting = ingest(&mut store, &ws(), Some(WS_ROOT), index, sources).unwrap();

    assert_eq!(accounting.duplicate_ambiguous, 1);
    let ambiguous: Vec<_> = store
        .all_discrepancies()
        .unwrap()
        .into_iter()
        .filter(|row| row.outcome == "duplicate_ambiguous" && row.expected_name == "load")
        .map(|row| row.document_path)
        .collect();
    assert_eq!(ambiguous, [reference_doc]);
    for id in rust_identities_named(&store, "load") {
        let refs = store.references_of(&CanonicalId::from_raw(&id)).unwrap();
        assert!(
            refs.iter().all(|r| r.document_path != reference_doc),
            "{id} is not handed the reference: {refs:?}"
        );
    }
}

// _(A reference outside every duplicate's unit is ambiguous)_ — the library and a binary each define
// `load`, and the call sits in a test target's file: that file belongs to the test's unit, which
// holds neither duplicate, so the call is attributed to neither.
#[test]
fn reference_in_a_unit_holding_no_duplicate_is_ambiguous() {
    let (index, sources) = unit_rule_index(
        &[
            ("src/lib.rs", "pub mod util;\n"),
            ("src/util.rs", "pub fn load() {}\n"),
            ("src/bin/tool.rs", "fn load() {}\nfn main() {}\n"),
            ("tests/it.rs", "fn check() {\n    util::load();\n}\n"),
        ],
        &[("util", "src/util.rs")],
        &["src/util.rs", "src/bin/tool.rs"],
        "tests/it.rs",
        &[
            ("lib", "libbin", "src/lib.rs"),
            ("bin", "tool", "src/bin/tool.rs"),
            ("test", "it", "tests/it.rs"),
        ],
    );
    assert_group_reference_is_ambiguous(&index, &sources, "tests/it.rs");
}

// A reference whose file belongs to one unit that holds two of the duplicates: two library files
// each define `load`, the call sits in a third library file on neither's `mod` chain, and no
// declaration encloses the call with a duplicate in it, so no rule picks between the two.
#[test]
fn reference_in_a_unit_holding_two_duplicates_is_ambiguous() {
    let (index, sources) = unit_rule_index(
        &[
            ("src/lib.rs", "pub mod a;\npub mod b;\npub mod caller;\n"),
            ("src/a.rs", "pub fn load() {}\n"),
            ("src/b.rs", "pub fn load() {}\n"),
            ("src/caller.rs", "pub fn call() {\n    util::load();\n}\n"),
        ],
        &[("a", "src/a.rs"), ("b", "src/b.rs"), ("caller", "src/caller.rs")],
        &["src/a.rs", "src/b.rs"],
        "src/caller.rs",
        &[("lib", "libbin", "src/lib.rs")],
    );
    assert_group_reference_is_ambiguous(&index, &sources, "src/caller.rs");
}

// A reference whose file is compiled into two units: `src/caller.rs` is loaded by both the library
// and the binary, which also holds a `load`, so the file has no single unit and the call is
// attributed to neither duplicate.
#[test]
fn reference_in_a_file_shared_by_two_units_is_ambiguous() {
    let (index, sources) = unit_rule_index(
        &[
            ("src/lib.rs", "pub mod util;\npub mod caller;\n"),
            ("src/util.rs", "pub fn load() {}\n"),
            (
                "src/bin/tool.rs",
                "#[path = \"../caller.rs\"]\nmod caller;\nmod local {\n    pub fn load() {}\n}\n",
            ),
            ("src/caller.rs", "pub fn call() {\n    util::load();\n}\n"),
        ],
        &[("util", "src/util.rs"), ("caller", "src/caller.rs")],
        &["src/util.rs", "src/bin/tool.rs"],
        "src/caller.rs",
        &[("lib", "libbin", "src/lib.rs"), ("bin", "tool", "src/bin/tool.rs")],
    );
    assert_group_reference_is_ambiguous(&index, &sources, "src/caller.rs");
}

// _(Occurrences of duplicated descriptors are never arbitrarily attributed)_ — two binaries each
// define `util::load` and the library defines none: a call written `libbin::util::load()` has no
// library duplicate to name, so it is duplicate-ambiguous even though it sits in a file that
// defines one of the duplicates.
#[test]
fn package_qualified_path_with_duplicates_only_in_binaries_is_ambiguous() {
    let (index, sources) = unit_rule_index(
        &[
            ("src/lib.rs", "pub fn unrelated() {}\n"),
            (
                "src/bin/one.rs",
                "mod util {\n    pub fn load() {}\n}\n\nfn main() {\n    libbin::util::load();\n}\n",
            ),
            (
                "src/bin/two.rs",
                "mod util {\n    pub fn load() {}\n}\n\nfn main() {}\n",
            ),
        ],
        &[],
        &["src/bin/one.rs", "src/bin/two.rs"],
        "src/bin/one.rs",
        &[
            ("lib", "libbin", "src/lib.rs"),
            ("bin", "one", "src/bin/one.rs"),
            ("bin", "two", "src/bin/two.rs"),
        ],
    );
    assert_group_reference_is_ambiguous(&index, &sources, "src/bin/one.rs");
}

// _(Symbol reference resolution)_ — a qualified name that begins with the package's name denotes the
// library's declaration even when a binary declares a nested module of the same name: the library's
// identity matches directly after the workspace, the binary's only by suffix.
#[test]
fn package_qualified_name_resolves_to_the_library_over_a_binary_nested_module() {
    use silent_cartographer::query::resolve::{Resolution, resolve};

    let config = |segments: &[(&str, SegmentKind)]| {
        Descriptor::new(
            "libbin",
            segments
                .iter()
                .map(|(name, kind)| DescriptorSegment::new(*name, *kind))
                .collect(),
        )
    };
    let library = twin(
        config(&[("util", SegmentKind::Module), ("Config", SegmentKind::Type)]),
        SymbolKind::Type,
        "src/lib.rs",
        SourceRange::new(1, 15, 1, 21),
    );
    let binary = twin(
        config(&[
            ("libbin", SegmentKind::Module),
            ("util", SegmentKind::Module),
            ("Config", SegmentKind::Type),
        ]),
        SymbolKind::Type,
        "src/bin/tool.rs",
        SourceRange::new(2, 19, 2, 25),
    );
    let mut index = duplicate_group_index(
        &["src/lib.rs", "src/bin/tool.rs"],
        vec![library, binary],
        config(&[("util", SegmentKind::Module)]),
        Vec::new(),
    );
    index.duplicate_groups.clear();
    index.targets = TargetInventory::Available {
        targets: vec![
            BuildTarget {
                package: "libbin".to_string(),
                kind: "lib".to_string(),
                name: "libbin".to_string(),
                root: "src/lib.rs".to_string(),
                manifest: "Cargo.toml".to_string(),
            },
            BuildTarget {
                package: "libbin".to_string(),
                kind: "bin".to_string(),
                name: "tool".to_string(),
                root: "src/bin/tool.rs".to_string(),
                manifest: "Cargo.toml".to_string(),
            },
        ],
        manifests: Default::default(),
    };
    let sources = vec![
        (
            "src/lib.rs".to_string(),
            "pub mod util {\n    pub struct Config;\n}\n".to_string(),
        ),
        (
            "src/bin/tool.rs".to_string(),
            "mod libbin {\n    pub mod util {\n        pub struct Config;\n    }\n}\nfn main() {}\n".to_string(),
        ),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &sources).unwrap();

    match resolve(&store, "libbin::util::Config").unwrap() {
        Resolution::Unique(row) => assert_eq!(row.canonical_id.as_str(), "test-ws::libbin::util::Config"),
        other => panic!("expected the library's declaration, got {other:?}"),
    }
    match resolve(&store, "util::Config").unwrap() {
        Resolution::Ambiguous(rows) => assert_eq!(rows.len(), 2, "{rows:?}"),
        other => panic!("a name that is no package path stays ambiguous: {other:?}"),
    }
}

/// Every row of the tables the join persists, as sorted debug strings per table.
fn persisted_rows(store: &GraphStore) -> Vec<(&'static str, Vec<String>)> {
    let snapshot = store.read_snapshot().unwrap();
    ["symbols", "occurrences", "edges", "join_discrepancies"]
        .into_iter()
        .map(|table| {
            let mut statement = snapshot.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let columns = statement.column_count();
            let mut rows: Vec<String> = statement
                .query_map([], |row| {
                    (0..columns)
                        .map(|i| row.get::<_, rusqlite::types::Value>(i).map(|v| format!("{v:?}")))
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .map(|cells| cells.join("|"))
                })
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            rows.sort();
            (table, rows)
        })
        .collect()
}

// _(Local occurrence ranges do not reach the join or the store)_ — ingesting an index that carries
// local occurrence ranges persists the same symbols, occurrences, and edges as ingesting it with the
// list emptied.
#[test]
fn local_occurrence_ranges_do_not_change_what_is_persisted() {
    let mut cases: Vec<_> = PYTHON_FIXTURE_INDEXES
        .into_iter()
        .map(|file| {
            (
                support::unresolved_calls_python_index_from(file),
                support::unresolved_calls_python_sources(),
            )
        })
        .collect();
    cases.push((
        support::unresolved_calls_rust_index(),
        support::unresolved_calls_rust_sources(),
    ));
    for (index, sources) in cases {
        assert!(
            !index.local_occurrence_ranges.is_empty(),
            "the fixture index carries local ranges"
        );
        let mut emptied = index.clone();
        emptied.local_occurrence_ranges.clear();

        let ingest_rows = |index: &ExtractedIndex| {
            let mut store = GraphStore::open_in_memory().unwrap();
            ingest(&mut store, &ws(), Some(WS_ROOT), index, &sources).unwrap();
            persisted_rows(&store)
        };
        assert_eq!(ingest_rows(&index), ingest_rows(&emptied));
    }
}

/// Ingest `index` over `sources` into a fresh in-memory store.
fn ingest_into_new_store(index: &ExtractedIndex, sources: &[(String, String)]) -> GraphStore {
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), index, sources).unwrap();
    store
}

/// The Python unresolved-calls fixture stores, one per committed index.
fn unresolved_calls_python_stores() -> Vec<(&'static str, GraphStore)> {
    PYTHON_FIXTURE_INDEXES
        .into_iter()
        .map(|file| {
            let index = support::unresolved_calls_python_index_from(file);
            (
                file,
                ingest_into_new_store(&index, &support::unresolved_calls_python_sources()),
            )
        })
        .collect()
}

fn unresolved_calls_rust_store() -> GraphStore {
    ingest_into_new_store(
        &support::unresolved_calls_rust_index(),
        &support::unresolved_calls_rust_sources(),
    )
}

/// The number of rows in `table`.
fn row_count(store: &GraphStore, table: &str) -> i64 {
    store
        .read_snapshot()
        .unwrap()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
        .unwrap()
}

/// A one-document Python index with no symbols, over `source` at `m.py`.
fn bare_python_index_and_sources(source: &str) -> (ExtractedIndex, Vec<(String, String)>) {
    let mut index = one_doc_index("m.py", Vec::new());
    index.provenance = support::backend_provenance(silent_cartographer::graph::syntax::Language::Python);
    (index, vec![("m.py".to_string(), source.to_string())])
}

// _(A Python attribute call the indexer cannot resolve is recorded)_ — under each indexer, the
// `client.fetch()` call through an unannotated parameter has no occurrence at its name.
#[test]
fn python_attribute_call_the_indexer_cannot_resolve_is_recorded() {
    for (file, store) in unresolved_calls_python_stores() {
        let calls = store.unresolved_calls_named("fetch").unwrap();
        assert_eq!(calls.len(), 1, "{file}: {calls:?}");
        let call = &calls[0];
        let source = &support::unresolved_calls_python_sources()
            .into_iter()
            .find(|(path, _)| *path == call.document_path)
            .unwrap()
            .1;
        assert_eq!(call.document_path, "tests/test_client.py", "{file}");
        assert_eq!(&source[call.span.0..call.span.1], "fetch", "{file}");
        assert_eq!(call.receiver.as_deref(), Some("client"), "{file}");
        assert!(!call.receiver_shortened, "{file}");
        let at = call.line_column.expect("the call has a line and column");
        assert_eq!((at.start.line, at.start.column), (2, 19), "{file}");
        assert_eq!((at.end.line, at.end.column), (2, 24), "{file}");
        assert_eq!(
            call.enclosing_id.as_ref().map(CanonicalId::as_str),
            Some("test-ws::unresolved-calls::tests::test_client::test_fetch"),
            "{file}"
        );
    }
}

// _(A Python plain call with no occurrence is recorded without a receiver)_
#[test]
fn python_plain_call_with_no_occurrence_is_recorded_without_a_receiver() {
    let (index, sources) = bare_python_index_and_sources("def f():\n    g()\n");
    let store = ingest_into_new_store(&index, &sources);

    let calls = store.unresolved_calls_named("g").unwrap();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].receiver, None);
    assert!(!calls[0].receiver_shortened);
}

// A source the analyzer left out of its index has none of its calls resolved, so every call in it is
// recorded.
#[test]
fn calls_in_a_source_missing_from_the_index_are_recorded() {
    let (index, mut sources) = bare_python_index_and_sources("def f():\n    pass\n");
    sources.push(("left_out.py".to_string(), "def g():\n    h()\n".to_string()));
    let store = ingest_into_new_store(&index, &sources);

    let calls = store.unresolved_calls_named("h").unwrap();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].document_path, "left_out.py");
}

// _(A Rust call in code the analyzer does not analyze is recorded)_,
// _(A Rust path call carries its path as receiver)_ — the `#[cfg(any())]` function is never
// analyzed, so its method call and its path call have no occurrence.
#[test]
fn rust_calls_in_unanalyzed_code_are_recorded_with_their_receivers() {
    let store = unresolved_calls_rust_store();

    let render = store.unresolved_calls_named("render").unwrap();
    assert_eq!(render.len(), 1, "{render:?}");
    assert_eq!(render[0].receiver.as_deref(), Some("value"));
    assert_eq!(render[0].line_column.unwrap().start.line, 25);

    let build = store.unresolved_calls_named("build").unwrap();
    assert_eq!(build.len(), 1, "{build:?}");
    assert_eq!(build[0].receiver.as_deref(), Some("Widget"));
    assert_eq!(build[0].line_column.unwrap().start.line, 24);
}

// _(A resolved call is not recorded)_ — the annotated `.fetch()` call and every call the indexers
// resolved are absent; only the calls without an occurrence are recorded.
#[test]
fn resolved_calls_are_not_recorded() {
    for (file, store) in unresolved_calls_python_stores() {
        let fetch = store.unresolved_calls_named("fetch").unwrap();
        assert!(
            fetch.iter().all(|call| call.document_path != "pkg/use.py"),
            "{file}: the annotated call in pkg/use.py is resolved: {fetch:?}"
        );
        for resolved in ["loads", "wrap", "make_helper"] {
            assert!(
                store.unresolved_calls_named(resolved).unwrap().is_empty(),
                "{file}: {resolved}"
            );
        }
        assert_eq!(store.unresolved_calls_named("drain").unwrap().len(), 1, "{file}");
    }

    let store = unresolved_calls_rust_store();
    // `use_widget` calls `Widget::build()` and `widget.render()`, both resolved; only the gated copies
    // (lines 24 and 25) are recorded.
    for name in ["build", "render"] {
        assert_eq!(store.unresolved_calls_named(name).unwrap().len(), 1, "{name}");
    }
}

// _(A call resolved to a local binding is not recorded)_ — the Python parameter is covered by its
// own symbol and the Python local variable and the Rust parameter by local-occurrence ranges.
#[test]
fn calls_resolved_to_local_bindings_are_not_recorded() {
    for (file, store) in unresolved_calls_python_stores() {
        for name in ["callback", "helper"] {
            assert!(store.unresolved_calls_named(name).unwrap().is_empty(), "{file}: {name}");
        }
    }
    assert!(
        unresolved_calls_rust_store()
            .unresolved_calls_named("callback")
            .unwrap()
            .is_empty()
    );
}

// An occurrence the join refuses still shows the indexer resolved the call, so the call is not
// recorded.
#[test]
fn call_whose_name_holds_a_refused_occurrence_is_not_recorded() {
    let source = "fn f() { g(); }\n";
    // A symbol `other` with a reference at the `g` token: the join refuses it as a text mismatch.
    let other = one_occ_symbol(
        "c",
        &[("other", SegmentKind::Term)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(0, 9, 0, 10),
        OccurrenceRole::Reference,
    );
    let src = vec![("m.rs".to_string(), source.to_string())];
    let mut store = GraphStore::open_in_memory().unwrap();
    let accounting = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", vec![other]),
        &src,
    )
    .unwrap();

    assert_eq!(accounting.text_mismatch, 1, "the occurrence is refused");
    assert!(store.unresolved_calls_named("g").unwrap().is_empty());
}

// _(A module-level call attributes to the module)_
#[test]
fn module_level_call_attributes_to_the_module() {
    for (file, store) in unresolved_calls_python_stores() {
        let calls = store.unresolved_calls_named("append").unwrap();
        assert_eq!(calls.len(), 1, "{file}: {calls:?}");
        assert_eq!(
            calls[0].enclosing_id.as_ref().map(CanonicalId::as_str),
            Some("test-ws::unresolved-calls::pkg::use"),
            "{file}"
        );
    }
}

// _(A long receiver is shortened with a marker)_
#[test]
fn long_receiver_is_shortened_and_a_short_one_is_not() {
    let source = support::unresolved_calls_python_sources()
        .into_iter()
        .find(|(path, _)| path == "pkg/use.py")
        .unwrap()
        .1;
    let receiver_start = source.find("wrap(\n").unwrap();
    let expected: String = source[receiver_start..].chars().take(200).collect();

    for (file, store) in unresolved_calls_python_stores() {
        let long = store.unresolved_calls_named("strip").unwrap();
        assert_eq!(long.len(), 1, "{file}");
        assert_eq!(long[0].receiver.as_deref(), Some(expected.as_str()), "{file}");
        assert!(long[0].receiver_shortened, "{file}");

        let short = store.unresolved_calls_named("drain").unwrap();
        assert!(!short[0].receiver_shortened, "{file}");
    }
}

// _(An unresolved call carries line and column)_ — two two-byte characters precede the call on its
// line, so the column counts characters and the byte offsets count bytes.
#[test]
fn unresolved_call_location_counts_characters_in_its_column_and_bytes_in_its_span() {
    let source = "x = \"éé\"; g()\n";
    let (index, sources) = bare_python_index_and_sources(source);
    let store = ingest_into_new_store(&index, &sources);

    let calls = store.unresolved_calls_named("g").unwrap();
    assert_eq!(calls.len(), 1, "{calls:?}");
    let call = &calls[0];
    assert_eq!(&source[call.span.0..call.span.1], "g");
    assert_eq!(call.span.0, "x = \"éé\"; ".len());
    let at = call.line_column.unwrap();
    assert_eq!((at.start.line, at.start.column), (1, 11));
    assert_eq!((at.end.line, at.end.column), (1, 12));
}

/// Three `Widget` definitions sharing one descriptor in `a.rs`, `b.rs`, and `d.rs`, and a reference
/// in `c.rs` that no locality rule settles, so the join records it duplicate-ambiguous.
fn three_way_duplicate_store() -> GraphStore {
    let definition = "struct Widget;\n";
    let reference_source = "fn use_it(_w: Widget) {}\n";
    let twins = ["a.rs", "b.rs", "d.rs"].map(|doc| {
        twin(
            widget_descriptor(),
            SymbolKind::Type,
            doc,
            SourceRange::new(0, 7, 0, 13),
        )
    });
    let at = reference_source.find("Widget").unwrap() as u32;
    let index = duplicate_group_index(
        &["a.rs", "b.rs", "c.rs", "d.rs"],
        twins.to_vec(),
        widget_descriptor(),
        vec![group_ref("c.rs", SourceRange::new(0, at, 0, at + 6))],
    );
    let src = vec![
        ("a.rs".to_string(), definition.to_string()),
        ("b.rs".to_string(), definition.to_string()),
        ("c.rs".to_string(), reference_source.to_string()),
        ("d.rs".to_string(), definition.to_string()),
    ];
    let store = ingest_into_new_store(&index, &src);
    assert_eq!(store.discrepancy_summary().unwrap().total_discrepancies, 1);
    store
}

// _(A duplicate-ambiguous reference records every duplicate)_
#[test]
fn duplicate_ambiguous_reference_links_every_duplicate() {
    let store = three_way_duplicate_store();
    let twins = store.symbols_by_shortname("Widget").unwrap();
    assert_eq!(twins.len(), 3);
    let mut expected: Vec<CanonicalId> = twins.iter().map(|t| t.canonical_id.clone()).collect();
    expected.sort();

    for twin in &twins {
        let uses = store.unconfirmed_uses_of(&twin.canonical_id).unwrap();
        assert_eq!(uses.len(), 1, "{uses:?}");
        assert_eq!(uses[0].discrepancy.outcome, "duplicate_ambiguous");
        assert_eq!(uses[0].discrepancy.document_path, "c.rs");
        assert_eq!(uses[0].candidates, expected);
    }
    assert_eq!(row_count(&store, "discrepancy_symbols"), 3);
}

/// An index over `m.rs` whose symbol `alpha` has one `role` occurrence at the `beta` token of
/// `fn f() { beta(); }`, which the join refuses as a text mismatch.
fn mismatched_alpha(role: OccurrenceRole) -> (ExtractedIndex, Vec<(String, String)>) {
    let alpha = one_occ_symbol(
        "c",
        &[("alpha", SegmentKind::Term)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(0, 9, 0, 13),
        role,
    );
    (
        one_doc_index("m.rs", vec![alpha]),
        vec![("m.rs".to_string(), "fn f() { beta(); }\n".to_string())],
    )
}

// _(A text-mismatch reference records the symbol it names)_
#[test]
fn text_mismatch_reference_links_the_symbol_it_names() {
    let (index, sources) = mismatched_alpha(OccurrenceRole::Reference);
    let store = ingest_into_new_store(&index, &sources);

    let alpha = store.symbols_by_shortname("alpha").unwrap();
    let uses = store.unconfirmed_uses_of(&alpha[0].canonical_id).unwrap();
    assert_eq!(uses.len(), 1, "{uses:?}");
    let refused = &uses[0].discrepancy;
    assert_eq!(refused.outcome, "text_mismatch");
    assert_eq!(refused.expected_name, "alpha");
    assert_eq!(refused.found_text.as_deref(), Some("beta"));
    assert!(uses[0].candidates.is_empty());
}

// _(A refused occurrence of no persisted symbol records none)_ — the only document the symbol
// occurs in was never supplied, so the symbol is not persisted.
#[test]
fn refused_reference_of_an_unpersisted_symbol_links_nothing() {
    let ghost = one_occ_symbol(
        "c",
        &[("ghost", SegmentKind::Term)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        "gone.rs",
        SourceRange::new(0, 0, 0, 5),
        OccurrenceRole::Reference,
    );
    let mut index = one_doc_index("m.rs", vec![ghost]);
    index.documents.push(SourceDocument {
        path: "gone.rs".to_string(),
        encoding: PositionEncoding::Utf8,
    });
    let sources = vec![("m.rs".to_string(), "fn f() {}\n".to_string())];
    let store = ingest_into_new_store(&index, &sources);

    assert!(store.symbols_by_shortname("ghost").unwrap().is_empty());
    assert_eq!(row_count(&store, "join_discrepancies"), 1);
    assert_eq!(row_count(&store, "discrepancy_symbols"), 0);
}

#[test]
fn refused_definition_links_no_symbol() {
    let (index, sources) = mismatched_alpha(OccurrenceRole::Definition);
    let store = ingest_into_new_store(&index, &sources);

    let alpha = store.symbols_by_shortname("alpha").unwrap();
    assert!(store.unconfirmed_uses_of(&alpha[0].canonical_id).unwrap().is_empty());
    assert_eq!(row_count(&store, "join_discrepancies"), 1);
    assert_eq!(row_count(&store, "discrepancy_symbols"), 0);
}

// _(An unreadable occurrence is counted)_ and _(Counts conserve the occurrence total)_ — the
// unreadable occurrence lands in its own bucket beside the readable ones, and every occurrence the
// build processed is counted exactly once.
#[test]
fn an_unreadable_occurrence_is_counted_and_the_counts_conserve() {
    for language in support::LANGUAGES {
        let (index, sources) = support::alpha_with_unreadable_occurrences(language, &[OccurrenceRole::Reference]);
        let readable: usize = index.symbols.iter().map(|symbol| symbol.occurrences.len()).sum();

        let acc = ingest_into_new_store_accounting(&index, &sources);

        assert_eq!(acc.unreadable_position, 1, "{language:?}");
        assert_eq!(
            acc.aligned_total() as usize,
            readable,
            "{language:?}: the readable ones align"
        );
        assert_eq!(
            acc.aligned_total()
                + acc.text_mismatch
                + acc.semantic_only
                + acc.duplicate_ambiguous
                + acc.unreadable_position,
            readable as u64 + 1,
            "{language:?}"
        );
        assert_eq!(acc.total_semantic(), readable as u64 + 1, "{language:?}");
    }
}

// _(An unreadable reference is a discrepancy without a location)_ — the row carries its document and
// the descriptor's terminal name and nothing positional, and names the one symbol it refers to; an
// unreadable definition, and an unreadable reference to a descriptor no symbol carries, name none.
#[test]
fn an_unreadable_occurrence_is_a_discrepancy_without_a_location() {
    for language in support::LANGUAGES {
        let (mut index, sources) = support::alpha_with_unreadable_occurrences(
            language,
            &[OccurrenceRole::Reference, OccurrenceRole::Definition],
        );
        let doc = index.documents[0].path.clone();
        index
            .unreadable_occurrences
            .push(silent_cartographer::semantic::model::UnreadableOccurrence {
                document_path: doc.clone(),
                descriptor: Descriptor::new("poscrate", vec![DescriptorSegment::new("ghost", SegmentKind::Term)]),
                role: OccurrenceRole::Reference,
            });
        let store = ingest_into_new_store(&index, &sources);

        let rows = store.all_discrepancies().unwrap();
        assert_eq!(rows.len(), 3, "{language:?}: {rows:?}");
        for row in &rows {
            assert_eq!(row.outcome, "unreadable_position", "{language:?}");
            assert_eq!(row.document_path, doc, "{language:?}");
            assert_eq!(row.span, None, "{language:?}");
            assert_eq!(row.line_column, None, "{language:?}");
            assert_eq!(row.found_text, None, "{language:?}");
        }
        let mut names: Vec<&str> = rows.iter().map(|row| row.expected_name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["alpha", "alpha", "ghost"], "{language:?}");

        let alpha = store.symbols_by_shortname("alpha").unwrap();
        let uses = store.unconfirmed_uses_of(&alpha[0].canonical_id).unwrap();
        assert_eq!(uses.len(), 1, "{language:?}: only the reference links: {uses:?}");
        assert_eq!(uses[0].discrepancy.outcome, "unreadable_position", "{language:?}");
        assert_eq!(
            row_count(&store, "discrepancy_symbols"),
            1,
            "{language:?}: the definition and the unmatched descriptor link nothing"
        );
    }
}

// _(Builds wholly supersede prior derived state)_ — a rebuild after the unresolved call and the
// refused reference are gone leaves neither a recorded call nor a link.
#[test]
fn rebuild_supersedes_unresolved_calls_and_discrepancy_links() {
    let (mut index, mut sources) = mismatched_alpha(OccurrenceRole::Reference);
    sources[0].1 = "fn f() { beta(); g(); }\n".to_string();
    let mut store = ingest_into_new_store(&index, &sources);
    assert_eq!(store.unresolved_calls_named("g").unwrap().len(), 1);
    assert_eq!(row_count(&store, "discrepancy_symbols"), 1);

    index.symbols.clear();
    sources[0].1 = "fn f() {}\n".to_string();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &sources).unwrap();

    assert!(store.unresolved_calls_named("g").unwrap().is_empty());
    assert_eq!(row_count(&store, "unresolved_calls"), 0);
    assert_eq!(row_count(&store, "discrepancy_symbols"), 0);
}

// --- Override edges (`overrides`) ---------------------------------------------------------------

/// The fixture identity at `path` below the method-overrides package; a path starting with `+`
/// names a unit-marked package (`+shared::...`).
fn mo_id(path: &str) -> CanonicalId {
    let separator = if path.starts_with('+') { "" } else { "::" };
    CanonicalId::from_raw(format!("test-ws::method-overrides{separator}{path}"))
}

/// `path` as the targets of `overrides` edges from the fixture method at `path` read, relative to
/// the method-overrides package.
fn override_targets(store: &GraphStore, path: &str) -> Vec<String> {
    store
        .edge_targets(EdgeKind::Overrides, &mo_id(path))
        .unwrap()
        .iter()
        .map(|id| {
            let relative = id.as_str().strip_prefix("test-ws::method-overrides").unwrap();
            relative.strip_prefix("::").unwrap_or(relative).to_string()
        })
        .collect()
}

fn override_sources_of(store: &GraphStore, path: &str) -> Vec<CanonicalId> {
    store.edge_sources(EdgeKind::Overrides, &mo_id(path)).unwrap()
}

/// The method-overrides Python fixture stores, one per committed index.
fn method_overrides_python_stores() -> Vec<(&'static str, GraphStore)> {
    PYTHON_FIXTURE_INDEXES
        .into_iter()
        .map(|file| {
            let index = support::method_overrides_python_index_from(file);
            (
                file,
                ingest_into_new_store(&index, &support::method_overrides_python_sources()),
            )
        })
        .collect()
}

fn method_overrides_rust_store() -> GraphStore {
    ingest_into_new_store(
        &support::method_overrides_rust_index(),
        &support::method_overrides_rust_sources(),
    )
}

/// Assert, under each Python index, that the method at `from` overrides exactly `to`.
fn assert_python_overrides(from: &str, to: &[&str]) {
    for (file, store) in method_overrides_python_stores() {
        assert_eq!(override_targets(&store, from), to, "{file}: {from}");
    }
}

// _(A Python method overrides its base's method)_
#[test]
fn python_method_overrides_its_base_method() {
    assert_python_overrides("pkg::plain::PlainChild::speak", &["pkg::plain::PlainBase::speak"]);
}

// _(A Python override skips a base that does not declare the method)_
#[test]
fn python_override_skips_a_base_that_does_not_declare_the_method() {
    assert_python_overrides("pkg::chain::C2::m", &["pkg::chain::A2::m"]);
}

// _(A Python override links to its nearest ancestor only)_
#[test]
fn python_override_links_to_its_nearest_ancestor_only() {
    assert_python_overrides("pkg::chain::C3::m", &["pkg::chain::B3::m"]);
    assert_python_overrides("pkg::chain::B3::m", &["pkg::chain::A3::m"]);
}

// _(A Python override of several bases links to each)_
#[test]
fn python_override_of_several_bases_links_to_each() {
    assert_python_overrides("pkg::multi::E::m", &["pkg::multi::X::m", "pkg::multi::Y::m"]);
}

// _(A Python base in another module)_
#[test]
fn python_base_in_another_module() {
    assert_python_overrides("pkg::imported_child::Derived::m", &["pkg::imported_base::Origin::m"]);
}

// _(A Python decorated override)_
#[test]
fn python_decorated_override() {
    for name in ["prop", "make", "util"] {
        assert_python_overrides(
            &format!("pkg::decorated::DecoratedChild::{name}"),
            &[&format!("pkg::decorated::DecoratedBase::{name}")],
        );
    }
}

// _(A Python method shadowing a base attribute is not an override)_
#[test]
fn python_method_shadowing_a_base_attribute_is_not_an_override() {
    assert_python_overrides("pkg::shadow::MethodChild::x", &[]);
}

// _(A Python class with no declared base has no override)_
#[test]
fn python_class_with_no_declared_base_has_no_override() {
    assert_python_overrides("pkg::unrelated::Loner::run", &[]);
    assert_python_overrides("pkg::unrelated::Stranger::run", &[]);
}

// A diamond: `C(B)` declares `m`, `B(P, Q)` does not, and `P` and `Q` both do.
#[test]
fn python_diamond_links_to_each_declaring_ancestor_once() {
    assert_python_overrides(
        "pkg::diamond::DiaC::m",
        &["pkg::diamond::DiaP::m", "pkg::diamond::DiaQ::m"],
    );
}

// _(A class attribute in a middle class stops the lookup)_
#[test]
fn python_class_attribute_in_a_middle_class_stops_the_lookup() {
    assert_python_overrides("pkg::assigned_middle::AssignLeaf::m", &[]);
}

// _(An annotation with no value does not stop the lookup)_
#[test]
fn python_annotation_with_no_value_does_not_stop_the_lookup() {
    assert_python_overrides(
        "pkg::annotated_middle::AnnotLeaf::m",
        &["pkg::annotated_middle::AnnotRoot::m"],
    );
}

// _(A private Python name is not an override)_
#[test]
fn python_private_name_is_not_an_override() {
    assert_python_overrides("pkg::private::PrivChild::__m", &[]);
    assert_python_overrides("pkg::private::PrivChild::__eq__", &["pkg::private::PrivBase::__eq__"]);
    for (file, store) in method_overrides_python_stores() {
        assert!(
            override_sources_of(&store, "pkg::private::PrivBase::__m").is_empty(),
            "{file}: nothing overrides the base's private name"
        );
    }
}

// _(A Python property's accessors each link)_ — ty-scip reports each accessor as its own definition;
// scip-python reports one.
#[test]
fn python_property_accessors_each_link() {
    let mut stores = method_overrides_python_stores().into_iter();
    let (_, scip_python) = stores.next().unwrap();
    let (_, ty_scip) = stores.next().unwrap();
    assert_eq!(
        override_targets(&scip_python, "pkg::props::SizedChild::size"),
        ["pkg::props::SizedBase::size"]
    );
    for child in ["pkg::props::SizedChild::size#0", "pkg::props::SizedChild::size#1"] {
        assert_eq!(
            override_targets(&ty_scip, child),
            ["pkg::props::SizedBase::size#0", "pkg::props::SizedBase::size#1"],
            "{child}"
        );
    }
}

// _(A method of an external base or trait is not a target)_
#[test]
fn method_of_an_external_base_or_trait_is_not_a_target() {
    assert_python_overrides("pkg::stdlib::Worker::run", &[]);
    assert_python_overrides("pkg::stdlib::Lookup::__getitem__", &[]);
    let store = method_overrides_rust_store();
    assert_eq!(
        override_targets(&store, "impls::impl::Widget::Req::req"),
        ["traits::Req::req"],
        "the control impl links"
    );
    assert!(override_targets(&store, "widget::impl::Widget::Display::fmt").is_empty());
}

// _(A Rust impl method overrides a required trait item)_
#[test]
fn rust_impl_method_overrides_a_required_trait_item() {
    let store = method_overrides_rust_store();
    for implementer in ["Widget", "Gadget"] {
        assert_eq!(
            override_targets(&store, &format!("impls::impl::{implementer}::Req::req")),
            ["traits::Req::req"]
        );
    }
}

// _(A Rust impl method overrides a default trait item)_ — only the impl that declares `dm` links.
#[test]
fn rust_impl_method_overrides_a_default_trait_item() {
    let store = method_overrides_rust_store();
    assert_eq!(
        override_targets(&store, "impls::impl::Widget::Dflt::dm"),
        ["traits::Dflt::dm"]
    );
    let default_overrides = store
        .edge_sources(EdgeKind::Overrides, &mo_id("traits::Dflt::dm"))
        .unwrap();
    assert_eq!(default_overrides, [mo_id("impls::impl::Widget::Dflt::dm")]);
}

// _(A Rust blanket impl method overrides its trait item)_
#[test]
fn rust_blanket_impl_method_overrides_its_trait_item() {
    let store = method_overrides_rust_store();
    assert_eq!(override_targets(&store, "impls::impl::T::Tr::tr"), ["traits::Tr::tr"]);
}

// _(A Rust impl for a reference type overrides its trait item)_ — the fixture's trait is `Edge`, so
// the two impls do not overlap the `Tr` blanket impl.
#[test]
fn rust_impl_for_a_reference_or_tuple_type_overrides_its_trait_item() {
    let store = method_overrides_rust_store();
    for implementer in ["&Widget", "(u8, u8)"] {
        assert_eq!(
            override_targets(&store, &format!("impls::impl::{implementer}::Edge::edge")),
            ["traits::Edge::edge"],
            "{implementer}"
        );
    }
}

// _(A Rust inherent method is not an override)_
#[test]
fn rust_inherent_method_is_not_an_override() {
    let store = method_overrides_rust_store();
    assert_eq!(
        override_targets(&store, "impls::impl::Widget::Named::name"),
        ["traits::Named::name"]
    );
    assert!(override_targets(&store, "widget::impl::Widget::name").is_empty());
}

// _(A Rust file in several build units links its shared identities)_
#[test]
fn rust_file_in_several_build_units_links_its_shared_identities() {
    let store = method_overrides_rust_store();
    assert_eq!(
        override_targets(&store, "+shared::shared::impl::SharedType::SharedTr::shared"),
        ["+shared::shared::SharedTr::shared"]
    );
}

// _(A trait in another document is reached through its use in the impl header)_
#[test]
fn rust_trait_in_another_document_is_reached_through_the_impl_header() {
    let store = method_overrides_rust_store();
    assert_eq!(
        override_targets(&store, "impls::impl::Gadget::Remote::remote"),
        ["traits::Remote::remote"]
    );
}

// _(A macro-generated method has no edge)_
#[test]
fn macro_generated_method_has_no_edge() {
    let store = method_overrides_rust_store();
    assert!(override_sources_of(&store, "traits::Made::made").is_empty());
}

// _(A macro-generated impl has no edge)_
#[test]
fn macro_generated_impl_has_no_edge() {
    let store = method_overrides_rust_store();
    assert!(store.symbol(&mo_id("traits::Generated::generated")).unwrap().is_some());
    assert!(override_sources_of(&store, "traits::Generated::generated").is_empty());
    let edges = store.edges(EdgeKind::Overrides).unwrap();
    assert!(!edges.is_empty());
    assert!(edges.iter().all(|(source, _)| !source.as_str().contains("Generated")));
}

// Occurrence order is not an input: reversing every symbol's occurrences and the symbol order
// persists the same `overrides` edges.
#[test]
fn overrides_do_not_depend_on_occurrence_order() {
    let index = support::method_overrides_rust_index();
    let mut reversed = index.clone();
    reversed.symbols.reverse();
    for symbol in &mut reversed.symbols {
        symbol.occurrences.reverse();
    }
    let sources = support::method_overrides_rust_sources();
    let forward = ingest_into_new_store(&index, &sources)
        .edges(EdgeKind::Overrides)
        .unwrap();
    let backward = ingest_into_new_store(&reversed, &sources)
        .edges(EdgeKind::Overrides)
        .unwrap();
    assert!(!forward.is_empty());
    assert_eq!(forward, backward);
}

/// One trait method named `hi` and an impl of the trait declaring `hi`, as a hand-built Rust index
/// over `source`. `trait_references` are the traits the impl header's name token is a reference of;
/// `impl_method_symbols` are the symbols that define the impl's `hi`.
fn rust_impl_index(source: &str, trait_references: &[&str], impl_method_symbols: &[&str]) -> ExtractedIndex {
    let header = source.find("impl ").unwrap();
    let header_name = header + source[header..].find("Greet").unwrap();
    let impl_method = source.rfind("hi").unwrap();
    let mut symbols = Vec::new();
    for module in ["a", "b"] {
        let trait_start = source.find(&format!("mod {module} ")).unwrap();
        let trait_name = trait_start + source[trait_start..].find("Greet").unwrap();
        let method = trait_start + source[trait_start..].find("hi").unwrap();
        let mut trait_occurrences = vec![(trait_name, 5, OccurrenceRole::Definition)];
        if trait_references.contains(&module) {
            trait_occurrences.push((header_name, 5, OccurrenceRole::Reference));
        }
        symbols.push(sym_multi(
            "c",
            &[(module, SegmentKind::Module), ("Greet", SegmentKind::Type)],
            SymbolKind::Trait,
            SymbolClass::InWorkspace,
            "m.rs",
            &trait_occurrences,
            source,
        ));
        symbols.push(sym_multi(
            "c",
            &[
                (module, SegmentKind::Module),
                ("Greet", SegmentKind::Type),
                ("hi", SegmentKind::Method),
            ],
            SymbolKind::Method,
            SymbolClass::InWorkspace,
            "m.rs",
            &[(method, 2, OccurrenceRole::Definition)],
            source,
        ));
    }
    let person = source.find("Person").unwrap();
    symbols.push(sym_multi(
        "c",
        &[("Person", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        &[(person, 6, OccurrenceRole::Definition)],
        source,
    ));
    for owner in impl_method_symbols {
        symbols.push(sym_multi(
            "c",
            &[
                ("impl", SegmentKind::Type),
                ("Person", SegmentKind::Type),
                (owner, SegmentKind::Type),
                ("hi", SegmentKind::Method),
            ],
            SymbolKind::Method,
            SymbolClass::InWorkspace,
            "m.rs",
            &[(impl_method, 2, OccurrenceRole::Definition)],
            source,
        ));
    }
    one_doc_index("m.rs", symbols)
}

const AMBIGUITY_SOURCE: &str = "\
mod a { pub trait Greet { fn hi(&self); } }
mod b { pub trait Greet { fn hi(&self); } }
struct Person;
impl a::Greet for Person { fn hi(&self) {} }
";

fn overrides_of_hand_built(index: &ExtractedIndex) -> Vec<(CanonicalId, CanonicalId)> {
    let sources = vec![("m.rs".to_string(), AMBIGUITY_SOURCE.to_string())];
    ingest_into_new_store(index, &sources)
        .edges(EdgeKind::Overrides)
        .unwrap()
}

// _(A trait name that resolves to several symbols makes no edge)_ — with the header's trait name
// aligned to one trait the impl method links; aligned to two, no edge is persisted.
#[test]
fn trait_name_that_resolves_to_several_symbols_makes_no_edge() {
    let control = overrides_of_hand_built(&rust_impl_index(AMBIGUITY_SOURCE, &["a"], &["Greet"]));
    assert_eq!(control.len(), 1, "the control impl links: {control:?}");

    let ambiguous = overrides_of_hand_built(&rust_impl_index(AMBIGUITY_SOURCE, &["a", "b"], &["Greet"]));
    assert!(ambiguous.is_empty(), "{ambiguous:?}");
}

// A Python base-class name token that resolves to several symbols makes no edge through that base:
// two same-named classes both declare `m`, and the subclass's base token is aligned to the first
// alone (the control) or to both.
#[test]
fn python_base_name_that_resolves_to_several_symbols_makes_no_edge() {
    let source = "\
class P:
    def m(self): pass
class P:
    def m(self): pass
class S(P):
    def m(self): pass
";
    let class = |module: &str, name: &str, occurrences: Vec<ExtractedOccurrence>| ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "ambig",
            vec![
                DescriptorSegment::new(module, SegmentKind::Module),
                DescriptorSegment::new(name, SegmentKind::Type),
            ],
        )),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        occurrences,
    };
    let method = |module: &str, owner: &str, line: u32| ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "ambig",
            vec![
                DescriptorSegment::new(module, SegmentKind::Module),
                DescriptorSegment::new(owner, SegmentKind::Type),
                DescriptorSegment::new("m", SegmentKind::Method),
            ],
        )),
        kind: SymbolKind::Method,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", line, 8, 9, OccurrenceRole::Definition)],
    };
    let build = |second_base: bool| {
        let mut first = vec![py_occ("m.py", 0, 6, 7, OccurrenceRole::Definition)];
        first.push(py_occ("m.py", 4, 8, 9, OccurrenceRole::Reference));
        let mut second = vec![py_occ("m.py", 2, 6, 7, OccurrenceRole::Definition)];
        if second_base {
            second.push(py_occ("m.py", 4, 8, 9, OccurrenceRole::Reference));
        }
        let sub = class("c", "S", vec![py_occ("m.py", 4, 6, 7, OccurrenceRole::Definition)]);
        let index = py_synthetic_index(vec![
            class("a", "P", first),
            class("b", "P", second),
            sub,
            method("a", "P", 1),
            method("b", "P", 3),
            method("c", "S", 5),
        ]);
        let sources = vec![("m.py".to_string(), source.to_string())];
        ingest_into_new_store(&index, &sources)
            .edges(EdgeKind::Overrides)
            .unwrap()
    };

    let control = build(false);
    assert_eq!(control.len(), 1, "the control subclass links: {control:?}");
    let ambiguous = build(true);
    assert!(ambiguous.is_empty(), "{ambiguous:?}");
}

// _(A trait name that resolves to several symbols makes no edge)_ — a method definition location
// holding two symbols yields no edge from that method.
#[test]
fn ambiguous_method_definition_location_makes_no_edge() {
    let ambiguous = overrides_of_hand_built(&rust_impl_index(AMBIGUITY_SOURCE, &["a"], &["Greet", "Other"]));
    assert!(ambiguous.is_empty(), "{ambiguous:?}");
}

// A Python class cycle reachable through `type_hierarchy` edges ends the pass: `A(B)` declares `m`,
// `B(A)` does not, and `C(B)` declares `m`.
#[test]
fn python_class_cycle_ends_the_override_pass() {
    let source = "\
class A(B):
    def m(self): pass
class B(A):
    pass
class C(B):
    def m(self): pass
";
    let class = |name: &str, occurrences: Vec<ExtractedOccurrence>| ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "cycle",
            vec![DescriptorSegment::new(name, SegmentKind::Type)],
        )),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        occurrences,
    };
    let method = |owner: &str, line: u32| ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "cycle",
            vec![
                DescriptorSegment::new(owner, SegmentKind::Type),
                DescriptorSegment::new("m", SegmentKind::Method),
            ],
        )),
        kind: SymbolKind::Method,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", line, 8, 9, OccurrenceRole::Definition)],
    };
    let a = class(
        "A",
        vec![
            py_occ("m.py", 0, 6, 7, OccurrenceRole::Definition),
            py_occ("m.py", 2, 8, 9, OccurrenceRole::Reference),
        ],
    );
    let b = class(
        "B",
        vec![
            py_occ("m.py", 2, 6, 7, OccurrenceRole::Definition),
            py_occ("m.py", 0, 8, 9, OccurrenceRole::Reference),
            py_occ("m.py", 4, 8, 9, OccurrenceRole::Reference),
        ],
    );
    let c = class("C", vec![py_occ("m.py", 4, 6, 7, OccurrenceRole::Definition)]);
    let index = py_synthetic_index(vec![a, b, c, method("A", 1), method("C", 5)]);
    let sources = vec![("m.py".to_string(), source.to_string())];
    let store = ingest_into_new_store(&index, &sources);

    let cyc = |path: &[(&str, SegmentKind)]| id_of_pkg("cycle", path);
    let a_m = cyc(&[("A", SegmentKind::Type), ("m", SegmentKind::Method)]);
    let c_m = cyc(&[("C", SegmentKind::Type), ("m", SegmentKind::Method)]);
    assert_eq!(
        store.edges(EdgeKind::TypeHierarchy).unwrap().len(),
        3,
        "the cycle is present"
    );
    assert_eq!(store.edges(EdgeKind::Overrides).unwrap(), vec![(c_m, a_m)]);
}

// The `overrides` edges between methods that both Python indexes report with one definition are the
// same under the two indexes.
#[test]
fn python_indexes_agree_on_overrides_between_shared_methods() {
    let mut stores = method_overrides_python_stores().into_iter();
    let (_, scip_python) = stores.next().unwrap();
    let (_, ty_scip) = stores.next().unwrap();
    let shared_edges = |from: &GraphStore, other: &GraphStore| -> Vec<(CanonicalId, CanonicalId)> {
        from.edges(EdgeKind::Overrides)
            .unwrap()
            .into_iter()
            .filter(|(a, b)| {
                [a, b]
                    .iter()
                    .all(|id| other.symbol(id).unwrap().is_some_and(|row| row.kind == "method"))
            })
            .collect()
    };
    let from_scip_python = shared_edges(&scip_python, &ty_scip);
    assert!(from_scip_python.len() >= 12, "{from_scip_python:?}");
    assert_eq!(from_scip_python, shared_edges(&ty_scip, &scip_python));
}

// _(Builds wholly supersede prior derived state)_ — the rebuilt sources drop `PlainChild`'s base from
// its header while the index still carries the base's occurrence, which no longer aligns. The
// subclass's `overrides` edge is gone and an unrelated one stays.
#[test]
fn rebuild_supersedes_override_edges() {
    for (file, mut store) in method_overrides_python_stores() {
        let before = override_targets(&store, "pkg::plain::PlainChild::speak");
        assert_eq!(before, ["pkg::plain::PlainBase::speak"], "{file}");

        let index = support::method_overrides_python_index_from(file);
        let mut sources = support::method_overrides_python_sources();
        let plain = sources.iter_mut().find(|(path, _)| path == "pkg/plain.py").unwrap();
        plain.1 = plain
            .1
            .replace("class PlainChild(PlainBase):", "class PlainChild:           ");
        ingest(&mut store, &ws(), Some(WS_ROOT), &index, &sources).unwrap();

        assert!(
            override_targets(&store, "pkg::plain::PlainChild::speak").is_empty(),
            "{file}"
        );
        assert_eq!(
            override_targets(&store, "pkg::chain::C3::m"),
            ["pkg::chain::B3::m"],
            "{file}: an unrelated edge is rebuilt"
        );
    }
}

/// The `overrides` edges of `store` as sorted (source, target) pairs relative to the
/// method-overrides package.
fn override_edge_paths(store: &GraphStore) -> Vec<(String, String)> {
    let relative = |id: &CanonicalId| {
        let path = id.as_str().strip_prefix("test-ws::method-overrides").unwrap();
        path.strip_prefix("::").unwrap_or(path).to_string()
    };
    let mut edges: Vec<_> = store
        .edges(EdgeKind::Overrides)
        .unwrap()
        .iter()
        .map(|(from, to)| (relative(from), relative(to)))
        .collect();
    edges.sort();
    edges
}

fn expected_edges(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut edges: Vec<_> = pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    edges.sort();
    edges
}

// The complete set of `overrides` edges of the Python fixture, under each index: a method that no
// scenario names (here `PrivChild.call_private`) is in the set when the rule links it, and a method
// the rule excludes is not.
#[test]
fn python_fixture_has_exactly_the_expected_override_edges() {
    let shared = [
        ("pkg::plain::PlainChild::speak", "pkg::plain::PlainBase::speak"),
        ("pkg::chain::B3::m", "pkg::chain::A3::m"),
        ("pkg::chain::C3::m", "pkg::chain::B3::m"),
        ("pkg::chain::C2::m", "pkg::chain::A2::m"),
        ("pkg::multi::E::m", "pkg::multi::X::m"),
        ("pkg::multi::E::m", "pkg::multi::Y::m"),
        ("pkg::diamond::DiaC::m", "pkg::diamond::DiaP::m"),
        ("pkg::diamond::DiaC::m", "pkg::diamond::DiaQ::m"),
        (
            "pkg::decorated::DecoratedChild::prop",
            "pkg::decorated::DecoratedBase::prop",
        ),
        (
            "pkg::decorated::DecoratedChild::make",
            "pkg::decorated::DecoratedBase::make",
        ),
        (
            "pkg::decorated::DecoratedChild::util",
            "pkg::decorated::DecoratedBase::util",
        ),
        ("pkg::imported_child::Derived::m", "pkg::imported_base::Origin::m"),
        (
            "pkg::annotated_middle::AnnotLeaf::m",
            "pkg::annotated_middle::AnnotRoot::m",
        ),
        ("pkg::private::PrivChild::__eq__", "pkg::private::PrivBase::__eq__"),
        (
            "pkg::private::PrivChild::call_private",
            "pkg::private::PrivBase::call_private",
        ),
    ];
    let scip_python_props = [("pkg::props::SizedChild::size", "pkg::props::SizedBase::size")];
    let ty_scip_props = [
        ("pkg::props::SizedChild::size#0", "pkg::props::SizedBase::size#0"),
        ("pkg::props::SizedChild::size#0", "pkg::props::SizedBase::size#1"),
        ("pkg::props::SizedChild::size#1", "pkg::props::SizedBase::size#0"),
        ("pkg::props::SizedChild::size#1", "pkg::props::SizedBase::size#1"),
    ];
    for (file, store) in method_overrides_python_stores() {
        let props: &[(&str, &str)] = if file == "index.scip" {
            &scip_python_props
        } else {
            &ty_scip_props
        };
        let expected = expected_edges(&[&shared[..], props].concat());
        assert_eq!(override_edge_paths(&store), expected, "{file}");
    }
}

// The complete set of `overrides` edges of the Rust fixture.
#[test]
fn rust_fixture_has_exactly_the_expected_override_edges() {
    let expected = expected_edges(&[
        ("impls::impl::Widget::Req::req", "traits::Req::req"),
        ("impls::impl::Gadget::Req::req", "traits::Req::req"),
        ("impls::impl::Widget::Dflt::dm", "traits::Dflt::dm"),
        ("impls::impl::Widget::Named::name", "traits::Named::name"),
        ("impls::impl::T::Tr::tr", "traits::Tr::tr"),
        ("impls::impl::&Widget::Edge::edge", "traits::Edge::edge"),
        ("impls::impl::(u8, u8)::Edge::edge", "traits::Edge::edge"),
        ("impls::impl::Gadget::Remote::remote", "traits::Remote::remote"),
        (
            "+shared::shared::impl::SharedType::SharedTr::shared",
            "+shared::shared::SharedTr::shared",
        ),
    ]);
    assert_eq!(override_edge_paths(&method_overrides_rust_store()), expected);
}

// A Python method whose definition location holds two symbols yields no edge from either; with one
// symbol at that location (the control) the method links to its base's method.
#[test]
fn python_method_definition_location_holding_several_symbols_makes_no_edge() {
    let source = "\
class P:
    def m(self): pass
class S(P):
    def m(self): pass
";
    let class = |module: &str, name: &str, occurrences: Vec<ExtractedOccurrence>| ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "ambig",
            vec![
                DescriptorSegment::new(module, SegmentKind::Module),
                DescriptorSegment::new(name, SegmentKind::Type),
            ],
        )),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        occurrences,
    };
    let method = |module: &str, owner: &str, line: u32| ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "ambig",
            vec![
                DescriptorSegment::new(module, SegmentKind::Module),
                DescriptorSegment::new(owner, SegmentKind::Type),
                DescriptorSegment::new("m", SegmentKind::Method),
            ],
        )),
        kind: SymbolKind::Method,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", line, 8, 9, OccurrenceRole::Definition)],
    };
    let build = |both_symbols: bool| {
        let mut symbols = vec![
            class(
                "a",
                "P",
                vec![
                    py_occ("m.py", 0, 6, 7, OccurrenceRole::Definition),
                    py_occ("m.py", 2, 8, 9, OccurrenceRole::Reference),
                ],
            ),
            class("c", "S", vec![py_occ("m.py", 2, 6, 7, OccurrenceRole::Definition)]),
            method("a", "P", 1),
            method("c", "S", 3),
        ];
        // The second symbol is a different method the indexer also anchored at `S.m`.
        if both_symbols {
            symbols.push(method("d", "S", 3));
        }
        let sources = vec![("m.py".to_string(), source.to_string())];
        ingest_into_new_store(&py_synthetic_index(symbols), &sources)
            .edges(EdgeKind::Overrides)
            .unwrap()
    };

    let control = build(false);
    assert_eq!(control.len(), 1, "the control method links: {control:?}");
    let ambiguous = build(true);
    assert!(ambiguous.is_empty(), "{ambiguous:?}");
}

// _(Scenario: Python base class produces an edge — dotted base)_ — a base spelled as a dotted name
// (`pkg.Base`) yields the same `type_hierarchy` edge as a bare base, resolved through the aligned
// occurrence at the terminal name token.
#[test]
fn python_dotted_base_class_produces_type_hierarchy_edge() {
    let source = "class Base:\n    pass\n\n\nclass A(pkg.Base):\n    pass\n\n\nclass B(Base):\n    pass\n";
    let class = |name: &str, occurrences: Vec<ExtractedOccurrence>| ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new(name, SegmentKind::Type),
            ],
        )),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        occurrences,
    };
    let symbols = vec![
        class(
            "Base",
            vec![
                py_occ("m.py", 0, 6, 10, OccurrenceRole::Definition),
                // The terminal token of `pkg.Base` in A's header, and the bare `Base` in B's.
                py_occ("m.py", 4, 12, 16, OccurrenceRole::Reference),
                py_occ("m.py", 8, 8, 12, OccurrenceRole::Reference),
            ],
        ),
        class("A", vec![py_occ("m.py", 4, 6, 7, OccurrenceRole::Definition)]),
        class("B", vec![py_occ("m.py", 8, 6, 7, OccurrenceRole::Definition)]),
    ];
    let store = ingest_into_new_store(
        &py_synthetic_index(symbols),
        &[("m.py".to_string(), source.to_string())],
    );

    let id = |name: &str| id_of_pkg("synthetic", &[("m", SegmentKind::Module), (name, SegmentKind::Type)]);
    let mut edges = store.edges(EdgeKind::TypeHierarchy).unwrap();
    edges.sort();
    let mut expected = vec![(id("A"), id("Base")), (id("B"), id("Base"))];
    expected.sort();
    assert_eq!(edges, expected, "the dotted base and the bare base each yield an edge");
}

/// A file module `name`: defined by the whole of `doc` (whose source is `doc_source`) and declared
/// by `mod name;` in `parent_doc` (whose source is `parent_source`).
fn file_module(name: &str, doc: &str, doc_source: &str, parent_doc: &str, parent_source: &str) -> ExtractedSymbol {
    let declaration = parent_source
        .find(&format!("mod {name};"))
        .expect("the module declaration is present")
        + "mod ".len();
    let (line, col) = line_col(parent_source, declaration);
    ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "c",
            vec![DescriptorSegment::new(name, SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            ExtractedOccurrence {
                document_path: doc.to_string(),
                range: SourceRange::new(0, 0, doc_source.matches('\n').count() as u32, 0),
                role: OccurrenceRole::Definition,
            },
            ExtractedOccurrence {
                document_path: parent_doc.to_string(),
                range: SourceRange::new(line, col, line, col + name.len() as u32),
                role: OccurrenceRole::Reference,
            },
        ],
    }
}

// _(Per-symbol test classification — configuration gate is `cfg(test)` alone)_ — a module carrying
// any other attribute (a feature gate, `macro_use`, `cfg(not(test))`) is not test code, so the
// symbols of its document read back non-test; the `#[cfg(test)]` module beside them is the control.
#[test]
fn only_cfg_test_gates_a_module_as_test_configuration() {
    let lib_source = "\
#[cfg(feature = \"x\")]
mod net;
#[macro_use]
mod m;
#[cfg(not(test))]
mod prod;
#[cfg(test)]
mod gated;
";
    let helper_sources = [
        ("net", "src/net.rs", "pub fn net_helper() {}\n", "net_helper"),
        ("m", "src/m.rs", "pub fn m_helper() {}\n", "m_helper"),
        ("prod", "src/prod.rs", "pub fn prod_helper() {}\n", "prod_helper"),
        ("gated", "src/gated.rs", "pub fn gated_helper() {}\n", "gated_helper"),
    ];
    let mut symbols = Vec::new();
    let mut src = vec![("src/lib.rs".to_string(), lib_source.to_string())];
    let mut paths = vec!["src/lib.rs"];
    for (module, doc, doc_source, helper) in helper_sources {
        symbols.push(file_module(module, doc, doc_source, "src/lib.rs", lib_source));
        symbols.push(fn_def_at("c", helper, doc, doc_source, helper, 1));
        src.push((doc.to_string(), doc_source.to_string()));
        paths.push(doc);
    }
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &docs_index(&paths, symbols), &src).unwrap();

    for (module, _, _, helper) in &helper_sources[..3] {
        assert_eq!(
            rule_of(&store, "c", &[(helper, SegmentKind::Method)]),
            None,
            "a helper in the `{module}` module is not test code"
        );
        assert_eq!(rule_of(&store, "c", &[(module, SegmentKind::Module)]), None);
    }
    assert_eq!(
        rule_of(&store, "c", &[("gated_helper", SegmentKind::Method)]).as_deref(),
        Some("test_configuration"),
        "control: the `#[cfg(test)]` module's helper is test code"
    );
}

// _(Per-symbol test classification — test-configuration across documents, nested)_ — gating
// propagates through out-of-line modules declared inside a gated document, and through an
// out-of-line module declared inside an inline `#[cfg(test)]` module; an ungated document's own
// out-of-line module stays non-test.
#[test]
fn cfg_test_gating_propagates_through_nested_out_of_line_modules() {
    let lib_source = "\
#[cfg(test)]
mod gated;
#[cfg(test)]
mod x {
    mod y;
}
mod plain;
";
    let documents = [
        // (module, document, source, helper function, parent document)
        (
            "gated",
            "src/gated.rs",
            "mod helpers;\npub fn gated_fn() {}\n",
            "gated_fn",
            "src/lib.rs",
        ),
        (
            "helpers",
            "src/helpers.rs",
            "pub fn helper() {}\n",
            "helper",
            "src/gated.rs",
        ),
        ("y", "src/y.rs", "pub fn y_helper() {}\n", "y_helper", "src/lib.rs"),
        (
            "plain",
            "src/plain.rs",
            "mod plain_child;\npub fn plain_fn() {}\n",
            "plain_fn",
            "src/lib.rs",
        ),
        (
            "plain_child",
            "src/plain_child.rs",
            "pub fn plain_child_fn() {}\n",
            "plain_child_fn",
            "src/plain.rs",
        ),
    ];
    let source_of = |doc: &str| {
        if doc == "src/lib.rs" {
            lib_source
        } else {
            documents.iter().find(|d| d.1 == doc).expect("parent document").2
        }
    };
    let mut symbols = Vec::new();
    let mut src = vec![("src/lib.rs".to_string(), lib_source.to_string())];
    let mut paths = vec!["src/lib.rs"];
    for (module, doc, doc_source, helper, parent) in documents {
        symbols.push(file_module(module, doc, doc_source, parent, source_of(parent)));
        symbols.push(fn_def_at("c", helper, doc, doc_source, helper, 1));
        src.push((doc.to_string(), doc_source.to_string()));
        paths.push(doc);
    }
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &docs_index(&paths, symbols), &src).unwrap();

    for helper in ["gated_fn", "helper", "y_helper"] {
        assert_eq!(
            rule_of(&store, "c", &[(helper, SegmentKind::Method)]).as_deref(),
            Some("test_configuration"),
            "`{helper}` sits below a `#[cfg(test)]` module"
        );
    }
    for helper in ["plain_fn", "plain_child_fn"] {
        assert_eq!(
            rule_of(&store, "c", &[(helper, SegmentKind::Method)]),
            None,
            "`{helper}` sits below an ungated module"
        );
    }
}

// _(Enclosure is persisted — name ending the document)_ — a symbol whose name is the last token of
// its document, with no trailing newline, is still contained by its enclosing class.
#[test]
fn symbol_ending_the_document_still_gets_its_container() {
    let source = "class C:\n    x = 1\n    import os";
    let member = |name: &str, line: u32, start: u32, end: u32| ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("C", SegmentKind::Type),
                DescriptorSegment::new(name, SegmentKind::Term),
            ],
        )),
        kind: SymbolKind::Constant,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", line, start, end, OccurrenceRole::Definition)],
    };
    let class = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("m", SegmentKind::Module),
                DescriptorSegment::new("C", SegmentKind::Type),
            ],
        )),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        occurrences: vec![py_occ("m.py", 0, 6, 7, OccurrenceRole::Definition)],
    };
    let store = ingest_into_new_store(
        &py_synthetic_index(vec![class, member("x", 1, 4, 5), member("os", 2, 11, 13)]),
        &[("m.py".to_string(), source.to_string())],
    );

    let id = |segments: &[(&str, SegmentKind)]| id_of_pkg("synthetic", segments);
    let class_id = id(&[("m", SegmentKind::Module), ("C", SegmentKind::Type)]);
    for name in ["x", "os"] {
        let member_id = id(&[
            ("m", SegmentKind::Module),
            ("C", SegmentKind::Type),
            (name, SegmentKind::Term),
        ]);
        assert_eq!(
            store.containers(&member_id).unwrap(),
            vec![class_id.clone()],
            "`{name}` is contained by its class"
        );
    }
}

// _(Duplicated descriptors are disclosed — only definitions count)_ — a symbol with no definition
// that shares a duplicated descriptor is not itself marked duplicated and is not a group member, and
// a uniquely defined symbol is never marked duplicated.
#[test]
fn definition_less_symbol_sharing_a_duplicated_descriptor_is_not_a_group_member() {
    let mut index = duplicate_index();
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(widget_descriptor()),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        // Only a reference: the type annotation in `use_widget`.
        occurrences: vec![ExtractedOccurrence {
            document_path: "dup.rs".to_string(),
            range: SourceRange::new(3, 12, 3, 18),
            role: OccurrenceRole::Reference,
        }],
    });
    index.symbols.push(one_occ_symbol(
        "dupcrate",
        &[("use_widget", SegmentKind::Method)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        "dup.rs",
        SourceRange::new(2, 3, 2, 13),
        OccurrenceRole::Definition,
    ));
    let store = ingest_into_new_store(&index, &[("dup.rs".to_string(), DUP_SOURCE.to_string())]);

    let widgets = store.symbols_by_shortname("Widget").unwrap();
    let (defined, definition_less): (Vec<_>, Vec<_>) = widgets.iter().partition(|row| row.span.is_some());
    assert_eq!(defined.len(), 2, "the two twins are defined: {widgets:?}");
    assert_eq!(definition_less.len(), 1, "one symbol has no definition: {widgets:?}");
    assert!(
        defined.iter().all(|row| row.duplicated),
        "the twins are marked duplicated"
    );
    assert!(
        !definition_less[0].duplicated,
        "a symbol with no definition is not marked duplicated"
    );
    let unique = store
        .symbol(&id_of_pkg("dupcrate", &[("use_widget", SegmentKind::Method)]))
        .unwrap()
        .expect("use_widget is persisted");
    assert!(!unique.duplicated, "a uniquely defined symbol is not marked duplicated");

    let groups = store.duplicated_groups().unwrap();
    assert_eq!(groups.len(), 1, "one group: {groups:?}");
    let members: Vec<_> = groups[0].definitions.iter().map(|d| &d.canonical_id).collect();
    assert_eq!(members.len(), 2, "only the two defined twins are members: {members:?}");
    assert!(
        !members.contains(&&definition_less[0].canonical_id),
        "the definition-less symbol is not a member"
    );
}

// _(Duplicated descriptors are disclosed — a surviving twin is no group)_ — when one twin's only
// occurrences sit in a document the build was not given, the surviving twin is not reported by the
// duplicated-groups listing (the same pair with both documents supplied is), and an ambiguous
// reference links the surviving twin alone.
#[test]
fn a_group_left_with_one_surviving_twin_is_not_reported() {
    let a_source = "struct Widget;\n";
    let gone_source = "struct Widget;\n";
    let c_source = "fn use_c() { let _w: Widget = Widget; }\n";
    let ref_pos = c_source.match_indices("Widget").nth(1).unwrap().0;
    let (rl, rc) = line_col(c_source, ref_pos);
    let index = duplicate_group_index(
        &["a.rs", "gone.rs", "c.rs"],
        vec![
            twin(
                widget_descriptor(),
                SymbolKind::Type,
                "a.rs",
                SourceRange::new(0, 7, 0, 13),
            ),
            twin(
                widget_descriptor(),
                SymbolKind::Type,
                "gone.rs",
                SourceRange::new(0, 7, 0, 13),
            ),
        ],
        widget_descriptor(),
        vec![group_ref(
            "c.rs",
            SourceRange::new(rl, rc, rl, rc + "Widget".len() as u32),
        )],
    );
    let both_supplied = vec![
        ("a.rs".to_string(), a_source.to_string()),
        ("gone.rs".to_string(), gone_source.to_string()),
        ("c.rs".to_string(), c_source.to_string()),
    ];
    let control = ingest_into_new_store(&index, &both_supplied);
    assert_eq!(
        control.duplicated_groups().unwrap().len(),
        1,
        "control: with both twins persisted the group is reported"
    );

    let without_gone: Vec<_> = both_supplied
        .into_iter()
        .filter(|(path, _)| path != "gone.rs")
        .collect();
    let store = ingest_into_new_store(&index, &without_gone);
    let twins = store.symbols_by_shortname("Widget").unwrap();
    assert_eq!(twins.len(), 1, "only the twin in the supplied document is persisted");
    assert!(
        store.duplicated_groups().unwrap().is_empty(),
        "one surviving twin is not a group"
    );
    let uses = store.unconfirmed_uses_of(&twins[0].canonical_id).unwrap();
    assert_eq!(
        uses.len(),
        1,
        "the ambiguous reference is linked to the survivor: {uses:?}"
    );
    assert_eq!(
        uses[0].candidates,
        vec![twins[0].canonical_id.clone()],
        "the survivor is the only candidate"
    );
}

// _(Join alignment accounting — syntax-only count)_ — the syntax-only count is the declarations no
// aligned name matched: two aligned declarations and one unmatched give one.
#[test]
fn syntax_only_counts_only_the_unmatched_declarations() {
    let source = "fn alpha() {}\nfn beta() {}\nfn gamma() {}\n";
    let symbols = vec![
        fn_def_at("c", "alpha", "m.rs", source, "alpha", 1),
        fn_def_at("c", "beta", "m.rs", source, "beta", 1),
    ];
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &one_doc_index("m.rs", symbols),
        &[("m.rs".to_string(), source.to_string())],
    )
    .unwrap();
    assert_eq!(acc.aligned_total(), 2);
    assert_eq!(acc.syntax_only, 1, "only `gamma` is declared without an aligned name");
}

// _(Occurrences of duplicated descriptors are never arbitrarily attributed — refusal after locality)_
// — a group occurrence whose locality selects a twin still runs the ordinary rules against that
// twin: one landing on another identifier and one landing on punctuation (a construct, no name) are
// each refused as text mismatches, while the occurrence at the twin's own name aligns.
#[test]
fn group_occurrence_refused_after_locality_is_a_text_mismatch() {
    let a_source = "struct Widget;\nfn use_a() { let other = 1; let _w: Widget = Widget; }\n";
    let b_source = "struct Widget;\n";
    let range_of = |pos: usize, len: usize| {
        let (line, col) = line_col(a_source, pos);
        SourceRange::new(line, col, line, col + len as u32)
    };
    let other = a_source.find("other").unwrap();
    let semicolon = a_source.find(';').unwrap();
    let widget = a_source.match_indices("Widget").nth(2).unwrap().0;
    let index = duplicate_group_index(
        &["a.rs", "b.rs"],
        vec![
            twin(
                widget_descriptor(),
                SymbolKind::Type,
                "a.rs",
                SourceRange::new(0, 7, 0, 13),
            ),
            twin(
                widget_descriptor(),
                SymbolKind::Type,
                "b.rs",
                SourceRange::new(0, 7, 0, 13),
            ),
        ],
        widget_descriptor(),
        vec![
            group_ref("a.rs", range_of(other, "other".len())),
            group_ref("a.rs", range_of(semicolon, 1)),
            group_ref("a.rs", range_of(widget, "Widget".len())),
        ],
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &index,
        &[
            ("a.rs".to_string(), a_source.to_string()),
            ("b.rs".to_string(), b_source.to_string()),
        ],
    )
    .unwrap();

    assert_eq!(acc.text_mismatch, 2, "both off-name occurrences are refused");
    assert_eq!(acc.semantic_only, 0, "each has syntax at its location");
    assert_eq!(acc.duplicate_ambiguous, 0, "locality settled every occurrence");
    assert_eq!(
        acc.accepted(AlignmentRule::Exact),
        3,
        "two definitions and the occurrence at the twin's own name align"
    );
    let mut found: Vec<_> = store
        .all_discrepancies()
        .unwrap()
        .into_iter()
        .map(|d| (d.outcome, d.found_text))
        .collect();
    found.sort();
    assert_eq!(
        found,
        vec![
            ("text_mismatch".to_string(), Some(";".to_string())),
            ("text_mismatch".to_string(), Some("other".to_string())),
        ]
    );
}

// _(Join alignment accounting — conservation)_ — a group occurrence whose locality selects a twin in
// a document the build was not given is counted semantic-only exactly once.
#[test]
fn group_occurrence_in_an_unprepared_document_counts_semantic_only_once() {
    let a_source = "struct Widget;\n";
    let index = duplicate_group_index(
        &["a.rs", "gone.rs"],
        vec![
            twin(
                widget_descriptor(),
                SymbolKind::Type,
                "a.rs",
                SourceRange::new(0, 7, 0, 13),
            ),
            twin(
                widget_descriptor(),
                SymbolKind::Type,
                "gone.rs",
                SourceRange::new(0, 7, 0, 13),
            ),
        ],
        widget_descriptor(),
        vec![group_ref("gone.rs", SourceRange::new(1, 0, 1, 6))],
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &index,
        &[("a.rs".to_string(), a_source.to_string())],
    )
    .unwrap();

    // The second twin's own definition and the group occurrence both sit in the unsupplied document.
    assert_eq!(
        acc.semantic_only, 2,
        "one for the twin's definition, one for the occurrence"
    );
    assert_eq!(
        acc.duplicate_ambiguous, 0,
        "locality selected the twin in that document"
    );
    assert_eq!(acc.aligned_total(), 1, "the supplied twin's definition aligns");
    assert_eq!(acc.total_semantic(), 3, "every occurrence is counted once");
}

// _(Import-alias rule — verification)_ — an alias token is accepted only when an aligned occurrence
// of the same symbol sits at the binding's target token (or its whole binding): another aligned
// occurrence of that symbol elsewhere in the document is not evidence.
#[test]
fn alias_token_is_refused_when_only_an_unrelated_alignment_exists() {
    let source = "use a::b as c;\nfn f() { b(); c(); }\n";
    let at = |line: u32, start: u32| ExtractedOccurrence {
        document_path: "m.rs".to_string(),
        range: SourceRange::new(line, start, line, start + 1),
        role: OccurrenceRole::Reference,
    };
    let accounting = |with_target_alignment: bool| {
        // `b()` at line 1 aligns exactly; `c()` at line 1 is the alias use; line 0 col 7 is the
        // binding's own target token.
        let mut occurrences = vec![at(1, 9), at(1, 14)];
        if with_target_alignment {
            occurrences.push(at(0, 7));
        }
        let b = ExtractedSymbol {
            descriptor: Some(Descriptor::new(
                "a",
                vec![DescriptorSegment::new("b", SegmentKind::Method)],
            )),
            kind: SymbolKind::Function,
            class: SymbolClass::External,
            occurrences,
        };
        let mut store = GraphStore::open_in_memory().unwrap();
        ingest(
            &mut store,
            &ws(),
            Some(WS_ROOT),
            &one_doc_index("m.rs", vec![b]),
            &[("m.rs".to_string(), source.to_string())],
        )
        .unwrap()
    };

    let control = accounting(true);
    assert_eq!(
        control.accepted(AlignmentRule::ImportAlias),
        1,
        "control: an alignment at the binding's target token verifies the alias"
    );
    let unrelated = accounting(false);
    assert_eq!(
        unrelated.accepted(AlignmentRule::ImportAlias),
        0,
        "an alignment elsewhere in the document does not verify the alias"
    );
    assert_eq!(
        unrelated.accepted(AlignmentRule::Exact),
        1,
        "the unrelated `b()` still aligns"
    );
    assert_eq!(unrelated.text_mismatch, 1, "the alias token stays refused");
}

/// An index with an unrelated symbol listed first and one symbol, `Widget`, carrying the duplicated
/// descriptor; the group occurrence is the second `Widget` token in the same document. With
/// `second_twin`, a second `Widget` defined in another document makes the descriptor a true pair.
fn lone_twin_store(second_twin: bool) -> GraphStore {
    let source = "struct Other;\nstruct Widget;\nfn f() { let _w: Widget = Widget; }\n";
    let other = one_occ_symbol(
        "dupcrate",
        &[("Other", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(0, 7, 0, 12),
        OccurrenceRole::Definition,
    );
    let mut symbols = vec![
        other,
        twin(
            widget_descriptor(),
            SymbolKind::Type,
            "m.rs",
            SourceRange::new(1, 7, 1, 13),
        ),
    ];
    let mut documents = vec!["m.rs"];
    let mut src = vec![("m.rs".to_string(), source.to_string())];
    if second_twin {
        symbols.push(twin(
            widget_descriptor(),
            SymbolKind::Type,
            "b.rs",
            SourceRange::new(0, 7, 0, 13),
        ));
        documents.push("b.rs");
        src.push(("b.rs".to_string(), "struct Widget;\n".to_string()));
    }
    let reference = source.match_indices("Widget").nth(2).unwrap().0;
    let (line, col) = line_col(source, reference);
    let index = duplicate_group_index(
        &documents,
        symbols,
        widget_descriptor(),
        vec![group_ref("m.rs", SourceRange::new(line, col, line, col + 6))],
    );
    ingest_into_new_store(&index, &src)
}

/// The identity of the `Widget` defined in `m.rs` within [`lone_twin_store`].
fn lone_twin_widget_id(store: &GraphStore) -> CanonicalId {
    store
        .symbols_by_shortname("Widget")
        .unwrap()
        .into_iter()
        .find(|row| row.document_path.as_deref() == Some("m.rs"))
        .expect("the m.rs Widget is persisted")
        .canonical_id
}

// _(Occurrences of duplicated descriptors are never arbitrarily attributed — one persisted twin)_ — a
// duplicate group with only one persisted twin types every occurrence ambiguous; none is attributed
// to the lone twin, even from its own defining document.
#[test]
fn group_with_a_single_persisted_twin_attributes_nothing() {
    let paired = lone_twin_store(true);
    let paired_refs = paired.references_of(&lone_twin_widget_id(&paired)).unwrap();
    assert_eq!(
        paired_refs.len(),
        1,
        "control: with two twins the defining document attributes the reference"
    );

    let lone = lone_twin_store(false);
    assert!(
        lone.references_of(&lone_twin_widget_id(&lone)).unwrap().is_empty(),
        "no reference is attributed to the lone twin"
    );
    let ambiguous: Vec<_> = lone
        .all_discrepancies()
        .unwrap()
        .into_iter()
        .filter(|d| d.outcome == "duplicate_ambiguous")
        .collect();
    assert_eq!(ambiguous.len(), 1, "the occurrence is typed duplicate-ambiguous");
}

// _(A reference outside every duplicate's unit is ambiguous — inspectability)_ — with no pair of
// persisted twins, the group's ambiguity is surfaced under the symbol that shares the group's
// descriptor, never under an unrelated symbol.
#[test]
fn ambiguity_without_persisted_twins_is_reported_under_the_same_descriptor_symbol() {
    let store = lone_twin_store(false);
    let widget = lone_twin_widget_id(&store);
    let other = id_of_pkg("dupcrate", &[("Other", SegmentKind::Type)]);

    let under_widget = store.unconfirmed_uses_of(&widget).unwrap();
    assert_eq!(
        under_widget.len(),
        1,
        "the ambiguity is reported under Widget: {under_widget:?}"
    );
    assert_eq!(under_widget[0].discrepancy.outcome, "duplicate_ambiguous");
    assert!(
        store.unconfirmed_uses_of(&other).unwrap().is_empty(),
        "an unrelated symbol carries no part of it"
    );
}

// _(Module-chain evidence)_ — when several twins share the occurrence's own document, the reference
// stays ambiguous: the walk does not continue to an ancestor document's twin. A reference in the
// ancestor's own document, beside it, is attributed to that twin.
#[test]
fn several_twins_in_one_document_do_not_defer_to_an_ancestor_twin() {
    let parent_source = "struct Widget;\nmod sub;\nfn use_parent() { let _w: Widget = Widget; }\n";
    let sub_source = "struct Widget;\nstruct Widget;\nfn use_widget() { let _w: Widget = Widget; }\n";
    let range_of = |source: &str, occurrence: usize| {
        let pos = source.match_indices("Widget").nth(occurrence).unwrap().0;
        let (line, col) = line_col(source, pos);
        SourceRange::new(line, col, line, col + 6)
    };
    // `sub` is defined by sub.rs and declared by `mod sub;` in parent.rs, so parent.rs is sub.rs's
    // ancestor document.
    let sub_module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "dupcrate",
            vec![DescriptorSegment::new("sub", SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            ExtractedOccurrence {
                document_path: "sub.rs".to_string(),
                range: SourceRange::new(0, 0, 3, 0),
                role: OccurrenceRole::Definition,
            },
            ExtractedOccurrence {
                document_path: "parent.rs".to_string(),
                range: SourceRange::new(1, 4, 1, 7),
                role: OccurrenceRole::Reference,
            },
        ],
    };
    let index = duplicate_group_index(
        &["parent.rs", "sub.rs"],
        vec![
            twin(
                widget_descriptor(),
                SymbolKind::Type,
                "parent.rs",
                SourceRange::new(0, 7, 0, 13),
            ),
            twin(
                widget_descriptor(),
                SymbolKind::Type,
                "sub.rs",
                SourceRange::new(0, 7, 0, 13),
            ),
            twin(
                widget_descriptor(),
                SymbolKind::Type,
                "sub.rs",
                SourceRange::new(1, 7, 1, 13),
            ),
            sub_module,
        ],
        widget_descriptor(),
        vec![
            group_ref("sub.rs", range_of(sub_source, 3)),
            group_ref("parent.rs", range_of(parent_source, 2)),
        ],
    );
    let store = ingest_into_new_store(
        &index,
        &[
            ("parent.rs".to_string(), parent_source.to_string()),
            ("sub.rs".to_string(), sub_source.to_string()),
        ],
    );

    let twins = store.symbols_by_shortname("Widget").unwrap();
    let parent_twin = twins
        .iter()
        .find(|t| t.document_path.as_deref() == Some("parent.rs"))
        .expect("the parent's twin is persisted");
    let parent_refs = store.references_of(&parent_twin.canonical_id).unwrap();
    assert_eq!(
        parent_refs.len(),
        1,
        "only the reference in the parent's own document is attributed to its twin"
    );
    assert_eq!(parent_refs[0].document_path, "parent.rs");
    for twin_row in twins.iter().filter(|t| t.document_path.as_deref() == Some("sub.rs")) {
        assert!(
            store.references_of(&twin_row.canonical_id).unwrap().is_empty(),
            "the ambiguous reference is attributed to neither twin in its own document"
        );
    }
    let ambiguous = store
        .all_discrepancies()
        .unwrap()
        .into_iter()
        .filter(|d| d.outcome == "duplicate_ambiguous" && d.document_path == "sub.rs")
        .count();
    assert_eq!(ambiguous, 1, "the sub.rs reference is typed duplicate-ambiguous");
}

// _(Declaration-scope locality)_ — a reference inside a function nested in the declaration that
// holds one twin attributes to that twin: the walk outward continues past an innermost declaration
// that holds no twin.
#[test]
fn reference_in_a_nested_function_attributes_to_the_twin_in_its_enclosing_module() {
    let source = "\
mod a {
    struct Widget;
    fn outer() {
        fn inner() { let _w: Widget = Widget; }
    }
}
mod b {
    struct Widget;
}
";
    let range_of = |occurrence: usize| {
        let pos = source.match_indices("Widget").nth(occurrence).unwrap().0;
        let (line, col) = line_col(source, pos);
        SourceRange::new(line, col, line, col + 6)
    };
    let index = duplicate_group_index(
        &["m.rs"],
        vec![
            twin(widget_descriptor(), SymbolKind::Type, "m.rs", range_of(0)),
            twin(widget_descriptor(), SymbolKind::Type, "m.rs", range_of(3)),
        ],
        widget_descriptor(),
        vec![group_ref("m.rs", range_of(2))],
    );
    let store = ingest_into_new_store(&index, &[("m.rs".to_string(), source.to_string())]);

    let mut twins = store.symbols_by_shortname("Widget").unwrap();
    twins.sort_by_key(|t| t.span);
    let [in_a, in_b] = twins.as_slice() else {
        panic!("two twins persisted: {twins:?}");
    };
    let refs = store.references_of(&in_a.canonical_id).unwrap();
    assert_eq!(refs.len(), 1, "the reference attributes to the twin in `mod a`");
    assert_eq!(refs[0].locality.as_deref(), Some("declaration_scope"));
    assert!(store.references_of(&in_b.canonical_id).unwrap().is_empty());
}

/// What one duplicate-group reference resolved to in a single-document ingest: the number of
/// references attributed to each twin in source order, the locality tag of every attributed
/// reference, and the duplicate-ambiguous count.
struct TwinOutcome {
    refs_per_twin: Vec<usize>,
    localities: Vec<Option<String>>,
    ambiguous: u64,
}

/// Ingest `source` as `m.py` (or `m.rs` when not `python`) holding twins of `name` defined at the
/// `defs`-th spellings of `name`, with one group reference at the `reference`-th spelling.
fn twin_group_outcome(
    python: bool,
    source: &str,
    name: &str,
    kind: SymbolKind,
    defs: &[usize],
    reference: usize,
) -> TwinOutcome {
    let doc = if python { "m.py" } else { "m.rs" };
    let range_of = |nth: usize| {
        let pos = source.match_indices(name).nth(nth).unwrap().0;
        let (line, col) = line_col(source, pos);
        SourceRange::new(line, col, line, col + name.len() as u32)
    };
    let descriptor = Descriptor::new(
        "pkg",
        vec![
            DescriptorSegment::new("m", SegmentKind::Module),
            DescriptorSegment::new(name, SegmentKind::Term),
        ],
    );
    let symbols = defs
        .iter()
        .map(|&d| twin(descriptor.clone(), kind, doc, range_of(d)))
        .collect();
    let mut index = duplicate_group_index(&[doc], symbols, descriptor, vec![group_ref(doc, range_of(reference))]);
    if python {
        index.provenance.analyzer_name = PythonIndexer::TyScip.analyzer_name().to_string();
    }
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &index,
        &[(doc.to_string(), source.to_string())],
    )
    .unwrap();
    let mut twins = store.symbols_by_shortname(name).unwrap();
    twins.sort_by_key(|t| t.span);
    let refs: Vec<_> = twins
        .iter()
        .map(|t| store.references_of(&t.canonical_id).unwrap())
        .collect();
    TwinOutcome {
        refs_per_twin: refs.iter().map(Vec::len).collect(),
        localities: refs.iter().flatten().map(|r| r.locality.clone()).collect(),
        ambiguous: acc.duplicate_ambiguous,
    }
}

fn assert_attributed_by(outcome: &TwinOutcome, refs_per_twin: &[usize], locality: &str) {
    assert_eq!(outcome.refs_per_twin, refs_per_twin);
    assert_eq!(outcome.ambiguous, 0);
    assert_eq!(outcome.localities, vec![Some(locality.to_string())]);
}

fn assert_refused_as_ambiguous(outcome: &TwinOutcome) {
    assert_eq!(outcome.refs_per_twin, vec![0; outcome.refs_per_twin.len()]);
    assert_eq!(outcome.ambiguous, 1);
}

const PYTHON_PROPERTY_SOURCE: &str = "\
class App:
    @property
    def debug(self):
        return 1

    @debug.setter
    def debug(self, v):
        pass

    @debug.deleter
    def debug(self):
        pass
";

// _(Preceding-binding locality)_ — spellings of `debug` in the property source: 0 getter, 1
// `@debug.setter`, 2 setter, 3 `@debug.deleter`, 4 deleter.
#[test]
fn setter_decorator_attributes_to_the_getter_above_it() {
    let outcome = twin_group_outcome(true, PYTHON_PROPERTY_SOURCE, "debug", SymbolKind::Method, &[0, 2, 4], 1);
    assert_attributed_by(&outcome, &[1, 0, 0], "preceding_binding");
}

#[test]
fn deleter_decorator_attributes_to_the_setter_not_the_getter() {
    let outcome = twin_group_outcome(true, PYTHON_PROPERTY_SOURCE, "debug", SymbolKind::Method, &[0, 2, 4], 3);
    assert_attributed_by(&outcome, &[0, 1, 0], "preceding_binding");
}

#[test]
fn rebinding_value_attributes_to_the_previous_binding_in_the_same_block() {
    // spellings of `x`: 0 first target, 1 second target, 2 right-hand side
    for source in ["x = []\nx = tuple(x)\n", "class C:\n    x = []\n    x = tuple(x)\n"] {
        let outcome = twin_group_outcome(true, source, "x", SymbolKind::Constant, &[0, 1], 2);
        assert_attributed_by(&outcome, &[1, 0], "preceding_binding");
    }
}

#[test]
fn rebinding_value_is_ambiguous_when_the_previous_binding_is_inside_an_if_body() {
    let source = "if c:\n    x = []\nx = tuple(x)\n";
    let outcome = twin_group_outcome(true, source, "x", SymbolKind::Constant, &[0, 1], 2);
    assert_refused_as_ambiguous(&outcome);
}

#[test]
fn rebinding_value_is_ambiguous_when_the_rebinding_is_inside_a_loop_body() {
    let source = "x = 0\nfor i in r:\n    x = x + i\n";
    let outcome = twin_group_outcome(true, source, "x", SymbolKind::Constant, &[0, 1], 2);
    assert_refused_as_ambiguous(&outcome);
}

#[test]
fn rebinding_value_with_no_preceding_twin_is_ambiguous_not_self_attributed() {
    let source = "x = tuple(x)\nx = []\n";
    let outcome = twin_group_outcome(true, source, "x", SymbolKind::Constant, &[0, 1], 1);
    assert_refused_as_ambiguous(&outcome);
}

#[test]
fn rebinding_value_is_ambiguous_when_the_other_twin_is_in_another_document() {
    // a.py holds one twin and its own value references the group, so the defining-document rule
    // alone would settle it to that twin; the twin in b.py never precedes the reference.
    let (a, b) = ("x = tuple(x)\n", "x = []\n");
    let range_in = |source: &str, nth: usize| {
        let pos = source.match_indices('x').nth(nth).unwrap().0;
        let (line, col) = line_col(source, pos);
        SourceRange::new(line, col, line, col + 1)
    };
    let descriptor = Descriptor::new(
        "pkg",
        vec![
            DescriptorSegment::new("m", SegmentKind::Module),
            DescriptorSegment::new("x", SegmentKind::Term),
        ],
    );
    let mut index = duplicate_group_index(
        &["a.py", "b.py"],
        vec![
            twin(descriptor.clone(), SymbolKind::Constant, "a.py", range_in(a, 0)),
            twin(descriptor.clone(), SymbolKind::Constant, "b.py", range_in(b, 0)),
        ],
        descriptor,
        vec![group_ref("a.py", range_in(a, 1))],
    );
    index.provenance.analyzer_name = PythonIndexer::TyScip.analyzer_name().to_string();
    let mut store = GraphStore::open_in_memory().unwrap();
    let acc = ingest(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &index,
        &[("a.py".to_string(), a.to_string()), ("b.py".to_string(), b.to_string())],
    )
    .unwrap();
    assert_eq!(acc.duplicate_ambiguous, 1);
    for twin_row in store.symbols_by_shortname("x").unwrap() {
        assert!(store.references_of(&twin_row.canonical_id).unwrap().is_empty());
    }
}

#[test]
fn reference_in_a_twin_body_keeps_declaration_scope_locality() {
    // spellings of `fun`: 0 first def, 1 second def, 2 the body reference
    let source = "def fun(): pass\ndef fun():\n    return fun\n";
    let outcome = twin_group_outcome(true, source, "fun", SymbolKind::Function, &[0, 1], 2);
    assert_attributed_by(&outcome, &[0, 1], "declaration_scope");
}

#[test]
fn reference_in_a_twin_header_keeps_declaration_scope_locality() {
    // spellings: 0 first def, 1 second def, 2 the base class or default value
    for (source, name, kind) in [
        ("class A: pass\nclass A(A): pass\n", "A", SymbolKind::Type),
        ("def fun(): pass\ndef fun(a=fun): pass\n", "fun", SymbolKind::Function),
    ] {
        let outcome = twin_group_outcome(true, source, name, kind, &[0, 1], 2);
        assert_attributed_by(&outcome, &[0, 1], "declaration_scope");
    }
}

#[test]
fn rust_attribute_reference_attributes_by_declaration_scope() {
    // `mod a` holds the first twin and the attribute's item `f`; `mod b` holds the second twin.
    let source = "mod a {\n    struct Widget;\n    #[cfg(Widget)]\n    fn f() {}\n}\nmod b {\n    struct Widget;\n}\n";
    let outcome = twin_group_outcome(false, source, "Widget", SymbolKind::Type, &[0, 2], 1);
    assert_attributed_by(&outcome, &[1, 0], "declaration_scope");
}

// _(Preceding-binding locality over both Python indexers)_ — in the committed property fixture the
// setter's decorator reference attributes to the getter, whether the indexer names the getter
// itself (scip-python) or leaves a twin group for locality to settle (ty-scip).
#[test]
fn setter_decorator_attributes_to_the_getter_under_both_python_indexers() {
    let sources = support::method_overrides_python_sources();
    let props = &sources.iter().find(|(path, _)| path == "pkg/props.py").unwrap().1;
    let decorator_start = props
        .find("@size.setter")
        .expect("the fixture holds a setter decorator");
    let decorator_end = decorator_start + "@size.setter".len();
    for file in PYTHON_FIXTURE_INDEXES {
        let store = ingest_into_new_store(&support::method_overrides_python_index_from(file), &sources);
        let mut sizes: Vec<_> = store
            .symbols_by_shortname("size")
            .unwrap()
            .into_iter()
            .filter(|s| s.document_path.as_deref() == Some("pkg/props.py"))
            .collect();
        sizes.sort_by_key(|s| s.span);
        let getter = sizes.first().expect("the base getter is persisted");
        let decorator_refs: Vec<_> = store
            .references_of(&getter.canonical_id)
            .unwrap()
            .into_iter()
            .filter(|r| decorator_start <= r.span.0 && r.span.1 <= decorator_end)
            .collect();
        assert_eq!(decorator_refs.len(), 1, "{file}: {decorator_refs:?}");
    }
}

// _(Scenario: Module reference accepted under the module-name rule — underscored names)_ — a module
// whose path components contain underscores aligns both at its full dotted path and, through the
// enclosing dotted construct, at its leading component.
#[test]
fn underscored_python_module_path_aligns_under_module_name_rule() {
    let source = "import my_pkg.sub_mod\nmy_pkg.sub_mod\n";
    let module = ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "synthetic",
            vec![
                DescriptorSegment::new("my_pkg", SegmentKind::Module),
                DescriptorSegment::new("sub_mod", SegmentKind::Module),
            ],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![
            // The full dotted path in the import: `my_pkg.sub_mod`.
            py_occ("m.py", 0, 7, 21, OccurrenceRole::Reference),
            // Only the leading `my_pkg` token of the dotted expression on line 1.
            py_occ("m.py", 1, 0, 6, OccurrenceRole::Reference),
        ],
    };
    let acc = ingest_into_new_store_accounting(
        &py_synthetic_index(vec![module]),
        &[("m.py".to_string(), source.to_string())],
    );
    assert_eq!(acc.accepted(AlignmentRule::ModuleName), 2);
    assert_eq!(acc.aligned_total(), 2);
    assert_eq!(acc.text_mismatch, 0);
}

/// Ingest `index` over `sources` into a fresh store, returning only the build's accounting.
fn ingest_into_new_store_accounting(
    index: &ExtractedIndex,
    sources: &[(String, String)],
) -> silent_cartographer::graph::join::JoinAccounting {
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), index, sources).unwrap()
}

// _(Guarded positional join — self-keyword kind gate)_ — a `Self` token is accepted only for a type
// (or the impl symbol a backend resolves `Self` to): a symbol of another kind whose name agrees with
// the enclosing impl's type is refused.
#[test]
fn self_token_is_refused_for_a_symbol_of_the_wrong_kind() {
    let source = "struct Answer;\nimpl Answer {\n    fn make() -> Self {\n        Self\n    }\n}\n";
    let self_token = source.find("Self").unwrap();
    let (line, col) = line_col(source, self_token);
    let accounting = |segment: SegmentKind, kind: SymbolKind| {
        let symbol = one_occ_symbol(
            "mycrate",
            &[("Answer", segment)],
            kind,
            SymbolClass::InWorkspace,
            "m.rs",
            SourceRange::new(line, col, line, col + 4),
            OccurrenceRole::Reference,
        );
        ingest_into_new_store_accounting(
            &one_doc_index("m.rs", vec![symbol]),
            &[("m.rs".to_string(), source.to_string())],
        )
    };

    let control = accounting(SegmentKind::Type, SymbolKind::Type);
    assert_eq!(
        control.accepted(AlignmentRule::SelfKeyword),
        1,
        "control: a type named like the impl's type is accepted at `Self`"
    );
    for (segment, kind, what) in [
        (SegmentKind::Method, SymbolKind::Function, "a function"),
        (
            SegmentKind::Term,
            SymbolKind::Other,
            "an unmarked symbol of another kind",
        ),
    ] {
        let acc = accounting(segment, kind);
        assert_eq!(
            acc.accepted(AlignmentRule::SelfKeyword),
            0,
            "{what} is not a `Self` target"
        );
        assert_eq!(acc.text_mismatch, 1, "{what} at `Self` is refused");
    }
}

// _(Guarded positional join — self-keyword kind gate)_ — an enum variant is a type nested in a type,
// which no `impl` names, so a `Self` token is refused for a variant sharing the impl type's name.
#[test]
fn self_token_is_refused_for_an_enum_variant() {
    let source = "struct Answer;\nimpl Answer {\n    fn make() -> Self {\n        Self\n    }\n}\n";
    let self_token = source.find("Self").unwrap();
    let (line, col) = line_col(source, self_token);
    let variant = one_occ_symbol(
        "mycrate",
        &[("Choice", SegmentKind::Type), ("Answer", SegmentKind::Type)],
        SymbolKind::Type,
        SymbolClass::InWorkspace,
        "m.rs",
        SourceRange::new(line, col, line, col + 4),
        OccurrenceRole::Reference,
    );
    let acc = ingest_into_new_store_accounting(
        &one_doc_index("m.rs", vec![variant]),
        &[("m.rs".to_string(), source.to_string())],
    );
    assert_eq!(acc.accepted(AlignmentRule::SelfKeyword), 0);
    assert_eq!(acc.text_mismatch, 1);
}

// _(Guarded positional join — path-start self, inline module)_ — in `mod tests { use self::x; }` an
// occurrence of a module named like the enclosing inline module is accepted; one resolving `self` to
// a module of a different name is refused.
#[test]
fn self_in_an_inline_module_is_refused_for_a_module_of_another_name() {
    let source = "mod tests {\n    use self::x;\n}\n";
    let self_token = source.find("self").unwrap();
    let (line, col) = line_col(source, self_token);
    let accounting = |resolved: &str| {
        let document_module = one_occ_symbol(
            "mycrate",
            &[("a", SegmentKind::Module), ("b", SegmentKind::Module)],
            SymbolKind::Module,
            SymbolClass::InWorkspace,
            "m.rs",
            SourceRange::new(0, 0, 3, 0),
            OccurrenceRole::Definition,
        );
        let resolved_module = one_occ_symbol(
            "mycrate",
            &[
                ("a", SegmentKind::Module),
                ("b", SegmentKind::Module),
                (resolved, SegmentKind::Module),
            ],
            SymbolKind::Module,
            SymbolClass::InWorkspace,
            "m.rs",
            SourceRange::new(line, col, line, col + 4),
            OccurrenceRole::Reference,
        );
        ingest_into_new_store_accounting(
            &one_doc_index("m.rs", vec![document_module, resolved_module]),
            &[("m.rs".to_string(), source.to_string())],
        )
    };

    let control = accounting("tests");
    assert_eq!(
        control.accepted(AlignmentRule::SelfName),
        1,
        "control: `self` inside `mod tests` is the module `tests`"
    );
    let other = accounting("other");
    assert_eq!(other.accepted(AlignmentRule::SelfName), 0);
    assert_eq!(other.text_mismatch, 1, "`self` resolved to another module is refused");
}

// _(Document module derivation — inline modules)_ — an inline `mod x` that begins the file or ends
// at the end of the file is not the document's own module: the file module still decides what `self`
// denotes.
#[test]
fn inline_module_at_a_file_edge_does_not_displace_the_document_module() {
    let cases = [
        // The inline module's definition ends at the end of the file (no trailing newline).
        (
            "use self::z;\nmod x {}",
            SourceRange::new(1, 0, 1, 8),
            SourceRange::new(0, 0, 1, 8),
        ),
        // The inline module's definition begins at the start of the file.
        (
            "mod x {}\nuse self::z;\n",
            SourceRange::new(0, 0, 0, 8),
            SourceRange::new(0, 0, 2, 0),
        ),
    ];
    for (source, inline_definition, whole_document) in cases {
        let self_token = source.find("self").unwrap();
        let (line, col) = line_col(source, self_token);
        // Listed before the file module, so a wrongly accepted inline module would be found first.
        let inline = one_occ_symbol(
            "mycrate",
            &[
                ("a", SegmentKind::Module),
                ("b", SegmentKind::Module),
                ("x", SegmentKind::Module),
            ],
            SymbolKind::Module,
            SymbolClass::InWorkspace,
            "m.rs",
            inline_definition,
            OccurrenceRole::Definition,
        );
        let mut file_module = one_occ_symbol(
            "mycrate",
            &[("a", SegmentKind::Module), ("b", SegmentKind::Module)],
            SymbolKind::Module,
            SymbolClass::InWorkspace,
            "m.rs",
            whole_document,
            OccurrenceRole::Definition,
        );
        file_module.occurrences.push(ExtractedOccurrence {
            document_path: "m.rs".to_string(),
            range: SourceRange::new(line, col, line, col + 4),
            role: OccurrenceRole::Reference,
        });
        let acc = ingest_into_new_store_accounting(
            &one_doc_index("m.rs", vec![inline, file_module]),
            &[("m.rs".to_string(), source.to_string())],
        );
        assert_eq!(
            acc.accepted(AlignmentRule::SelfName),
            1,
            "`self` outside the inline module denotes the file module: {source:?}"
        );
    }
}

/// The byte offset of the `n`th (zero-based) occurrence of `needle` in `source`.
fn nth_offset(source: &str, needle: &str, n: usize) -> usize {
    source.match_indices(needle).nth(n).unwrap().0
}

/// The offset of the `n`th `fn name` item's name token in `source`.
fn fn_name_offset(source: &str, name: &str, n: usize) -> usize {
    nth_offset(source, &format!("fn {name}"), n) + 3
}

/// A workspace symbol `mycrate::<segments>` with a `name`-length token at each `(offset, role)`
/// occurrence in `m.rs`.
fn workspace_symbol(
    segments: &[(&str, SegmentKind)],
    kind: SymbolKind,
    source: &str,
    name: &str,
    occurrences: &[(usize, OccurrenceRole)],
) -> ExtractedSymbol {
    let occs: Vec<(usize, usize, OccurrenceRole)> = occurrences
        .iter()
        .map(|&(offset, role)| (offset, name.len(), role))
        .collect();
    sym_multi(
        "mycrate",
        segments,
        kind,
        SymbolClass::InWorkspace,
        "m.rs",
        &occs,
        source,
    )
}

fn ingest_single_document(source: &str, symbols: Vec<ExtractedSymbol>) -> GraphStore {
    ingest_into_new_store(
        &one_doc_index("m.rs", symbols),
        &[("m.rs".to_string(), source.to_string())],
    )
}

fn mycrate_id(segments: &[(&str, SegmentKind)]) -> CanonicalId {
    id_of_pkg("mycrate", segments)
}

const TWO_ERRORS: &str = "\
mod a {
    pub struct Error;
    impl Error {
        fn get(&self) {}
    }
}
mod b {
    pub struct Error;
    impl Error {
        fn get(&self) {}
    }
}
";

/// The two same-named types and their methods of [`TWO_ERRORS`]; `header_references` adds a
/// reference occurrence at each impl header's type name.
fn two_errors_symbols(header_references: bool) -> Vec<ExtractedSymbol> {
    let source = TWO_ERRORS;
    let mut symbols = Vec::new();
    for (module, definition, header, method) in [("a", 0, 1, 0), ("b", 2, 3, 1)] {
        let mut occurrences = vec![(nth_offset(source, "Error", definition), OccurrenceRole::Definition)];
        if header_references {
            occurrences.push((nth_offset(source, "Error", header), OccurrenceRole::Reference));
        }
        symbols.push(workspace_symbol(
            &[(module, SegmentKind::Module), ("Error", SegmentKind::Type)],
            SymbolKind::Type,
            source,
            "Error",
            &occurrences,
        ));
        symbols.push(workspace_symbol(
            &[
                (module, SegmentKind::Module),
                ("Error", SegmentKind::Type),
                ("get", SegmentKind::Method),
            ],
            SymbolKind::Method,
            source,
            "get",
            &[(fn_name_offset(source, "get", method), OccurrenceRole::Definition)],
        ));
    }
    symbols
}

fn error_type(module: &str) -> CanonicalId {
    mycrate_id(&[(module, SegmentKind::Module), ("Error", SegmentKind::Type)])
}

fn error_get(module: &str) -> CanonicalId {
    mycrate_id(&[
        (module, SegmentKind::Module),
        ("Error", SegmentKind::Type),
        ("get", SegmentKind::Method),
    ])
}

// _(An impl block's members belong to the type its self type names)_ — two workspace types share a
// name and the indexer resolved each impl header, so each method belongs to its own type.
#[test]
fn same_named_types_each_contain_their_own_impl_methods() {
    let store = ingest_single_document(TWO_ERRORS, two_errors_symbols(true));
    for module in ["a", "b"] {
        assert_eq!(
            store.containers(&error_get(module)).unwrap(),
            vec![error_type(module)],
            "module {module}"
        );
    }
}

// _(An impl block's members belong to the type its self type names)_ — with no reference at the
// header and two workspace types of that name, the name does not decide the type.
#[test]
fn unresolved_header_with_same_named_types_leaves_methods_uncontained() {
    let store = ingest_single_document(TWO_ERRORS, two_errors_symbols(false));
    for module in ["a", "b"] {
        assert_eq!(
            store.containers(&error_get(module)).unwrap(),
            Vec::<CanonicalId>::new(),
            "module {module}"
        );
    }
}

// _(An impl block's members belong to the type its self type names)_ — with no reference at the
// header and one workspace type of that name, the name decides the type.
#[test]
fn unresolved_header_with_one_named_type_contains_methods() {
    let source = "\
pub struct Widget;
impl Widget {
    fn get(&self) {}
}
";
    let widget = &[("Widget", SegmentKind::Type)];
    let get = &[("Widget", SegmentKind::Type), ("get", SegmentKind::Method)];
    let symbols = vec![
        workspace_symbol(
            widget,
            SymbolKind::Type,
            source,
            "Widget",
            &[(nth_offset(source, "Widget", 0), OccurrenceRole::Definition)],
        ),
        workspace_symbol(
            get,
            SymbolKind::Method,
            source,
            "get",
            &[(fn_name_offset(source, "get", 0), OccurrenceRole::Definition)],
        ),
    ];
    let store = ingest_single_document(source, symbols);
    assert_eq!(store.containers(&mycrate_id(get)).unwrap(), vec![mycrate_id(widget)]);
}

// _(An impl block's members belong to the type its self type names)_ — a generic self type names its
// type through the name token, so an inherent impl's methods belong to that type.
#[test]
fn generic_inherent_impl_methods_belong_to_the_named_type() {
    let source = "\
pub struct Holder<'a>(&'a str);
impl<'a> Holder<'a> {
    fn get(&self) {}
}
";
    let holder = &[("Holder", SegmentKind::Type)];
    let get = &[("Holder", SegmentKind::Type), ("get", SegmentKind::Method)];
    let symbols = vec![
        workspace_symbol(
            holder,
            SymbolKind::Type,
            source,
            "Holder",
            &[
                (nth_offset(source, "Holder", 0), OccurrenceRole::Definition),
                (nth_offset(source, "Holder", 1), OccurrenceRole::Reference),
            ],
        ),
        workspace_symbol(
            get,
            SymbolKind::Method,
            source,
            "get",
            &[(fn_name_offset(source, "get", 0), OccurrenceRole::Definition)],
        ),
    ];
    let store = ingest_single_document(source, symbols);
    assert_eq!(store.containers(&mycrate_id(get)).unwrap(), vec![mycrate_id(holder)]);
}

// _(An impl block's members belong to the type its self type names)_ — the same for a trait impl
// whose self type is generic.
#[test]
fn generic_trait_impl_methods_belong_to_the_named_type() {
    let source = "\
pub struct Holder<'a>(&'a str);
trait Tr { fn run(&self); }
impl Tr for Holder<'_> {
    fn run(&self) {}
}
";
    let holder = &[("Holder", SegmentKind::Type)];
    let run = &[("Holder", SegmentKind::Type), ("run", SegmentKind::Method)];
    let symbols = vec![
        workspace_symbol(
            holder,
            SymbolKind::Type,
            source,
            "Holder",
            &[
                (nth_offset(source, "Holder", 0), OccurrenceRole::Definition),
                (nth_offset(source, "Holder", 1), OccurrenceRole::Reference),
            ],
        ),
        workspace_symbol(
            run,
            SymbolKind::Method,
            source,
            "run",
            &[(fn_name_offset(source, "run", 1), OccurrenceRole::Definition)],
        ),
    ];
    let store = ingest_single_document(source, symbols);
    assert_eq!(store.containers(&mycrate_id(run)).unwrap(), vec![mycrate_id(holder)]);
}

// _(An impl block's members belong to the type its self type names)_ — an impl whose header the
// indexer resolved to an external symbol does not attach to a workspace type of the same name; its
// method falls to the enclosing module.
#[test]
fn impl_on_external_type_is_not_contained_by_same_named_workspace_type() {
    let source = "\
pub struct Error;
mod inner {
    use anyhow::Error;
    impl Error {
        fn get(&self) {}
    }
}
";
    let inner = &[("inner", SegmentKind::Module)];
    let method = &[
        ("inner", SegmentKind::Module),
        ("Error", SegmentKind::Type),
        ("get", SegmentKind::Method),
    ];
    let symbols = vec![
        workspace_symbol(
            &[("Error", SegmentKind::Type)],
            SymbolKind::Type,
            source,
            "Error",
            &[(nth_offset(source, "Error", 0), OccurrenceRole::Definition)],
        ),
        workspace_symbol(
            inner,
            SymbolKind::Module,
            source,
            "inner",
            &[(nth_offset(source, "inner", 0), OccurrenceRole::Definition)],
        ),
        workspace_symbol(
            method,
            SymbolKind::Method,
            source,
            "get",
            &[(fn_name_offset(source, "get", 0), OccurrenceRole::Definition)],
        ),
        sym_multi(
            "anyhow",
            &[("Error", SegmentKind::Type)],
            SymbolKind::Type,
            SymbolClass::External,
            "m.rs",
            &[(nth_offset(source, "Error", 2), 5, OccurrenceRole::Reference)],
            source,
        ),
    ];
    let store = ingest_single_document(source, symbols);
    assert_eq!(store.containers(&mycrate_id(method)).unwrap(), vec![mycrate_id(inner)]);
}

// _(Reference attribution)_ — a reference inside an impl member that is not itself a persisted
// declaration attributes through the impl to the type its header names.
#[test]
fn reference_in_impl_member_attributes_to_the_header_type() {
    let source = "\
fn helper() -> usize { 0 }
mod a {
    pub struct Error;
    impl Error {
        const N: usize = 0;
    }
}
mod b {
    pub struct Error;
    impl Error {
        const N: usize = super::helper();
    }
}
";
    let helper = &[("helper", SegmentKind::Method)];
    let mut symbols = vec![workspace_symbol(
        helper,
        SymbolKind::Method,
        source,
        "helper",
        &[
            (nth_offset(source, "helper", 0), OccurrenceRole::Definition),
            (nth_offset(source, "helper", 1), OccurrenceRole::Reference),
        ],
    )];
    for (module, definition, header) in [("a", 0, 1), ("b", 2, 3)] {
        symbols.push(workspace_symbol(
            &[(module, SegmentKind::Module), ("Error", SegmentKind::Type)],
            SymbolKind::Type,
            source,
            "Error",
            &[
                (nth_offset(source, "Error", definition), OccurrenceRole::Definition),
                (nth_offset(source, "Error", header), OccurrenceRole::Reference),
            ],
        ));
    }
    let store = ingest_single_document(source, symbols);
    let uses = store.edges(EdgeKind::Uses).unwrap();
    assert!(
        uses.contains(&(error_type("b"), mycrate_id(helper))),
        "b::Error uses helper: {uses:?}"
    );
    assert!(
        !uses.contains(&(error_type("a"), mycrate_id(helper))),
        "a::Error does not use helper: {uses:?}"
    );
}

// _(An impl block's members belong to the type its self type names)_ — rust-analyzer's own index
// resolves a generic self type's header, so the methods of `impl<'a> Settings<'a>` belong to
// `Settings`.
#[test]
fn rust_analyzer_generic_impl_methods_belong_to_the_named_type() {
    let store = declaration_spans_rust_store();
    let settings = CanonicalId::from_raw("test-ws::declaration-spans::model::Settings".to_string());
    for name in ["new", "size", "combine"] {
        let candidates: Vec<CanonicalId> = store
            .symbols_by_shortname(name)
            .unwrap()
            .into_iter()
            .map(|row| row.canonical_id)
            .filter(|id| id.as_str().contains("model::") && id.as_str().contains("Settings"))
            .collect();
        assert_eq!(candidates.len(), 1, "{name}: {candidates:?}");
        assert_eq!(
            store.containers(&candidates[0]).unwrap(),
            vec![settings.clone()],
            "{name}"
        );
    }
}
