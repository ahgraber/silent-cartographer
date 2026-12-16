//! Backend contract tests for the semantic-engine port: the mandatory extraction contract, the
//! conformance gate, provenance, and queryable feature detection.

mod support;

use std::path::Path;

use silent_cartographer::graph::store::GraphStore;
use silent_cartographer::identity::Descriptor;
use silent_cartographer::semantic::conformance;
use silent_cartographer::semantic::fixture::FixtureEngine;
use silent_cartographer::semantic::model::{
    AnalyzerProvenance, ExtractedIndex, ExtractedOccurrence, ExtractedSymbol, OccurrenceRole, OccurrenceRole::*,
    PositionEncoding, SourceDocument, SourceRange, SymbolClass, SymbolKind,
};
use silent_cartographer::semantic::rust_adapter::RustAdapter;
use silent_cartographer::semantic::{Capabilities, SemanticEngine};

// _(Mandatory extraction contract)_ — the conformance suite passes a conformant backend.
#[test]
fn conformant_backend_passes_the_suite() {
    let engine = FixtureEngine::new(support::fixture_index());
    let report = conformance::run(&engine, Path::new("."));
    assert!(
        report.is_conformant(),
        "conformant backend flagged: {:?}",
        report.violations()
    );
}

// _(Mandatory extraction contract)_ — a backend that violates a clause is reported non-conformant
// and not treated as usable.
#[test]
fn non_conformant_backend_is_rejected() {
    // A backend that produces a non-local symbol with no resolved descriptor violates the contract.
    let broken = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "src/a.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![ExtractedSymbol {
            descriptor: None,
            kind: SymbolKind::Type,
            class: SymbolClass::InWorkspace,
            occurrences: vec![ExtractedOccurrence {
                document_path: "src/a.rs".to_string(),
                range: SourceRange::new(0, 0, 0, 1),
                role: Definition,
            }],
        }],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let engine = FixtureEngine::new(broken);
    let report = conformance::run(&engine, Path::new("."));
    assert!(!report.is_conformant(), "broken backend was treated as conformant");
    assert!(
        report.violations().iter().any(|v| v.clause == "resolved-descriptor"),
        "expected a resolved-descriptor violation, got {:?}",
        report.violations()
    );
}

// _(Mandatory extraction contract)_ — each clause of the contract is violated by an index broken in
// exactly that one way, and the report names that clause and no other; a backend that cannot analyze
// is non-conformant under its own clause.
#[test]
fn each_contract_clause_is_enforced() {
    type Breakage = fn(&mut ExtractedIndex);
    let broken: [(&str, Breakage); 9] = [
        ("provenance-present", |index| index.provenance.analyzer_name.clear()),
        ("provenance-present", |index| index.provenance.analyzer_version.clear()),
        ("resolved-descriptor", |index| index.symbols[0].descriptor = None),
        ("descriptor-terminal-name", |index| {
            index.symbols[0].descriptor = Some(Descriptor::new("mycrate", Vec::new()));
        }),
        ("range-mappable", |index| {
            index.symbols[1].occurrences[0].document_path = "undeclared.rs".to_string();
        }),
        ("range-well-formed", |index| {
            index.symbols[1].occurrences[0].range = SourceRange::new(1, 5, 1, 2);
        }),
        ("role-definition", |index| {
            index
                .symbols
                .iter_mut()
                .flat_map(|s| &mut s.occurrences)
                .for_each(|o| o.role = Reference);
        }),
        ("role-reference", |index| {
            index
                .symbols
                .iter_mut()
                .flat_map(|s| &mut s.occurrences)
                .for_each(|o| o.role = Definition);
        }),
        ("range-well-formed", |index| {
            index
                .local_occurrence_ranges
                .insert(support::DOC.to_string(), vec![SourceRange::new(2, 0, 1, 0)]);
        }),
    ];

    let clauses = |index: &ExtractedIndex| -> Vec<&'static str> {
        conformance::check_index(index)
            .violations()
            .iter()
            .map(|v| v.clause)
            .collect()
    };
    assert!(
        clauses(&support::fixture_index()).is_empty(),
        "the unbroken fixture index is the control"
    );
    for (clause, breakage) in broken {
        let mut index = support::fixture_index();
        breakage(&mut index);
        assert_eq!(clauses(&index), [clause], "one breakage of the {clause} clause");
    }

    let unavailable = FixtureEngine::failing(support::provenance(), "tool not installed");
    let report = conformance::run(&unavailable, Path::new("."));
    let violations = report.violations();
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert_eq!(violations[0].clause, "analyze-succeeds");
    assert!(violations[0].detail.contains("tool not installed"), "{violations:?}");
}

// _(Backend provenance reporting)_ — an ingested index records the analyzer name and version, and
// they are retrievable from the store as the provenance of that index.
#[test]
fn ingested_index_provenance_is_retrievable() {
    let mut store = GraphStore::open_in_memory().unwrap();
    silent_cartographer::graph::ingest(
        &mut store,
        &support::ws(),
        Some("/test-ws"),
        &support::fixture_index(),
        &support::sources(),
    )
    .unwrap();
    let recorded = store.read_metadata().unwrap().expect("a build records its metadata");
    assert_eq!(recorded.provenance.analyzer_name, "rust-analyzer");
    assert_eq!(recorded.provenance.analyzer_version, "1.85.0");
}

// _(Backend provenance reporting)_ — the Rust adapter reports the analyzer's own `--version` answer
// as the version of the indexes it produces.
#[test]
fn rust_adapter_reports_the_analyzer_version() {
    let dir = tempfile::tempdir().unwrap();
    let stub = support::write_indexing_stub(dir.path(), "rust-analyzer-stub", "7.3.1");
    let adapter = RustAdapter::new(stub.to_str().unwrap()).expect("the stub answers --version");
    assert_eq!(
        adapter.provenance(),
        AnalyzerProvenance {
            analyzer_name: "rust-analyzer".to_string(),
            analyzer_version: "7.3.1".to_string(),
        }
    );
}

// _(Optional capabilities are queryable)_ — a backend declaring enclosure is reported as supplying
// it.
#[test]
fn declared_capability_is_present() {
    let engine = FixtureEngine::new(support::fixture_index()).with_capabilities(Capabilities::none().with_enclosure());
    assert!(engine.capabilities().supplies_enclosure());
}

