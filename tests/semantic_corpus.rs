//! Build-side semantic-corpus tests: corpus membership and content through a real build, the
//! persisted vector and lexical representations, carry-forward across rebuilds, clone-equivalence
//! keys, failed-build supersession, and semantic-index provenance.

mod support;

use silent_cartographer::graph::chunk::ChunkParams;
use silent_cartographer::graph::corpus::CORPUS_DEFINITION_VERSION;
use silent_cartographer::graph::embed::MODEL_ID;
use silent_cartographer::graph::store::GraphStore;
use silent_cartographer::graph::{ingest, ingest_with_params};
use silent_cartographer::identity::{CanonicalId, Descriptor, DescriptorSegment, SegmentKind};

use crate::support::{DOC, SOURCE, fixture_index, sources, ws};

const WS_ROOT: &str = "/test-ws";

fn ingest_fixture() -> GraphStore {
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &fixture_index(), &sources()).unwrap();
    store
}

fn id_of(segments: &[(&str, SegmentKind)]) -> CanonicalId {
    let segs: Vec<DescriptorSegment> = segments.iter().map(|(n, k)| DescriptorSegment::new(*n, *k)).collect();
    silent_cartographer::identity::project_one(&ws(), &Descriptor::new("mycrate", segs))
}

fn module_id() -> CanonicalId {
    id_of(&[("net", SegmentKind::Module)])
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

fn disconnect_id() -> CanonicalId {
    id_of(&[
        ("net", SegmentKind::Module),
        ("Client", SegmentKind::Type),
        ("disconnect", SegmentKind::Method),
    ])
}

fn open_id() -> CanonicalId {
    id_of(&[("net", SegmentKind::Module), ("open", SegmentKind::Method)])
}

// _(Every passage is represented)_ — after a build, each in-workspace symbol with persisted tier
// content contributes exactly one passage, and each passage carries at least one vector
// representation (256 little-endian f32s each) and a lexical row its words are retrievable through.
#[test]
fn every_passage_carries_both_representations() {
    let store = ingest_fixture();
    let reps = store.semantic_representations().unwrap();
    let expected = [module_id(), client_id(), connect_id(), disconnect_id(), open_id()];
    assert_eq!(reps.len(), expected.len());
    for id in &expected {
        let rep = reps
            .get(id.as_str())
            .unwrap_or_else(|| panic!("{} contributes a passage", id.as_str()));
        assert!(!rep.render.is_empty());
        assert!(!rep.embeddings.is_empty(), "at least one chunk vector per passage");
    }
    assert_eq!(store.corpus_size().unwrap(), expected.len() as u64);
    // Each passage, containers included, is retrievable through a lexical match on words only it
    // spells: the kind word of the module, the type and the function, and the method names.
    // `connect` also appears in `open`'s body, so its match excludes the function.
    for (id, expr) in [
        (module_id(), "\"module\""),
        (client_id(), "\"type\""),
        (open_id(), "\"function\""),
        (connect_id(), "\"connect\" NOT \"function\""),
        (disconnect_id(), "\"disconnect\""),
    ] {
        let hits: Vec<CanonicalId> = store
            .lexical_neighbors(expr, 10)
            .unwrap()
            .into_iter()
            .map(|(hit, _)| hit)
            .collect();
        assert_eq!(
            hits,
            std::slice::from_ref(&id),
            "the lexical signal indexes {}'s words",
            id.as_str()
        );
    }
}

// _(Leaf own-content, container interface-only, module excludes member bodies)_ — through a real
// build: a leaf method's entry carries its own source; the containing type's and module's entries
// derive from their interface tiers, so no entry carries member bodies through a container.
#[test]
fn corpus_content_splits_leaf_and_container() {
    let store = ingest_fixture();
    let reps = store.semantic_representations().unwrap();
    let connect = &reps.get(connect_id().as_str()).unwrap().render;
    assert!(connect.contains("pub fn connect(&self) {}"));
    let client = &reps.get(client_id().as_str()).unwrap().render;
    assert!(client.contains("pub struct Client"));
    assert!(
        !client.contains("pub fn connect"),
        "no member body rides through the type"
    );
    let module = &reps.get(module_id().as_str()).unwrap().render;
    assert!(
        !module.contains("pub fn open"),
        "no member body rides through the module"
    );
    assert!(!module.contains("connect(&c)"));
    // A leaf is not a container: the free function keeps its own body.
    let open = &reps.get(open_id().as_str()).unwrap().render;
    assert!(open.contains("connect(&c)"), "a leaf carries its own body");
}

/// The declaration-spans fixture identity at `path` below its package.
fn declaration_spans_id(path: &str) -> CanonicalId {
    CanonicalId::from_raw(format!("test-ws::declaration-spans::{path}"))
}

/// The declaration-spans Python fixture stores, one per committed Python indexer.
fn declaration_spans_python_stores() -> Vec<(&'static str, GraphStore)> {
    ["index.scip", "ty-scip.scip"]
        .into_iter()
        .map(|file| {
            let mut store = GraphStore::open_in_memory().unwrap();
            let index = support::declaration_spans_python_index_from(file);
            ingest(
                &mut store,
                &ws(),
                Some(WS_ROOT),
                &index,
                &support::declaration_spans_python_sources(),
            )
            .unwrap();
            (file, store)
        })
        .collect()
}

// _(A struct with fields stays a leaf)_ — no field or variant contributes a passage, so the struct
// and the enum derive their passages from their full bodies, members included.
#[test]
fn a_struct_with_fields_stays_a_leaf() {
    let mut store = GraphStore::open_in_memory().unwrap();
    let index = support::declaration_spans_rust_index();
    let sources = support::declaration_spans_rust_sources();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &sources).unwrap();
    let reps = store.semantic_representations().unwrap();
    for member in [
        "model::P::x",
        "model::P::y",
        "model::Settings::items",
        "model::Matcher::Regex",
        "model::Matcher::Suffix",
        "model::Matcher::Suffix::suffix",
    ] {
        assert!(
            !reps.contains_key(declaration_spans_id(member).as_str()),
            "{member} contributes no passage"
        );
    }
    let p = &reps[declaration_spans_id("model::P").as_str()].render;
    assert!(p.ends_with("pub struct P { pub x: u32, pub y: u32 }"), "{p}");
    let matcher = &reps[declaration_spans_id("model::Matcher").as_str()].render;
    assert!(matcher.contains("Suffix { suffix: String }"), "{matcher}");
}