// _(Optional capabilities are queryable)_ — a backend not declaring base-index eligibility is not
// used as a base index and its absence is explicit.
#[test]
fn undeclared_capability_is_not_assumed() {
    let engine = FixtureEngine::new(support::fixture_index()).with_capabilities(Capabilities::none().with_enclosure());
    // Enclosure is declared, base-index eligibility is not; the latter must read as explicitly
    // absent rather than inferred present.
    assert!(engine.capabilities().supplies_enclosure());
    assert!(!engine.capabilities().base_index_eligible());
}

// _(Optional capabilities are queryable — live-updates arm)_ — the live-updates capability is
// queryable: declared it reads present, undeclared it reads explicitly absent.
#[test]
fn live_updates_capability_is_queryable() {
    // A backend declaring live updates is detected present.
    let live =
        FixtureEngine::new(support::fixture_index()).with_capabilities(Capabilities::none().with_live_updates());
    assert!(live.capabilities().live_updates());

    // A backend not declaring it (the batch Rust adapter's shape) reads as explicitly absent —
    // never inferred present.
    let batch = FixtureEngine::new(support::fixture_index())
        .with_capabilities(Capabilities::none().with_enclosure().with_base_index());
    assert!(
        !batch.capabilities().live_updates(),
        "undeclared live-updates is explicit absence"
    );
}

/// Build the exemplar SCIP index (mirroring `support::SOURCE`) as `scip::types::Index`.
///
/// Symbol strings use rust-analyzer's SCIP shape; ranges are the byte-exact columns of the shared
/// fixture source.
fn exemplar_scip_index() -> scip::types::Index {
    fn occurrence(range: Vec<i32>, symbol: &str, definition: bool) -> scip::types::Occurrence {
        let mut occ = scip::types::Occurrence::new();
        occ.range = range;
        occ.symbol = symbol.to_string();
        occ.symbol_roles = if definition { 1 } else { 0 };
        occ
    }

    const NET: &str = "rust-analyzer cargo mycrate 0.1.0 net/";
    const CLIENT: &str = "rust-analyzer cargo mycrate 0.1.0 net/Client#";
    const CONNECT: &str = "rust-analyzer cargo mycrate 0.1.0 net/Client#connect().";
    const DISCONNECT: &str = "rust-analyzer cargo mycrate 0.1.0 net/Client#disconnect().";
    const OPEN: &str = "rust-analyzer cargo mycrate 0.1.0 net/open().";

    let mut doc = scip::types::Document::new();
    doc.relative_path = support::DOC.to_string();
    doc.language = "rust".to_string();
    doc.position_encoding = scip::types::PositionEncoding::UTF8CodeUnitOffsetFromLineStart.into();
    doc.occurrences = vec![
        occurrence(vec![0, 4, 7], NET, true),
        occurrence(vec![1, 15, 21], CLIENT, true),
        occurrence(vec![2, 9, 15], CLIENT, false),
        occurrence(vec![6, 21, 27], CLIENT, false),
        occurrence(vec![7, 16, 22], CLIENT, false),
        occurrence(vec![3, 15, 22], CONNECT, true),
        occurrence(vec![8, 19, 26], CONNECT, false),
        occurrence(vec![4, 15, 25], DISCONNECT, true),
        occurrence(vec![6, 11, 15], OPEN, true),
    ];

    let mut tool = scip::types::ToolInfo::new();
    tool.name = "rust-analyzer".to_string();
    tool.version = "1.85.0-fixture".to_string();
    let mut metadata = scip::types::Metadata::new();
    metadata.tool_info = protobuf::MessageField::some(tool);

    let mut index = scip::types::Index::new();
    index.metadata = protobuf::MessageField::some(metadata);
    index.documents = vec![doc];
    index
}

/// One-off generator for the checked-in fixture. Run explicitly to (re)create it:
/// `cargo test --test semantic_engine -- --ignored generate_exemplar_scip_fixture`
#[test]
#[ignore = "fixture generator; run explicitly to regenerate tests/fixtures/exemplar.scip"]
fn generate_exemplar_scip_fixture() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/exemplar.scip");
    scip::write_message_to_file(&path, exemplar_scip_index()).expect("write fixture");
    assert!(path.exists());
}

// _(Scenario: The Rust adapter passes the conformance suite)_ — a checked-in SCIP index fixture run
// through the Rust adapter's translation passes the backend conformance suite.
#[test]
fn exemplar_scip_fixture_translates_and_passes_conformance() {
    use silent_cartographer::semantic::model::SymbolClass as Class;
    use silent_cartographer::semantic::rust_adapter::translate_index;

    // Read and parse the checked-in fixture — the same bytes-on-disk path `analyze` takes after
    // `rust-analyzer scip` has written its index.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/exemplar.scip");
    let bytes = std::fs::read(&path).expect("checked-in exemplar.scip fixture present");
    let index: scip::types::Index = protobuf::Message::parse_from_bytes(&bytes).expect("valid SCIP protobuf");

    // Provenance comes from the index's recorded tool info, as the adapter reports it.
    let provenance = AnalyzerProvenance {
        analyzer_name: index.metadata.tool_info.name.clone(),
        analyzer_version: index.metadata.tool_info.version.clone(),
    };
    let translated = translate_index(&index, &provenance).expect("exemplar has readable positions");

    // The translation is substantive: the method symbol arrives in-workspace with both roles.
    let connect = translated
        .symbols
        .iter()
        .find(|s| s.terminal_name() == Some("connect"))
        .expect("connect symbol translated");
    assert_eq!(connect.class, Class::InWorkspace);
    assert!(connect.occurrences.iter().any(|o| o.role == OccurrenceRole::Definition));
    assert!(connect.occurrences.iter().any(|o| o.role == OccurrenceRole::Reference));

    // The exemplar output satisfies the mandatory extraction contract through the conformance suite.
    let engine = FixtureEngine::new(translated);
    let report = conformance::run(&engine, Path::new("."));
    assert!(
        report.is_conformant(),
        "exemplar translation must pass the conformance suite: {:?}",
        report.violations()
    );
}

/// One-off generator for the checked-in Python fixture index. Run explicitly to (re)create it:
/// `cargo test --test semantic_engine -- --ignored generate_python_conformance_scip_fixture`
///
/// Generates THROUGH the adapter (its real invocation, project-name/version flags included), never
/// through an ad-hoc tool call, so the committed bytes reflect exactly what a build would parse.
/// Needs `python3` (to create the fixture venv on first run) and `scip-python` on PATH; it refuses
/// with a clear message when either is missing.
#[test]
#[ignore = "fixture generator; needs python3 + scip-python; run explicitly to regenerate tests/fixtures/python-conformance/index.scip"]
fn generate_python_conformance_scip_fixture() {
    use silent_cartographer::semantic::python_adapter::{PythonAdapter, PythonIndexer, ResolvedEnvironment};

    let root = support::python_fixture_root();
    let venv = root.join(".venv");
    if !venv.is_dir() {
        let status = std::process::Command::new("python3")
            // Without pip: installing pip writes a `.pem` temp file, which the agent sandbox denies.
            .args(["-m", "venv", "--without-pip"])
            .arg(&venv)
            .status()
            .expect("python3 is required to create the fixture venv");
        assert!(status.success(), "python3 -m venv failed");
    }

    let indexer = PythonIndexer::ScipPython;
    let adapter = PythonAdapter::new(
        indexer,
        indexer.executable(),
        ResolvedEnvironment::from_option(venv),
        "python-conformance",
    )
    .expect("scip-python is required: npm install -g @sourcegraph/scip-python");
    let output = root.join("index.scip");
    adapter
        .write_scip_index(&root, &output)
        .expect("scip-python index runs");
    assert!(output.exists());

    // Record the tool version the committed index was generated with, inside the fixture dir.
    let version = adapter.provenance().analyzer_version;
    std::fs::write(root.join("SCIP-PYTHON-VERSION"), format!("{version}\n")).expect("record tool version");
}

/// One-off generator for the checked-in ty-scip fixture index. Run explicitly to (re)create it:
/// `cargo test --test semantic_engine -- --ignored generate_ty_scip_conformance_fixture`
///
/// Generates THROUGH the adapter, like the scip-python generator. Needs `uv` (to create the fixture
/// venv on first run, since ty-scip refuses an environment that does not exist) and `ty-scip` on PATH.
#[test]
#[ignore = "fixture generator; needs uv + ty-scip; run explicitly to regenerate tests/fixtures/python-conformance/ty-scip.scip"]
fn generate_ty_scip_conformance_fixture() {
    use silent_cartographer::semantic::python_adapter::{PythonAdapter, PythonIndexer, ResolvedEnvironment};

    let root = support::python_fixture_root();
    let venv = root.join(".venv");
    if !venv.is_dir() {
        let status = std::process::Command::new("uv")
            .args(["venv", "--no-project"])
            .arg(&venv)
            .status()
            .expect("uv is required to create the fixture venv");
        assert!(status.success(), "uv venv failed");
    }

    let indexer = PythonIndexer::TyScip;
    let adapter = PythonAdapter::new(
        indexer,
        indexer.executable(),
        ResolvedEnvironment::from_option(venv),
        "python-conformance",
    )
    .expect("ty-scip is required: uv tool install ty-scip");
    let output = root.join("ty-scip.scip");
    adapter.write_scip_index(&root, &output).expect("ty-scip index runs");
    assert!(output.exists());

    let version = adapter.provenance().analyzer_version;
    std::fs::write(root.join("TY-SCIP-VERSION"), format!("{version}\n")).expect("record tool version");
}

/// One-off generator for the checked-in Rust fixture index. Run explicitly to (re)create it:
/// `cargo test --release --test semantic_engine generate_rust_conformance_scip_fixture -- --ignored --exact`
///
/// Generates THROUGH the adapter, whose `analyze` writes `index.scip` into the project directory, so
/// the committed bytes reflect exactly what a build would parse. Needs `rust-analyzer` on PATH.
#[test]
#[ignore = "fixture generator; needs rust-analyzer; run explicitly to regenerate tests/fixtures/rust-conformance/index.scip"]
fn generate_rust_conformance_scip_fixture() {
    use silent_cartographer::semantic::SemanticEngine;
    use silent_cartographer::semantic::rust_adapter::RustAdapter;

    let root = support::rust_fixture_root();
    let adapter =
        RustAdapter::new("rust-analyzer").expect("rust-analyzer is required: rustup component add rust-analyzer");
    adapter.analyze(&root).expect("rust-analyzer scip runs");
    assert!(root.join("index.scip").exists());

    // Record the tool version the committed index was generated with, inside the fixture dir.
    let version = adapter.provenance().analyzer_version;
    std::fs::write(root.join("RUST-ANALYZER-VERSION"), format!("{version}\n")).expect("record tool version");
}

/// One-off generator for the unresolved-calls Python fixture indexes. Run explicitly to (re)create them:
/// `cargo test --test semantic_engine -- --ignored generate_unresolved_calls_python_fixture`
///
/// Generates THROUGH the adapter for both indexers, like the python-conformance generators. Needs
/// `uv`, `scip-python`, and `ty-scip` on PATH.
#[test]
#[ignore = "fixture generator; needs uv + scip-python + ty-scip; run explicitly to regenerate the unresolved-calls Python indexes"]
fn generate_unresolved_calls_python_fixture() {
    use silent_cartographer::semantic::python_adapter::{PythonAdapter, PythonIndexer, ResolvedEnvironment};

    let root = support::unresolved_calls_python_root();
    let venv = root.join(".venv");
    if !venv.is_dir() {
        let status = std::process::Command::new("uv")
            .args(["venv", "--no-project"])
            .arg(&venv)
            .status()
            .expect("uv is required to create the fixture venv");
        assert!(status.success(), "uv venv failed");
    }

    for (indexer, index_file, version_file) in [
        (PythonIndexer::ScipPython, "index.scip", "SCIP-PYTHON-VERSION"),
        (PythonIndexer::TyScip, "ty-scip.scip", "TY-SCIP-VERSION"),
    ] {
        let adapter = PythonAdapter::new(
            indexer,
            indexer.executable(),
            ResolvedEnvironment::from_option(venv.clone()),
            "unresolved-calls",
        )
        .expect(
            "scip-python (npm install -g @sourcegraph/scip-python) and ty-scip (uv tool install ty-scip) are required",
        );
        let output = root.join(index_file);
        adapter.write_scip_index(&root, &output).expect("indexer runs");
        assert!(output.exists());
        let version = adapter.provenance().analyzer_version;
        std::fs::write(root.join(version_file), format!("{version}\n")).expect("record tool version");
    }
}