// _(A Python class's attributes contribute nothing)_ — a class holding only class-level variables
// is a leaf: it has no passage for any of them and its passage derives from its own source.
#[test]
fn a_python_class_with_only_attributes_stays_a_leaf() {
    for (file, store) in declaration_spans_python_stores() {
        let reps = store.semantic_representations().unwrap();
        for attribute in ["host", "port", "paths"] {
            let id = declaration_spans_id(&format!("pkg::defaults::Defaults::{attribute}"));
            assert!(store.symbol(&id).unwrap().is_some(), "{file}: {attribute} is persisted");
            assert!(!reps.contains_key(id.as_str()), "{file}: {attribute} has no passage");
        }
        let class = &reps[declaration_spans_id("pkg::defaults::Defaults").as_str()].render;
        assert!(class.contains("host = \"localhost\""), "{file}: {class}");
        assert!(class.contains("\"/health\""), "{file}: {class}");
    }
}

// _(A module-level variable contributes its statement)_
#[test]
fn a_module_level_variable_contributes_its_statement() {
    for (file, store) in declaration_spans_python_stores() {
        let reps = store.semantic_representations().unwrap();
        let render = &reps[declaration_spans_id("pkg::config::DEFAULT_PORTS").as_str()].render;
        assert!(
            render.ends_with("DEFAULT_PORTS = {\"http\": 80, \"https\": 443}"),
            "{file}: {render}"
        );
        assert!(
            render.contains("pkg config"),
            "{file}: the identity leads the render: {render}"
        );
    }
}

// _(A module holding only variables contributes its interface)_ — the module's passage derives from
// its interface tier, not its source, and each variable has a passage of its own.
#[test]
fn a_module_holding_only_variables_contributes_its_interface() {
    for (file, store) in declaration_spans_python_stores() {
        let reps = store.semantic_representations().unwrap();
        let module = store
            .symbol(&declaration_spans_id("pkg::constants"))
            .unwrap()
            .expect("the module is persisted");
        let render = &reps[module.canonical_id.as_str()].render;
        assert!(
            render.ends_with(module.interface_text.as_deref().unwrap()),
            "{file}: {render}"
        );
        assert!(
            !render.contains("1.0"),
            "{file}: no variable body rides through the module: {render}"
        );
        for variable in ["NAME", "VERSION", "PENDING"] {
            let id = declaration_spans_id(&format!("pkg::constants::{variable}"));
            assert!(reps.contains_key(id.as_str()), "{file}: {variable} has a passage");
        }
    }
}

// _(Scenario: Rebuilt representations are identical)_ — a second build over identical sources yields
// byte-identical representations. The second build necessarily runs through the carry-forward path:
// every render is unchanged, so every vector is carried rather than re-embedded, and the contract
// makes that unobservable.
#[test]
fn rebuild_over_unchanged_sources_is_idempotent_through_carry_forward() {
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &fixture_index(), &sources()).unwrap();
    let first = store.semantic_representations().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &fixture_index(), &sources()).unwrap();
    let second = store.semantic_representations().unwrap();
    assert_eq!(first, second);
}

// _(An edited symbol is re-represented; the skip is bypassed)_ — editing one leaf's body re-derives
// that entry from the new content in the same build where an unchanged sibling's representation is
// carried forward byte-identically.
#[test]
fn edited_symbol_reembeds_while_unchanged_sibling_carries_forward() {
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &fixture_index(), &sources()).unwrap();
    let first = store.semantic_representations().unwrap();
    let open_keys_before = store.clone_keys_of(&open_id()).unwrap().expect("a leaf carries keys");

    // Edit `open`'s body on a line carrying no fixture occurrence, leaving every occurrence range
    // valid: the trailing expression `c` gains a method call.
    let edited = SOURCE.replace("\n        c\n", "\n        c.reconnect_timeout()\n");
    assert_ne!(edited, SOURCE, "the edit applies");
    let edited_sources = vec![(DOC.to_string(), edited)];
    ingest(&mut store, &ws(), Some(WS_ROOT), &fixture_index(), &edited_sources).unwrap();
    let second = store.semantic_representations().unwrap();

    // The persisted clone keys are the new build's: the edited source spells a different token
    // sequence, so both keys change — the prior build's keys are wholly superseded.
    let open_keys_after = store.clone_keys_of(&open_id()).unwrap().expect("a leaf carries keys");
    assert_ne!(open_keys_before, open_keys_after, "keys follow the build");

    let open_before = first.get(open_id().as_str()).unwrap();
    let open_after = second.get(open_id().as_str()).unwrap();
    assert!(
        open_after.render.contains("reconnect_timeout"),
        "derived from the new content"
    );
    assert_ne!(
        open_before.embeddings, open_after.embeddings,
        "re-embedded, not carried"
    );

    let connect_before = first.get(connect_id().as_str()).unwrap();
    let connect_after = second.get(connect_id().as_str()).unwrap();
    assert_eq!(
        connect_before, connect_after,
        "the unchanged sibling is carried forward"
    );
}