/// One-off generator for the unresolved-calls Rust fixture index. Run explicitly to (re)create it:
/// `cargo test --release --test semantic_engine generate_unresolved_calls_rust_fixture -- --ignored --exact`
///
/// Generates THROUGH the adapter. Needs `rust-analyzer` on PATH.
#[test]
#[ignore = "fixture generator; needs rust-analyzer; run explicitly to regenerate tests/fixtures/unresolved-calls/rust/index.scip"]
fn generate_unresolved_calls_rust_fixture() {
    use silent_cartographer::semantic::SemanticEngine;
    use silent_cartographer::semantic::rust_adapter::RustAdapter;

    let root = support::unresolved_calls_rust_root();
    let adapter =
        RustAdapter::new("rust-analyzer").expect("rust-analyzer is required: rustup component add rust-analyzer");
    adapter.analyze(&root).expect("rust-analyzer scip runs");
    assert!(root.join("index.scip").exists());

    let version = adapter.provenance().analyzer_version;
    std::fs::write(root.join("RUST-ANALYZER-VERSION"), format!("{version}\n")).expect("record tool version");
}

/// One-off generator for the declaration-spans Python fixture indexes. Run explicitly to (re)create them:
/// `cargo test --test semantic_engine -- --ignored generate_declaration_spans_python_fixture`
///
/// Generates THROUGH the adapter for both indexers, like the unresolved-calls generator. Needs
/// `uv`, `scip-python`, and `ty-scip` on PATH.
#[test]
#[ignore = "fixture generator; needs uv + scip-python + ty-scip; run explicitly to regenerate the declaration-spans Python indexes"]
fn generate_declaration_spans_python_fixture() {
    use silent_cartographer::semantic::python_adapter::{PythonAdapter, PythonIndexer, ResolvedEnvironment};

    let root = support::declaration_spans_python_root();
    let venv = root.join(".venv");
    if !venv.is_dir() {
        let status = std::process::Command::new("uv")
            .args(["venv", "--no-project"])
            .arg(&venv)
            .status()
            .expect("uv is required to create the fixture venv");
        assert!(status.success(), "uv venv failed");
    }

    for (indexer, index_file, version_file) in [
        (PythonIndexer::ScipPython, "index.scip", "SCIP-PYTHON-VERSION"),
        (PythonIndexer::TyScip, "ty-scip.scip", "TY-SCIP-VERSION"),
    ] {
        let adapter = PythonAdapter::new(
            indexer,
            indexer.executable(),
            ResolvedEnvironment::from_option(venv.clone()),
            "declaration-spans",
        )
        .expect(
            "scip-python (npm install -g @sourcegraph/scip-python) and ty-scip (uv tool install ty-scip) are required",
        );
        let output = root.join(index_file);
        adapter.write_scip_index(&root, &output).expect("indexer runs");
        assert!(output.exists());
        let version = adapter.provenance().analyzer_version;
        std::fs::write(root.join(version_file), format!("{version}\n")).expect("record tool version");
    }
}

/// One-off generator for the declaration-spans Rust fixture index. Run explicitly to (re)create it:
/// `cargo test --release --test semantic_engine generate_declaration_spans_rust_fixture -- --ignored --exact`
///
/// Generates THROUGH the adapter. Needs `rust-analyzer` on PATH.
#[test]
#[ignore = "fixture generator; needs rust-analyzer; run explicitly to regenerate tests/fixtures/declaration-spans/rust/index.scip"]
fn generate_declaration_spans_rust_fixture() {
    use silent_cartographer::semantic::SemanticEngine;
    use silent_cartographer::semantic::rust_adapter::RustAdapter;

    let root = support::declaration_spans_rust_root();
    let adapter =
        RustAdapter::new("rust-analyzer").expect("rust-analyzer is required: rustup component add rust-analyzer");
    adapter.analyze(&root).expect("rust-analyzer scip runs");
    assert!(root.join("index.scip").exists());

    let version = adapter.provenance().analyzer_version;
    std::fs::write(root.join("RUST-ANALYZER-VERSION"), format!("{version}\n")).expect("record tool version");
}

/// The committed Python fixture indexes, one per Python indexer.
const PYTHON_FIXTURE_INDEXES: [&str; 2] = ["index.scip", "ty-scip.scip"];

/// The source text covered by `range` in the file `path` under the fixture project `root`, for a
/// single-line range. The slice treats columns as byte offsets, which holds only when the index
/// declares UTF-8 for `path`.
fn fixture_text(
    root: &Path,
    index: &silent_cartographer::semantic::model::ExtractedIndex,
    path: &str,
    range: &silent_cartographer::semantic::model::SourceRange,
) -> String {
    assert_eq!(
        index.encoding_for(path),
        Some(silent_cartographer::semantic::model::PositionEncoding::Utf8),
        "the slice below reads columns as byte offsets"
    );
    let source = std::fs::read_to_string(root.join(path)).expect("fixture source");
    let line = source
        .lines()
        .nth(range.start_line as usize)
        .expect("range line in source");
    assert_eq!(range.start_line, range.end_line, "a name token spans one line");
    line[range.start_char as usize..range.end_char as usize].to_string()
}

/// The library's `util::load` in the committed Rust fixture index.
fn rust_fixture_library_load(
    index: &silent_cartographer::semantic::model::ExtractedIndex,
) -> &silent_cartographer::semantic::model::ExtractedSymbol {
    index
        .symbols
        .iter()
        .find(|s| s.terminal_name() == Some("load") && s.definition().is_some_and(|d| d.document_path == "src/lib.rs"))
        .expect("the library's load symbol is in the committed index")
}

// _(Scenario: Definition occurrence extracted)_ — from the committed rust-analyzer index of the Rust
// fixture, taken through the Rust adapter's translation, a function declared in the library arrives
// with its resolved descriptor and a definition-role occurrence whose range covers its name.
#[test]
fn rust_definition_occurrence_extracted() {
    let index = support::rust_fixture_index();
    let load = rust_fixture_library_load(&index);
    assert!(load.descriptor.is_some(), "resolved descriptor present");
    let def = load.definition().expect("load has a definition occurrence");
    assert_eq!(
        fixture_text(&support::rust_fixture_root(), &index, &def.document_path, &def.range),
        "load"
    );
}

// _(Scenario: The Rust adapter passes the conformance suite)_ — the committed rust-analyzer index of
// the Rust fixture, taken through the adapter's own final translation steps, satisfies every clause.
#[test]
fn rust_fixture_index_passes_conformance() {
    let report = conformance::check_index(&support::rust_fixture_index());
    assert!(
        report.is_conformant(),
        "rust fixture translation passes the suite: {:?}",
        report.violations()
    );
}

// _(Scenario: Reference occurrence extracted)_ — a test helper declared in `tests/common/mod.rs` and
// called from `tests/a.rs` arrives with a reference-role occurrence whose range covers the call's name.
#[test]
fn rust_reference_occurrence_extracted() {
    let index = support::rust_fixture_index();
    let fixture = index
        .symbols
        .iter()
        .find(|s| s.terminal_name() == Some("fixture"))
        .expect("the shared test helper is in the committed index");
    let reference = fixture
        .occurrences
        .iter()
        .find(|o| o.role == OccurrenceRole::Reference && o.document_path == "tests/a.rs")
        .unwrap_or_else(|| panic!("fixture is referenced from a test file: {:?}", fixture.occurrences));
    assert_eq!(
        fixture_text(
            &support::rust_fixture_root(),
            &index,
            &reference.document_path,
            &reference.range
        ),
        "fixture"
    );
}

// _(Scenario: Python definition occurrence extracted)_ — from each committed fixture index, a class
// defined in the fixture arrives with its resolved descriptor and a definition-role occurrence
// whose range maps through a declared encoding.
#[test]
fn python_definition_occurrence_extracted() {
    for file in PYTHON_FIXTURE_INDEXES {
        let index = support::python_fixture_index_from(file);
        let widget = index
            .symbols
            .iter()
            .find(|s| s.terminal_name() == Some("Widget"))
            .unwrap_or_else(|| panic!("{file}: Widget symbol present in the committed index"));
        let def = widget
            .definition()
            .unwrap_or_else(|| panic!("{file}: Widget has a definition occurrence"));
        assert_eq!(
            def.document_path, "pkg/shapes.py",
            "{file}: the definition maps to its module"
        );
        assert_eq!(
            fixture_text(&support::python_fixture_root(), &index, &def.document_path, &def.range),
            "Widget",
            "{file}: the definition range covers the name"
        );
    }
}

// _(Scenario: Python reference occurrence extracted)_ and _(Scenario: Each Python adapter passes the
// conformance suite)_ — a symbol used in a different module than the one defining it arrives with a
// reference-role occurrence at the use site, and each committed Python index passes the whole
// contract, same clauses as Rust.
#[test]
fn python_reference_occurrence_extracted() {
    for file in PYTHON_FIXTURE_INDEXES {
        let index = support::python_fixture_index_from(file);
        let widget = index
            .symbols
            .iter()
            .find(|s| s.terminal_name() == Some("Widget"))
            .unwrap_or_else(|| panic!("{file}: Widget symbol present"));
        let cross_module_reference = widget
            .occurrences
            .iter()
            .find(|o| o.role == OccurrenceRole::Reference && o.document_path == "pkg/consumer.py")
            .unwrap_or_else(|| {
                panic!(
                    "{file}: Widget is referenced from the consuming module: {:?}",
                    widget.occurrences
                )
            });
        assert_eq!(
            fixture_text(
                &support::python_fixture_root(),
                &index,
                &cross_module_reference.document_path,
                &cross_module_reference.range
            ),
            "Widget",
            "{file}: the reference range covers the name"
        );
        let report = conformance::check_index(&index);
        assert!(
            report.is_conformant(),
            "{file}: python fixture translation passes the suite: {:?}",
            report.violations()
        );
    }
}

// _(Scenario: Backends gate independently)_ — the suite runs the same clauses per backend; a
// deliberately broken backend beside a conforming one is reported non-conformant without affecting
// the conforming backend's verdict.
#[test]
fn nonconformant_backend_does_not_affect_the_other() {
    // A conforming backend (the committed Python fixture through the shared translation).
    let conforming = FixtureEngine::new(support::python_fixture_index());
    // A deliberately broken backend: a non-local symbol with no resolved descriptor.
    let broken_index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "src/a.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![ExtractedSymbol {
            descriptor: None,
            kind: SymbolKind::Type,
            class: SymbolClass::InWorkspace,
            occurrences: vec![ExtractedOccurrence {
                document_path: "src/a.rs".to_string(),
                range: SourceRange::new(0, 0, 0, 1),
                role: Definition,
            }],
        }],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let broken = FixtureEngine::new(broken_index);

    let reports = conformance::run_all(&[
        ("python", &conforming as &dyn SemanticEngine, Path::new(".")),
        ("broken", &broken as &dyn SemanticEngine, Path::new(".")),
    ]);
    let by_label: std::collections::HashMap<&str, bool> =
        reports.iter().map(|(l, r)| (*l, r.is_conformant())).collect();
    assert!(by_label["python"], "the conforming backend stays usable");
    assert!(!by_label["broken"], "the broken backend is gated out");
}

// A local occurrence range is held to the same range clauses as a symbol occurrence: its document
// declares an encoding and the range is well formed.
#[test]
fn local_occurrence_ranges_are_checked_like_occurrence_ranges() {
    let clauses_for = |path: &str, range: SourceRange| {
        let mut index = support::python_fixture_index();
        let declared = index.documents[0].path.clone();
        let path = if path.is_empty() { declared } else { path.to_string() };
        index.local_occurrence_ranges.insert(path, vec![range]);
        conformance::check_index(&index)
            .violations()
            .iter()
            .map(|v| v.clause)
            .collect::<Vec<_>>()
    };
    assert!(clauses_for("", SourceRange::new(1, 0, 1, 4)).is_empty());
    assert_eq!(clauses_for("", SourceRange::new(2, 5, 1, 0)), ["range-well-formed"]);
    assert_eq!(
        clauses_for("undeclared.py", SourceRange::new(1, 0, 1, 4)),
        ["range-mappable"]
    );
}