// _(Representations of vanished symbols do not linger)_ — rebuilding from sources that no longer
// contain a symbol leaves no representation for it retrievable.
#[test]
fn vanished_symbol_representations_do_not_linger() {
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &fixture_index(), &sources()).unwrap();
    assert!(
        store
            .semantic_representations()
            .unwrap()
            .contains_key(open_id().as_str())
    );

    let mut without_open = fixture_index();
    without_open.symbols.retain(|sym| {
        sym.descriptor
            .as_ref()
            .is_none_or(|d| d.terminal_name() != Some("open"))
    });
    ingest(&mut store, &ws(), Some(WS_ROOT), &without_open, &sources()).unwrap();
    let reps = store.semantic_representations().unwrap();
    assert!(
        !reps.contains_key(open_id().as_str()),
        "the vanished symbol left nothing"
    );
    assert!(reps.contains_key(connect_id().as_str()), "surviving symbols remain");
}

// _(A build that fails mid-way leaves the prior build's representations intact)_ — the semantic
// tables live inside the build transaction: a transaction abandoned after clearing rolls back, and
// the prior build's representations stay authoritative.
//
// This proves the store's rollback of an abandoned build transaction, not that `ingest` runs the
// clear and every write inside one transaction. The failure is simulated by dropping the guard
// rather than injected through `ingest`: after the clear, every fallible call in `ingest` is a
// store write no public input can make fail on a healthy store.
#[test]
fn failed_build_leaves_prior_representations_authoritative() {
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &fixture_index(), &sources()).unwrap();
    let before = store.semantic_representations().unwrap();
    assert!(!before.is_empty());

    {
        let tx = store.begin_build().unwrap();
        store.clear_derived().unwrap();
        assert!(store.semantic_representations().unwrap().is_empty());
        drop(tx); // The build fails: no commit.
    }

    assert_eq!(store.semantic_representations().unwrap(), before);
}

// _(Identity recorded and retrievable; defaults apply when unsupplied)_ — after a build, the
// store's provenance carries the embedding model identity, the corpus definition version, and the
// chunk parameters that produced the representations; a build run without explicit parameters
// records the recommended defaults.
#[test]
fn semantic_index_identity_is_recorded() {
    let store = ingest_fixture();
    let identity = store
        .semantic_index_identity()
        .unwrap()
        .expect("a build records identity");
    assert_eq!(identity.model_identity, MODEL_ID);
    assert_eq!(identity.corpus_definition_version, CORPUS_DEFINITION_VERSION);
    assert_eq!(
        identity.chunk_params,
        ChunkParams::default(),
        "an unparameterized build records the recommended defaults"
    );
}

// _(A name-only symbol contributes nothing)_ — a parameter-like symbol, whose name span matches no
// declaration so every tier degrades to its bare name token, yields no passage and no clone
// keys, while the real declaration beside it still contributes.
#[test]
fn a_name_only_symbol_contributes_no_passage_and_no_keys() {
    use silent_cartographer::semantic::model::{OccurrenceRole, SourceRange, SymbolClass, SymbolKind};

    use crate::support::{id_of_pkg, line_col, one_doc_index, one_occ_symbol};

    let doc = "shout.rs";
    let source = "pub fn shout(word: &str) -> String {\n    word.to_uppercase()\n}\n";
    let sym = |name: &str, kind, offset: usize| {
        let (line, col) = line_col(source, offset);
        one_occ_symbol(
            "paramcrate",
            &[(name, silent_cartographer::identity::SegmentKind::Method)],
            kind,
            SymbolClass::InWorkspace,
            doc,
            SourceRange::new(line, col, line, col + name.len() as u32),
            OccurrenceRole::Definition,
        )
    };
    let shout = sym("shout", SymbolKind::Function, source.find("shout").unwrap());
    // The parameter token inside the signature: no declaration has this name span, so its content
    // degrades to the bare name.
    let word = sym("word", SymbolKind::Other, source.find("word").unwrap());
    let index = one_doc_index(doc, vec![shout, word]);
    let srcs = vec![(doc.to_string(), source.to_string())];
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &srcs).unwrap();

    let seg = silent_cartographer::identity::SegmentKind::Method;
    let shout_id = id_of_pkg("paramcrate", &[("shout", seg)]);
    let word_id = id_of_pkg("paramcrate", &[("word", seg)]);
    let reps = store.semantic_representations().unwrap();
    let shout = reps.get(shout_id.as_str()).expect("the real declaration contributes");
    assert!(
        shout.render.contains("to_uppercase"),
        "the enclosing function stays a leaf: containment over a name-only symbol does not evict its body"
    );
    assert!(
        !reps.contains_key(word_id.as_str()),
        "the name-only symbol contributes nothing"
    );
    assert!(store.clone_keys_of(&shout_id).unwrap().is_some());
    assert_eq!(
        store.clone_keys_of(&word_id).unwrap(),
        None,
        "no keys for a name-only symbol"
    );
}

// _(Leaf own-content, container interface-only, module excludes member bodies)_ — a module that
// encloses no declaration is a leaf: it keeps its own source, and its clone keys, rather than its
// interface tier.
#[test]
fn a_module_enclosing_nothing_is_a_leaf() {
    use silent_cartographer::semantic::model::{OccurrenceRole, SourceRange, SymbolClass, SymbolKind};

    use crate::support::{id_of_pkg, one_doc_index, one_occ_symbol};

    let doc = "src/empty.rs";
    let source = "pub mod empty {\n    // intentionally blank\n}\n";
    let seg = SegmentKind::Module;
    let module = one_occ_symbol(
        "emptycrate",
        &[("empty", seg)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        doc,
        SourceRange::new(0, 8, 0, 13),
        OccurrenceRole::Definition,
    );
    let index = one_doc_index(doc, vec![module]);
    let srcs = vec![(doc.to_string(), source.to_string())];
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &srcs).unwrap();

    let id = id_of_pkg("emptycrate", &[("empty", seg)]);
    let reps = store.semantic_representations().unwrap();
    let render = &reps.get(id.as_str()).expect("the module contributes").render;
    assert!(
        render.contains("intentionally blank"),
        "a module with no members carries its own source: {render}"
    );
    assert!(store.clone_keys_of(&id).unwrap().is_some(), "a leaf carries keys");
}

// _(Leaves carry clone keys; a container carries none)_ — the fixture's methods are leaves and
// carry both keys; the containing type and module carry none. `connect` and `disconnect` are
// consistent renamings of each other, so they share the substitution-insensitive key while their
// formatting-insensitive keys differ.
#[test]
fn clone_keys_cover_leaves_and_never_containers() {
    let store = ingest_fixture();
    let connect = store
        .clone_keys_of(&connect_id())
        .unwrap()
        .expect("a leaf carries keys");
    let disconnect = store
        .clone_keys_of(&disconnect_id())
        .unwrap()
        .expect("a leaf carries keys");
    assert_ne!(
        connect.0, disconnect.0,
        "different spellings, different formatting keys"
    );
    assert_eq!(
        connect.1, disconnect.1,
        "a consistent renaming shares the substitution key"
    );
    assert_eq!(
        store.clone_keys_of(&client_id()).unwrap(),
        None,
        "a type container carries no key"
    );
    assert_eq!(
        store.clone_keys_of(&module_id()).unwrap(),
        None,
        "a module carries no key"
    );
}

// _(Module passage excludes member bodies)_ — a module whose document opens with module
// documentation contributes that documentation and none of its members' bodies, while each member
// stays a leaf carrying its own body, on both backends.
#[test]
fn a_documented_module_passage_carries_its_documentation_and_no_member_bodies() {
    use silent_cartographer::graph::syntax::Language;
    use silent_cartographer::semantic::model::SymbolKind;

    use crate::support::{Decl, decl_id, declared_store};

    const MELT: &[(&str, SegmentKind)] = &[("melt_rate", SegmentKind::Method)];
    const FREEZE: &[(&str, SegmentKind)] = &[("freeze_rate", SegmentKind::Method)];
    let decls = [
        Decl {
            segments: MELT,
            kind: SymbolKind::Function,
            within: "melt_rate",
        },
        Decl {
            segments: FREEZE,
            kind: SymbolKind::Function,
            within: "freeze_rate",
        },
    ];
    for (language, doc, source) in [
        (
            Language::Rust,
            "src/glacier.rs",
            "//! Telemetry for glacier monitoring.\n\npub fn melt_rate(depth: u32) -> u32 { depth * 31 }\n\n\
             pub fn freeze_rate(depth: u32) -> u32 { depth * 47 }\n",
        ),
        (
            Language::Python,
            "glacier.py",
            "\"\"\"Telemetry for glacier monitoring.\"\"\"\n\n\ndef melt_rate(depth):\n    return depth * 31\n\n\n\
             def freeze_rate(depth):\n    return depth * 47\n",
        ),
    ] {
        let store = declared_store(language, doc, source, &decls);
        let reps = store.semantic_representations().unwrap();
        let render_of = |segments: &[(&str, SegmentKind)]| {
            &reps
                .get(decl_id(segments).as_str())
                .unwrap_or_else(|| panic!("{language:?}: the symbol contributes a passage"))
                .render
        };
        let module = render_of(&[("module", SegmentKind::Module)]);
        assert!(
            module.contains("glacier monitoring"),
            "{language:?}: the module passage carries the documentation: {module}"
        );
        assert!(
            !module.contains("depth * 31") && !module.contains("depth * 47"),
            "{language:?}: no member body rides through the module: {module}"
        );
        assert!(
            render_of(MELT).contains("depth * 31"),
            "{language:?}: a member is a leaf carrying its own body"
        );
    }
}