// _(Live backend conformance)_ — the real scip-python over the fixture project must match the
// committed index's shape. When the tool (or python3 for the venv) is absent this leg SKIPs
// explicitly, never silently passing.
#[test]
fn python_live_tool_matches_committed_fixture_shape() {
    use silent_cartographer::semantic::python_adapter::{PythonAdapter, PythonIndexer, ResolvedEnvironment};

    let scip_python =
        PythonAdapter::discover_version(PythonIndexer::ScipPython, PythonIndexer::ScipPython.executable()).is_ok();
    if !support::tool_present_or_skip(scip_python, "scip-python not installed") {
        return;
    }
    let python3 = std::process::Command::new("python3").arg("--version").output().is_ok();
    if !support::tool_present_or_skip(python3, "python3 not available to create the fixture venv") {
        return;
    }

    // Copy the fixture project into a temp dir and give it a fresh venv, so the live run needs
    // nothing pre-existing in the repo tree.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let fixture = support::python_fixture_root();
    std::fs::copy(fixture.join("pyproject.toml"), root.join("pyproject.toml")).unwrap();
    for (rel, _) in support::python_fixture_sources() {
        std::fs::create_dir_all(root.join(&rel).parent().unwrap()).unwrap();
        std::fs::copy(fixture.join(&rel), root.join(&rel)).unwrap();
    }
    let venv = root.join(".venv");
    let status = std::process::Command::new("python3")
        // Without pip: installing pip writes a `.pem` temp file, which the agent sandbox denies.
        .args(["-m", "venv", "--without-pip"])
        .arg(&venv)
        .status()
        .unwrap();
    assert!(status.success(), "python3 -m venv failed");

    let indexer = PythonIndexer::ScipPython;
    let adapter = PythonAdapter::new(
        indexer,
        indexer.executable(),
        ResolvedEnvironment::from_option(venv),
        "python-conformance",
    )
    .expect("tool present (checked)");
    let live = adapter.analyze(root).expect("live scip-python indexes the fixture");

    // Shape comparison: the live run resolves exactly the committed index's in-workspace symbols.
    let committed = support::python_fixture_index();
    let shape = |index: &ExtractedIndex| -> Vec<String> {
        let mut names: Vec<String> = index
            .symbols
            .iter()
            .filter(|s| s.class == SymbolClass::InWorkspace)
            .filter_map(|s| s.descriptor.as_ref())
            .map(|d| {
                let segments: Vec<&str> = d.segments.iter().map(|seg| seg.name.as_str()).collect();
                format!("{} {}", d.package, segments.join("::"))
            })
            .collect();
        names.sort();
        names
    };
    assert_eq!(
        shape(&live),
        shape(&committed),
        "live scip-python output drifted from the committed fixture shape (tool version: {})",
        adapter.provenance().analyzer_version
    );
    // The live output passes the same conformance clauses.
    let report = conformance::check_index(&live);
    assert!(
        report.is_conformant(),
        "live output conforms: {:?}",
        report.violations()
    );
}

/// The symbols of the single-line occurrences in the raw SCIP document `path` whose range covers the
/// `name` token found inside the first occurrence of `needle` in `source`. Multi-line occurrences
/// (a Rust crate's whole-file module definition) are skipped.
fn symbols_covering(index: &scip::types::Index, path: &str, source: &str, needle: &str, name: &str) -> Vec<String> {
    let at = source.find(needle).unwrap_or_else(|| panic!("{needle:?} in {path}")) + needle.find(name).unwrap();
    let (line, col) = support::line_col(source, at);
    let (line, col, end) = (line as i32, col as i32, col as i32 + name.len() as i32);
    let doc = index
        .documents
        .iter()
        .find(|d| d.relative_path == path)
        .unwrap_or_else(|| panic!("{path} in the index"));
    doc.occurrences
        .iter()
        .filter(|o| matches!(o.range.as_slice(), [l, s, e] if *l == line && *s < end && col < *e))
        .map(|o| o.symbol.clone())
        .collect()
}

fn read_committed_index(root: &Path, file: &str) -> scip::types::Index {
    let bytes = std::fs::read(root.join(file)).expect("committed fixture index present");
    protobuf::Message::parse_from_bytes(&bytes).expect("valid SCIP protobuf")
}

// _(Fixture premise)_ — under each Python indexer, the unannotated-receiver calls have no occurrence
// at the called name and the annotated call has one.
#[test]
fn unresolved_calls_python_fixture_premise_holds() {
    let root = support::unresolved_calls_python_root();
    for file in PYTHON_FIXTURE_INDEXES {
        let index = read_committed_index(&root, file);
        let cover = |path: &str, needle: &str, name: &str| {
            let source = std::fs::read_to_string(root.join(path)).unwrap();
            symbols_covering(&index, path, &source, needle, name)
        };
        assert!(
            cover("tests/test_client.py", "client.fetch()", "fetch").is_empty(),
            "{file}: client.fetch() in the test"
        );
        assert!(
            cover("pkg/use.py", "client.drain()", "drain").is_empty(),
            "{file}: client.drain()"
        );
        assert!(
            cover("pkg/use.py", "shared.append(1)", "append").is_empty(),
            "{file}: shared.append(1)"
        );
        assert!(
            cover("pkg/use.py", ").strip()", "strip").is_empty(),
            "{file}: .strip() on a call with a long multi-line argument"
        );
        assert!(
            !cover("pkg/use.py", "return client.fetch()", "fetch").is_empty(),
            "{file}: annotated client.fetch()"
        );
    }
}

// _(Fixture premise)_ — in the Rust fixture, the calls under `#[cfg(any())]` have no occurrence at the
// called name, and the live calls do.
#[test]
fn unresolved_calls_rust_fixture_premise_holds() {
    let root = support::unresolved_calls_rust_root();
    let index = read_committed_index(&root, "index.scip");
    let source = std::fs::read_to_string(root.join("src/lib.rs")).unwrap();
    let cover = |needle: &str, name: &str| symbols_covering(&index, "src/lib.rs", &source, needle, name);
    assert!(cover("value.render()", "render").is_empty());
    assert!(cover("_built = Widget::build()", "build").is_empty());
    assert!(!cover("widget.render()", "render").is_empty());
    assert!(!cover("widget = Widget::build()", "build").is_empty());
}

/// Assert that `index` lists the range of the `name` token inside the first occurrence of `needle` in
/// `path`'s `source` as a local occurrence range of that document, and that no persisted symbol
/// carries an occurrence there.
fn assert_local_range_extracted(
    label: &str,
    index: &ExtractedIndex,
    path: &str,
    source: &str,
    needle: &str,
    name: &str,
) {
    let at = source.find(needle).unwrap_or_else(|| panic!("{needle:?} in {path}")) + needle.find(name).unwrap();
    let (line, col) = support::line_col(source, at);
    let range = SourceRange {
        start_line: line,
        start_char: col,
        end_line: line,
        end_char: col + name.len() as u32,
    };
    assert!(
        index
            .local_occurrence_ranges
            .get(path)
            .is_some_and(|ranges| ranges.contains(&range)),
        "{label}: {name} at {range:?} is a local occurrence range of {path}"
    );
    assert!(
        index
            .symbols
            .iter()
            .flat_map(|s| &s.occurrences)
            .all(|o| o.document_path != path || o.range != range),
        "{label}: no symbol occurrence is created at {range:?}"
    );
}