// _(Container contributes its interface only — equal-span boundary)_ — a file module whose span
// exactly equals its sole declaration's span (a file with no trailing newline) is still the
// container: its entry derives from its interface tier, never the whole document, and the
// declaration stays a leaf carrying its own body.
#[test]
fn an_equal_span_module_still_contributes_interface_only() {
    use silent_cartographer::identity::SegmentKind;
    use silent_cartographer::semantic::model::{OccurrenceRole, SourceRange, SymbolClass, SymbolKind};

    use crate::support::{id_of_pkg, line_col, one_doc_index, one_occ_symbol};

    // No trailing newline: the function's full span is the whole document, equal to the module's.
    let source = "fn only_child() { leak_marker_body() }";
    let doc = "solo_mod.rs";
    let len = source.len() as u32;
    let (l, c) = line_col(source, source.find("only_child").unwrap());
    let module = one_occ_symbol(
        "probecrate",
        &[("solo_mod", SegmentKind::Module)],
        SymbolKind::Module,
        SymbolClass::InWorkspace,
        doc,
        SourceRange::new(0, 0, 0, len),
        OccurrenceRole::Definition,
    );
    let child = one_occ_symbol(
        "probecrate",
        &[("solo_mod", SegmentKind::Module), ("only_child", SegmentKind::Method)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        doc,
        SourceRange::new(l, c, l, c + 10),
        OccurrenceRole::Definition,
    );
    let index = one_doc_index(doc, vec![module, child]);
    let srcs = vec![(doc.to_string(), source.to_string())];
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &index, &srcs).unwrap();

    let reps = store.semantic_representations().unwrap();
    let module_render = &reps
        .get(id_of_pkg("probecrate", &[("solo_mod", SegmentKind::Module)]).as_str())
        .expect("the module contributes a passage")
        .render;
    assert!(
        !module_render.contains("leak_marker_body"),
        "the equal-span module contributes its interface, not the document: {module_render}"
    );
    let child_render = &reps
        .get(
            id_of_pkg(
                "probecrate",
                &[("solo_mod", SegmentKind::Module), ("only_child", SegmentKind::Method)],
            )
            .as_str(),
        )
        .expect("the declaration contributes a passage")
        .render;
    assert!(
        child_render.contains("leak_marker_body"),
        "the declaration stays a leaf carrying its own body: {child_render}"
    );
}

/// A chunk size small enough that the fixture's `open` function splits into several chunks, yet
/// large enough that its identity head fits the header budget untrimmed.
fn small_params() -> ChunkParams {
    ChunkParams {
        chunk_size: 32,
        overlap: 0,
    }
}

// _(Parameters recorded with the build)_ — a build run with explicit chunk parameters records the
// supplied values in the semantic-index identity, and its vectors derive from them: under a size
// the long leaf exceeds, that passage is represented by several chunks.
#[test]
fn explicit_parameters_are_recorded_and_shape_the_vectors() {
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest_with_params(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &fixture_index(),
        &sources(),
        &small_params(),
    )
    .unwrap();

    let identity = store.semantic_index_identity().unwrap().expect("identity recorded");
    assert_eq!(
        identity.chunk_params,
        small_params(),
        "the supplied values are recorded"
    );
    let open_vectors = store.chunk_vectors_of(&open_id()).unwrap();
    assert!(open_vectors.len() > 1, "the long leaf splits under the small size");
    assert!(
        store.chunk_count().unwrap() > store.corpus_size().unwrap(),
        "the vector table holds more chunks than passages"
    );
}

// _(Changed parameters re-derive every vector)_ — rebuilding the same sources at a different chunk
// size yields exactly the representations a fresh build at that size yields: no vector from the
// prior regime survives, observable because a fresh store never held one.
#[test]
fn a_changed_chunk_size_rederives_every_vector() {
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest(&mut store, &ws(), Some(WS_ROOT), &fixture_index(), &sources()).unwrap();
    let before = store.semantic_representations().unwrap();
    ingest_with_params(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &fixture_index(),
        &sources(),
        &small_params(),
    )
    .unwrap();
    let after = store.semantic_representations().unwrap();

    let mut fresh_store = GraphStore::open_in_memory().unwrap();
    ingest_with_params(
        &mut fresh_store,
        &ws(),
        Some(WS_ROOT),
        &fixture_index(),
        &sources(),
        &small_params(),
    )
    .unwrap();
    let fresh = fresh_store.semantic_representations().unwrap();

    assert_eq!(after, fresh, "the rebuild equals a from-scratch build at the new size");
    let open_after = after.get(open_id().as_str()).unwrap();
    let open_before = before.get(open_id().as_str()).unwrap();
    assert!(
        open_after.embeddings.len() > 1,
        "the long leaf splits under the new size"
    );
    assert_ne!(
        open_before.embeddings, open_after.embeddings,
        "the passage's vectors derive from the new chunk size"
    );
}

// _(Scenario: Rebuilt representations are identical — explicit-parameter arm)_ — a second build under
// the same explicit parameters yields byte-identical representations through carry-forward.
#[test]
fn rebuild_under_unchanged_explicit_parameters_is_identical() {
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest_with_params(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &fixture_index(),
        &sources(),
        &small_params(),
    )
    .unwrap();
    let first = store.semantic_representations().unwrap();
    ingest_with_params(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &fixture_index(),
        &sources(),
        &small_params(),
    )
    .unwrap();
    let second = store.semantic_representations().unwrap();
    assert_eq!(first, second);
}

// _(Every chunk carries its passage's header)_ — the persisted vectors of a split passage are
// exactly the embeddings of the header-carrying chunks the splitter derives from the same tiers,
// and each of those chunks opens with the passage's identity head.
#[test]
fn persisted_chunk_vectors_match_the_header_carrying_chunks() {
    use silent_cartographer::graph::chunk::{PassageHeader, split_passage};
    use silent_cartographer::graph::corpus::{CorpusSource, assemble};
    use silent_cartographer::graph::embed::{embed, vector_bytes};
    use silent_cartographer::graph::range::ByteSpan;
    use silent_cartographer::graph::syntax::{Language, SyntaxTree};

    let mut store = GraphStore::open_in_memory().unwrap();
    ingest_with_params(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &fixture_index(),
        &sources(),
        &small_params(),
    )
    .unwrap();

    // Recompute the passage from the persisted tiers, exactly as the build assembles it.
    let row = store.symbol(&open_id()).unwrap().expect("the leaf is persisted");
    let source = CorpusSource {
        canonical_id: &row.canonical_id,
        display_name: &row.display_name,
        kind: &row.kind,
        document_path: row.document_path.as_deref(),
        span: row.span.map(|(start, end)| ByteSpan { start, end }),
        signature_text: row.signature_text.as_deref(),
        interface_text: row.interface_text.as_deref(),
        span_text: row.span_text.as_deref(),
        contains_persisted: false,
    };
    let passages = assemble(&[source]);
    let passage = &passages[0];
    let tree = SyntaxTree::parse(SOURCE, Language::Rust).unwrap();
    let (_, span) = passage
        .content_location
        .clone()
        .expect("a leaf's content has a location");
    let header = PassageHeader {
        identity: &passage.header_identity,
        documentation: passage.documentation.as_deref(),
    };
    let chunks = split_passage(&header, &passage.content, Some((&tree, span)), &small_params());

    let stored = store.chunk_vectors_of(&open_id()).unwrap();
    assert!(chunks.len() > 1, "the passage splits");
    assert_eq!(stored.len(), chunks.len(), "one persisted vector per chunk");
    for (chunk, stored_bytes) in chunks.iter().zip(&stored) {
        assert!(
            chunk.text.starts_with(&passage.header_identity),
            "every chunk opens with the passage's identity head"
        );
        assert!(
            silent_cartographer::graph::embed::count_tokens(&chunk.text) <= small_params().chunk_size,
            "no chunk the build embeds exceeds the supplied size, header included"
        );
        assert_eq!(
            *stored_bytes,
            vector_bytes(&embed(&chunk.text)),
            "the persisted vector is the embedding of the header-carrying chunk"
        );
    }
}

// _(Chunks begin and end at statements)_ — a Python function that exceeds the chunk size is
// persisted as several chunks, each of which holds only whole statement lines of the function and
// is the one whose embedding the store holds.
#[test]
fn python_chunks_begin_and_end_at_statements() {
    use silent_cartographer::graph::chunk::{PassageHeader, split_passage};
    use silent_cartographer::graph::corpus::{CorpusSource, assemble};
    use silent_cartographer::graph::embed::{embed, vector_bytes};
    use silent_cartographer::graph::range::ByteSpan;
    use silent_cartographer::graph::syntax::{Language, SyntaxTree};
    use silent_cartographer::semantic::model::SymbolKind;

    use crate::support::{Decl, decl_id, declared_index};

    const READINGS: &[(&str, SegmentKind)] = &[("accumulate_readings", SegmentKind::Method)];
    let doc = "readings.py";
    let source = "\
def accumulate_readings(samples):
    total = 0
    peak = 0
    for sample in samples:
        total += sample
    if total > peak:
        peak = total
    average = total / len(samples)
    deviation = peak - average
    return average + deviation
";
    let params = ChunkParams {
        chunk_size: 30,
        overlap: 0,
    };
    let index = declared_index(
        Language::Python,
        doc,
        source,
        &[Decl {
            segments: READINGS,
            kind: SymbolKind::Function,
            within: "accumulate_readings",
        }],
    );
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest_with_params(
        &mut store,
        &ws(),
        Some(WS_ROOT),
        &index,
        &[(doc.to_string(), source.to_string())],
        &params,
    )
    .unwrap();

    // The chunks the persisted vectors correspond to, from the persisted tiers.
    let id = decl_id(READINGS);
    let row = store.symbol(&id).unwrap().expect("the function is persisted");
    let corpus_source = CorpusSource {
        canonical_id: &row.canonical_id,
        display_name: &row.display_name,
        kind: &row.kind,
        document_path: row.document_path.as_deref(),
        span: row.span.map(|(start, end)| ByteSpan { start, end }),
        signature_text: row.signature_text.as_deref(),
        interface_text: row.interface_text.as_deref(),
        span_text: row.span_text.as_deref(),
        contains_persisted: false,
    };
    let passages = assemble(&[corpus_source]);
    let passage = &passages[0];
    let tree = SyntaxTree::parse(source, Language::Python).unwrap();
    let (_, span) = passage
        .content_location
        .clone()
        .expect("a leaf's content has a location");
    let header = PassageHeader {
        identity: &passage.header_identity,
        documentation: passage.documentation.as_deref(),
    };
    let chunks = split_passage(&header, &passage.content, Some((&tree, span)), &params);

    let stored = store.chunk_vectors_of(&id).unwrap();
    assert!(chunks.len() > 2, "the function splits into several chunks");
    assert_eq!(stored.len(), chunks.len(), "one persisted vector per chunk");
    let statement_lines: Vec<&str> = source.lines().map(str::trim).collect();
    for (chunk, stored_bytes) in chunks.iter().zip(&stored) {
        assert_eq!(*stored_bytes, vector_bytes(&embed(&chunk.text)), "{}", chunk.text);
        let body = chunk
            .text
            .strip_prefix(passage.header_identity.as_str())
            .expect("every chunk opens with the passage's identity head");
        let lines: Vec<&str> = body.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
        assert!(!lines.is_empty(), "the chunk carries code beyond its header");
        for line in lines {
            assert!(
                statement_lines.contains(&line),
                "{line:?} is a whole statement line of the function, not a fragment: {}",
                chunk.text
            );
        }
    }
}