// _(Scenario: Local occurrence ranges extracted)_ — a variable assigned inside a Python function and
// called as `helper()`, under each Python indexer, and a Rust closure parameter called as
// `callback()` are reported as local occurrence ranges of their documents.
#[test]
fn local_occurrence_ranges_extracted() {
    let root = support::unresolved_calls_python_root();
    let source = std::fs::read_to_string(root.join("pkg/use.py")).unwrap();
    for file in PYTHON_FIXTURE_INDEXES {
        let index = support::unresolved_calls_python_index_from(file);
        assert_local_range_extracted(file, &index, "pkg/use.py", &source, "return helper()", "helper");
    }

    let root = support::unresolved_calls_rust_root();
    let source = std::fs::read_to_string(root.join("src/lib.rs")).unwrap();
    let index = support::unresolved_calls_rust_index();
    assert_local_range_extracted("rust", &index, "src/lib.rs", &source, "    callback()", "callback");
}

/// The number of reference rows in the `occurrences` table of the store at `db` whose span in `path` overlaps
/// the `name` token inside the first occurrence of `needle` in `source`.
fn stored_occurrences_at(db: &Path, path: &str, source: &str, needle: &str, name: &str) -> i64 {
    let start = source.find(needle).unwrap_or_else(|| panic!("{needle:?} in {path}")) + needle.find(name).unwrap();
    let end = start + name.len();
    let conn = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    conn.query_row(
        "SELECT COUNT(*) FROM occurrences WHERE document_path = ?1 AND role = 'reference' AND span_start < ?3 AND ?2 < span_end",
        rusqlite::params![path, start as i64, end as i64],
        |row| row.get(0),
    )
    .unwrap()
}

// _(Scenario: Local occurrence ranges extracted)_ — a local occurrence range creates no occurrence
// row once its index is ingested: the called local at `helper()` or `callback()` has none, while an
// attributed call in the same document does.
#[test]
fn local_occurrence_ranges_persist_no_occurrence_rows() {
    let python_root = support::unresolved_calls_python_root();
    let python_use = std::fs::read_to_string(python_root.join("pkg/use.py")).unwrap();
    let rust_root = support::unresolved_calls_rust_root();
    let rust_lib = std::fs::read_to_string(rust_root.join("src/lib.rs")).unwrap();

    let mut cases = Vec::new();
    for file in PYTHON_FIXTURE_INDEXES {
        cases.push((
            file,
            support::unresolved_calls_python_index_from(file),
            support::unresolved_calls_python_sources(),
            "pkg/use.py",
            &python_use,
            ("return helper()", "helper"),
            ("return client.fetch()", "fetch"),
        ));
    }
    cases.push((
        "rust",
        support::unresolved_calls_rust_index(),
        support::unresolved_calls_rust_sources(),
        "src/lib.rs",
        &rust_lib,
        ("    callback()", "callback"),
        ("widget.render()", "render"),
    ));

    for (label, index, sources, path, source, local, attributed) in cases {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.db");
        let mut store = GraphStore::open_or_replace(&db).unwrap();
        silent_cartographer::graph::ingest(&mut store, &support::ws(), Some("/test-ws"), &index, &sources).unwrap();

        assert!(
            stored_occurrences_at(&db, path, source, attributed.0, attributed.1) > 0,
            "{label}: the attributed call {} is stored",
            attributed.1
        );
        assert_eq!(
            stored_occurrences_at(&db, path, source, local.0, local.1),
            0,
            "{label}: the local call {} has no occurrence row",
            local.1
        );
    }
}

/// Every row of `sql` in the store at `db`, each column as a dynamically typed value.
fn table_rows(db: &Path, sql: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let conn = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut statement = conn.prepare(sql).unwrap();
    let columns = statement.column_count();
    statement
        .query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
        .unwrap()
        .map(|row| row.unwrap())
        .collect()
}

type FixtureSources = Vec<(String, String)>;

/// The committed ty-scip fixture projects, with their sources.
fn ty_scip_fixtures() -> Vec<(&'static str, std::path::PathBuf, FixtureSources)> {
    vec![
        (
            "python-conformance",
            support::python_fixture_root(),
            support::python_fixture_sources(),
        ),
        (
            "unresolved-calls",
            support::unresolved_calls_python_root(),
            support::unresolved_calls_python_sources(),
        ),
        (
            "method-overrides",
            support::method_overrides_python_root(),
            support::method_overrides_python_sources(),
        ),
        (
            "declaration-spans",
            support::declaration_spans_python_root(),
            support::declaration_spans_python_sources(),
        ),
    ]
}