const FRAGMENT_PACKAGE: &str = "fragcrate";

/// A type holding a short method and a method long enough to carry fingerprints; `operator` is the
/// operator spelled in every statement of the long method.
fn fragment_source(operator: &str) -> String {
    let statements: String = (0..8)
        .map(|i| format!("        let v{i} = 1 {operator} 2;\n"))
        .collect();
    format!(
        "pub struct Holder;\nimpl Holder {{\n    pub fn tiny(&self) {{}}\n    pub fn long(&self) {{\n{statements}    }}\n}}\n"
    )
}

fn fragment_id(segments: &[(&str, SegmentKind)]) -> CanonicalId {
    crate::support::id_of_pkg(FRAGMENT_PACKAGE, segments)
}

fn holder_id() -> CanonicalId {
    fragment_id(&[("Holder", SegmentKind::Type)])
}

fn tiny_id() -> CanonicalId {
    fragment_id(&[("Holder", SegmentKind::Type), ("tiny", SegmentKind::Method)])
}

fn long_id() -> CanonicalId {
    fragment_id(&[("Holder", SegmentKind::Type), ("long", SegmentKind::Method)])
}

/// Ingest `source` as the fragment fixture into `store`.
fn ingest_fragment_source(store: &mut GraphStore, source: &str) {
    use silent_cartographer::semantic::model::{OccurrenceRole, SourceRange, SymbolClass, SymbolKind};

    use crate::support::{line_col, one_doc_index, one_occ_symbol};

    let doc = "holder.rs";
    let sym = |segments: &[(&str, SegmentKind)], kind| {
        let name = segments.last().unwrap().0;
        let (line, col) = line_col(source, source.find(name).unwrap());
        one_occ_symbol(
            FRAGMENT_PACKAGE,
            segments,
            kind,
            SymbolClass::InWorkspace,
            doc,
            SourceRange::new(line, col, line, col + name.len() as u32),
            OccurrenceRole::Definition,
        )
    };
    let holder = [("Holder", SegmentKind::Type)];
    let tiny = [("Holder", SegmentKind::Type), ("tiny", SegmentKind::Method)];
    let long = [("Holder", SegmentKind::Type), ("long", SegmentKind::Method)];
    let index = one_doc_index(
        doc,
        vec![
            sym(&holder, SymbolKind::Type),
            sym(&tiny, SymbolKind::Method),
            sym(&long, SymbolKind::Method),
        ],
    );
    ingest(
        store,
        &ws(),
        Some(WS_ROOT),
        &index,
        &[(doc.to_string(), source.to_string())],
    )
    .unwrap();
}

fn fragment_store(operator: &str) -> GraphStore {
    let mut store = GraphStore::open_in_memory().unwrap();
    ingest_fragment_source(&mut store, &fragment_source(operator));
    store
}

// _(A leaf contributes evidence; a container contributes none)_ — a long method holds
// fingerprints; the containing type and a method shorter than the guaranteed length hold none,
// though the short method still records its token count beside its keys.
#[test]
fn only_long_leaves_hold_fragment_fingerprints() {
    let store = fragment_store("+");
    assert!(!store.clone_fingerprints_of(&long_id()).unwrap().is_empty());
    assert!(store.clone_fingerprints_of(&holder_id()).unwrap().is_empty());
    assert!(store.clone_fingerprints_of(&tiny_id()).unwrap().is_empty());
    assert!(store.clone_token_count_of(&tiny_id()).unwrap().is_some());
    assert_eq!(store.clone_token_count_of(&holder_id()).unwrap(), None);
}

// _(Scenarios: Rebuilt shared-fragment evidence is identical; Evidence of a changed leaf is
// replaced)_ — a second build over the same source yields identical rows; after the source changes,
// the rows equal a fresh build of the new source and differ from the old ones.
#[test]
fn fragment_fingerprints_follow_the_build() {
    let mut store = fragment_store("+");
    let first = store.clone_fingerprints_of(&long_id()).unwrap();
    ingest_fragment_source(&mut store, &fragment_source("+"));
    assert_eq!(store.clone_fingerprints_of(&long_id()).unwrap(), first);

    ingest_fragment_source(&mut store, &fragment_source("*"));
    let second = store.clone_fingerprints_of(&long_id()).unwrap();
    assert_ne!(second, first);
    assert_eq!(second, fragment_store("*").clone_fingerprints_of(&long_id()).unwrap());
    let (hash, ordinal) = first[0];
    assert!(
        !store
            .symbols_with_fingerprint(hash)
            .unwrap()
            .contains(&(long_id(), ordinal)),
        "no row from the prior source remains"
    );
}