// _(Position encodings)_ — an index carrying only typed positions yields the same graph as one
// carrying both encodings, under ty-scip, which writes both.
#[test]
fn a_typed_only_index_yields_the_same_graph_as_one_carrying_both_encodings() {
    use scip::types::occurrence::Typed_enclosing_range;

    for (label, root, sources) in ty_scip_fixtures() {
        let both = support::read_scip_index(&root, "ty-scip.scip");
        let occurrences: Vec<_> = both.documents.iter().flat_map(|d| &d.occurrences).collect();
        assert!(
            !occurrences.is_empty()
                && occurrences
                    .iter()
                    .all(|o| o.typed_range.is_some() && !o.range.is_empty()),
            "{label}: every occurrence of the fixture carries both encodings"
        );

        let mut typed_only = both.clone();
        for occurrence in typed_only.documents.iter_mut().flat_map(|d| &mut d.occurrences) {
            occurrence.range.clear();
            if matches!(
                occurrence.typed_enclosing_range,
                Some(
                    Typed_enclosing_range::SingleLineEnclosingRange(_)
                        | Typed_enclosing_range::MultiLineEnclosingRange(_)
                )
            ) {
                occurrence.enclosing_range.clear();
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let mut dumps = Vec::new();
        for (name, index) in [("both", &both), ("typed-only", &typed_only)] {
            let db = dir.path().join(format!("{name}.db"));
            let mut store = GraphStore::open_or_replace(&db).unwrap();
            let extracted = support::translate_python_index(index, &root);
            silent_cartographer::graph::ingest(&mut store, &support::ws(), Some("/test-ws"), &extracted, &sources)
                .unwrap();
            drop(store);
            dumps.push([
                table_rows(&db, "SELECT * FROM symbols ORDER BY canonical_id"),
                table_rows(
                    &db,
                    "SELECT symbol_id, document_path, span_start, span_end, start_line, start_column, end_line, \
                     end_column, role, rule, enclosing_id, locality FROM occurrences ORDER BY 1, 2, 3, 4, 9",
                ),
                table_rows(&db, "SELECT kind, src_id, dst_id FROM edges ORDER BY 1, 2, 3"),
            ]);
        }
        assert!(
            !dumps[0][0].is_empty() && !dumps[0][1].is_empty(),
            "{label}: the graph is not empty"
        );
        assert_eq!(dumps[0], dumps[1], "{label}: the two indexes yield the same graph");
    }
}

// _(Position encodings)_ — an index carrying only legacy positions is read at those positions, under
// rust-analyzer, which writes only the legacy encoding.
#[test]
fn a_legacy_only_index_is_read_at_its_legacy_positions() {
    let index = support::read_scip_index(&support::rust_fixture_root(), "index.scip");
    let provenance = AnalyzerProvenance {
        analyzer_name: index.metadata.tool_info.name.clone(),
        analyzer_version: index.metadata.tool_info.version.clone(),
    };
    let mut expected = Vec::new();
    for document in &index.documents {
        for occurrence in &document.occurrences {
            assert!(occurrence.typed_range.is_none(), "the fixture carries no typed range");
            if occurrence.symbol.is_empty() {
                continue;
            }
            let range = match occurrence.range.as_slice() {
                [sl, sc, ec] => SourceRange::new(*sl as u32, *sc as u32, *sl as u32, *ec as u32),
                [sl, sc, el, ec] => SourceRange::new(*sl as u32, *sc as u32, *el as u32, *ec as u32),
                _ => continue,
            };
            expected.push((document.relative_path.clone(), range));
        }
    }
    assert!(!expected.is_empty());

    let translated = silent_cartographer::semantic::scip::translate_index(&index, &provenance).unwrap();
    let mut actual: Vec<(String, SourceRange)> = translated
        .symbols
        .iter()
        .flat_map(|s| &s.occurrences)
        .map(|o| (o.document_path.clone(), o.range))
        .chain(
            translated
                .local_occurrence_ranges
                .iter()
                .flat_map(|(path, ranges)| ranges.iter().map(|r| (path.clone(), *r))),
        )
        .collect();
    expected.sort();
    actual.sort();
    assert_eq!(actual, expected);
    assert!(translated.unreadable_occurrences.is_empty());
}

// _(Position encodings)_ — agreeing encodings pass the conformance check, under ty-scip.
#[test]
fn agreeing_position_encodings_pass() {
    let index = support::read_scip_index(&support::python_fixture_root(), "ty-scip.scip");
    let agreement = conformance::check_position_encodings_agree(&index);
    assert!(agreement.compared() > 0, "the fixture carries both encodings");
    assert!(agreement.is_conformant(), "{:?}", agreement.violations());
}

// _(Position encodings)_ — an occurrence whose two encodings disagree fails the check and is named.
#[test]
fn disagreeing_position_encodings_fail_the_adapter() {
    use scip::types::occurrence::Typed_range;

    let mut index = support::read_scip_index(&support::python_fixture_root(), "ty-scip.scip");
    let (path, symbol) = {
        let document = &mut index.documents[0];
        let occurrence = &mut document.occurrences[0];
        match &mut occurrence.typed_range {
            Some(Typed_range::SingleLineRange(range)) => range.start_character += 1,
            Some(Typed_range::MultiLineRange(range)) => range.start_character += 1,
            _ => panic!("the first occurrence carries a typed range"),
        }
        (document.relative_path.clone(), occurrence.symbol.clone())
    };

    let agreement = conformance::check_position_encodings_agree(&index);
    assert!(!agreement.is_conformant());
    let [violation] = agreement.violations() else {
        panic!("exactly one occurrence disagrees: {:?}", agreement.violations());
    };
    assert_eq!(violation.clause, "position-encodings-agree");
    assert!(
        violation.detail.contains(&path) && violation.detail.contains(&symbol),
        "{}",
        violation.detail
    );
}

// _(Position encodings)_ — an adapter that writes one encoding has nothing to compare, and passes.
#[test]
fn an_adapter_with_one_encoding_is_not_checked_for_agreement() {
    let index = support::read_scip_index(&support::rust_fixture_root(), "index.scip");
    let agreement = conformance::check_position_encodings_agree(&index);
    assert_eq!(agreement.compared(), 0);
    assert!(agreement.is_conformant());
}

// _(Position encodings)_ — an index none of whose occurrences carries a readable position surfaces
// from the adapter as the typed refusal naming the analyzer and its version.
#[test]
fn an_unreadable_index_is_refused_by_the_adapter_with_a_typed_error() {
    let mut occurrence = scip::types::Occurrence::new();
    occurrence.symbol = "rust-analyzer cargo mycrate 0.1.0 f().".to_string();
    let mut document = scip::types::Document::new();
    document.relative_path = "src/lib.rs".to_string();
    document.occurrences = vec![occurrence];
    let mut index = scip::types::Index::new();
    index.documents = vec![document];

    let dir = tempfile::tempdir().unwrap();
    let emitted = dir.path().join("emitted.scip");
    std::fs::write(&emitted, protobuf::Message::write_to_bytes(&index).unwrap()).unwrap();
    let stub = support::write_index_emitting_stub(dir.path(), "rust-analyzer-stub", "9.9.9", &emitted);
    let adapter = RustAdapter::new(stub.to_str().unwrap()).expect("the stub answers --version");

    let error = adapter.analyze(dir.path()).expect_err("no position is readable");

    let silent_cartographer::semantic::SemanticError::UnreadablePositions {
        analyzer_name,
        analyzer_version,
    } = error
    else {
        panic!("the refusal is typed: {error:?}");
    };
    assert_eq!(
        (analyzer_name.as_str(), analyzer_version.as_str()),
        ("rust-analyzer", "9.9.9")
    );
}