// _(Scenarios: Rebuilt shared-fragment evidence is identical; Evidence of a changed leaf is
// replaced)_ — on Python, and on a function that contains a nested function, whose evidence is that
// of its own code.
#[test]
fn fragment_fingerprints_follow_the_build_for_python_and_nested_functions() {
    use silent_cartographer::graph::syntax::Language;
    use silent_cartographer::semantic::model::SymbolKind;

    use crate::support::{Decl, decl_id, declared_index};

    const OUTER: &[(&str, SegmentKind)] = &[("outer", SegmentKind::Method)];
    const INNER: &[(&str, SegmentKind)] = &[("outer", SegmentKind::Method), ("inner", SegmentKind::Method)];

    // `operator` is spelled in every statement of the outer function's own code.
    let source = |language: Language, nested: bool, operator: &str| -> String {
        let statements = |indent: &str, line: &dyn Fn(usize) -> String| -> String {
            (0..8).map(|i| format!("{indent}{}\n", line(i))).collect()
        };
        match (language, nested) {
            (Language::Rust, true) => format!(
                "pub fn outer(x: u32) -> u32 {{\n{}    fn inner(y: u32) -> u32 {{ y - 1 }}\n    inner(x)\n}}\n",
                statements("    ", &|i| format!("let v{i} = 1 {operator} 2;"))
            ),
            (Language::Rust, false) => format!(
                "pub fn outer(x: u32) -> u32 {{\n{}    x\n}}\n",
                statements("    ", &|i| format!("let v{i} = 1 {operator} 2;"))
            ),
            (Language::Python, true) => format!(
                "def outer(x):\n    def inner(y):\n        return y - 1\n{}    return inner(x)\n",
                statements("    ", &|i| format!("v{i} = 1 {operator} 2"))
            ),
            (Language::Python, false) => format!(
                "def outer(x):\n{}    return x\n",
                statements("    ", &|i| format!("v{i} = 1 {operator} 2"))
            ),
        }
    };
    let ingest_source = |store: &mut GraphStore, language: Language, nested: bool, operator: &str| {
        let (doc, within_inner) = match language {
            Language::Rust => ("outer.rs", "fn inner("),
            Language::Python => ("outer.py", "def inner("),
        };
        let text = source(language, nested, operator);
        let within_outer = if language == Language::Rust {
            "pub fn outer("
        } else {
            "def outer("
        };
        let mut decls = vec![Decl {
            segments: OUTER,
            kind: SymbolKind::Function,
            within: within_outer,
        }];
        if nested {
            decls.push(Decl {
                segments: INNER,
                kind: SymbolKind::Function,
                within: within_inner,
            });
        }
        let index = declared_index(language, doc, &text, &decls);
        ingest(store, &ws(), Some(WS_ROOT), &index, &[(doc.to_string(), text)]).unwrap();
    };
    for (language, nested) in [
        (Language::Rust, true),
        (Language::Python, false),
        (Language::Python, true),
    ] {
        let case = format!("{language:?} nested={nested}");
        let outer = decl_id(OUTER);
        let mut store = GraphStore::open_in_memory().unwrap();
        ingest_source(&mut store, language, nested, "+");
        let first = store.clone_fingerprints_of(&outer).unwrap();
        assert!(!first.is_empty(), "{case}");
        ingest_source(&mut store, language, nested, "+");
        assert_eq!(store.clone_fingerprints_of(&outer).unwrap(), first, "{case}");

        ingest_source(&mut store, language, nested, "*");
        let second = store.clone_fingerprints_of(&outer).unwrap();
        assert_ne!(second, first, "{case}");
        let mut fresh = GraphStore::open_in_memory().unwrap();
        ingest_source(&mut fresh, language, nested, "*");
        assert_eq!(second, fresh.clone_fingerprints_of(&outer).unwrap(), "{case}");
        let (hash, ordinal) = first[0];
        assert!(
            !store
                .symbols_with_fingerprint(hash)
                .unwrap()
                .contains(&(outer.clone(), ordinal)),
            "{case}: no row from the prior source remains"
        );
    }
}

// _(A failed build leaves prior evidence authoritative)_ — a build abandoned after clearing rolls
// back, as for the representations. Like that test, it proves the store's rollback, not that
// `ingest` runs inside a single transaction.
#[test]
fn failed_build_leaves_prior_fingerprints_authoritative() {
    let store = fragment_store("+");
    let before = store.clone_fingerprints_of(&long_id()).unwrap();
    assert!(!before.is_empty());

    {
        let tx = store.begin_build().unwrap();
        store.clear_derived().unwrap();
        assert!(store.clone_fingerprints_of(&long_id()).unwrap().is_empty());
        drop(tx);
    }

    assert_eq!(store.clone_fingerprints_of(&long_id()).unwrap(), before);
}

// _(The build records the parameters its evidence was derived under)_.
#[test]
fn fragment_parameters_are_recorded() {
    use silent_cartographer::graph::clone::{FRAGMENT_KGRAM_LENGTH, FRAGMENT_WINDOW};

    let store = fragment_store("+");
    assert_eq!(
        store.fragment_parameters().unwrap(),
        Some((FRAGMENT_KGRAM_LENGTH, FRAGMENT_WINDOW))
    );
}
