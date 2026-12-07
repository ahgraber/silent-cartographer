//! Operational tests: `build` produces a queryable index end-to-end, and `status` reports
//! provenance, freshness, and the join-alignment counts.

mod support;

use std::path::Path;

use silent_cartographer::commands::{
    BuildOutcome, ForcedBuild, PythonExecutables, build_accounting_json, build_accounting_line, build_from_index,
    collect_python_sources, collect_rust_sources, detect_language, resolve_workspace, run_build, run_status,
};
use silent_cartographer::exit::{ExitCode, classify};
use silent_cartographer::graph::join::{AlignmentRule, JoinAccounting};
use silent_cartographer::graph::store::{DISCREPANCY_GROUP_CAP, GraphStore};
use silent_cartographer::graph::syntax::Language;
use silent_cartographer::graph::{content_hash, text_hash};
use silent_cartographer::identity::{Descriptor, DescriptorSegment, SegmentKind, WorkspaceId, project_one};
use silent_cartographer::query::output::Outcome;
use silent_cartographer::query::{Detail, QueryEngine};
use silent_cartographer::semantic::model::{
    AnalyzerProvenance, BuildTarget, ExtractedIndex, ExtractedOccurrence, ExtractedSymbol, OccurrenceRole,
    PositionEncoding, SourceDocument, SourceRange, SymbolClass, SymbolKind, TargetInventory,
};
use silent_cartographer::semantic::python_adapter::{PythonIndexer, environment_facts};
use strum::VariantArray as _;

use crate::support::sources;

// _(exercises the join + persistence path end-to-end)_ — `build` over a fixture workspace produces a
// queryable index.
#[test]
fn build_produces_a_queryable_index() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");

    // Build the index from the exemplar fixture (a live analyzer is not available in this
    // environment; the ingest path is identical to `run_build`'s once an index is produced).
    build_from_index(&db, "op-ws", dir.path(), &support::fixture_index(), &sources()).unwrap();
    assert!(db.exists(), "build wrote the index database");

    // The index is queryable: resolve and retrieve a symbol from the freshly built store.
    let store = GraphStore::open(&db).unwrap();
    let engine = QueryEngine::new(&store, support::provenance(), content_hash(&sources()), None);
    let answer = engine.get("net::Client::connect", Detail::Body, None, 1).unwrap();
    assert!(
        matches!(answer.outcome, Outcome::Found { .. }),
        "built index answers a query"
    );

    let connect = project_one(
        &WorkspaceId::new("op-ws"),
        &Descriptor::new(
            "mycrate",
            vec![
                DescriptorSegment::new("net", SegmentKind::Module),
                DescriptorSegment::new("Client", SegmentKind::Type),
                DescriptorSegment::new("connect", SegmentKind::Method),
            ],
        ),
    );
    assert!(
        store.symbol(&connect).unwrap().is_some(),
        "the built index contains the expected symbol"
    );
}

// _(Backend provenance reporting; Staleness reflects underlying change; Join alignment accounting —
// CLI surface)_ — `status` reports provenance, the freshness state, and the join-alignment counts.
#[test]
fn status_reports_provenance_freshness_and_alignment() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    build_from_index(&db, "op-ws", dir.path(), &support::fixture_index(), &sources()).unwrap();

    // `status` in JSON, with no live analyzer, echoes the recorded provenance and reports counts.
    // The workspace root has no `.rs` files, so the current hash differs from the built hash and the
    // index reads stale — status still reports the recorded provenance and the alignment counts.
    let report = run_status(
        &db,
        dir.path(),
        "definitely-not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        false,
        false,
        false,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .unwrap();

    let parsed: serde_json::Value = serde_json::from_str(&report).expect("status emits JSON");
    assert_eq!(
        parsed["provenance"]["analyzer_name"],
        support::provenance().analyzer_name,
        "status reports the recorded analyzer name: {report}"
    );
    assert_eq!(
        parsed["provenance"]["analyzer_version"],
        support::provenance().analyzer_version,
        "status reports the recorded analyzer version: {report}"
    );
    assert!(
        parsed["join_alignment"].get("aligned").is_some(),
        "status reports the join-alignment counts: {report}"
    );
    // Freshness state is present (fresh or a stale reason).
    assert!(
        parsed.get("freshness").is_some(),
        "status reports the freshness state: {report}"
    );
    // The recorded semantic-index identity rides status, the chunk parameters included.
    let semantic = &parsed["semantic_index"];
    assert!(
        semantic["model_identity"].as_str().is_some_and(|m| !m.is_empty()),
        "status discloses the embedding model identity: {report}"
    );
    assert_eq!(
        semantic["chunk_size"].as_u64(),
        Some(silent_cartographer::graph::chunk::DEFAULT_CHUNK_SIZE as u64),
        "status discloses the recorded chunk size: {report}"
    );
    assert_eq!(
        semantic["chunk_overlap"].as_u64(),
        Some(silent_cartographer::graph::chunk::DEFAULT_CHUNK_OVERLAP as u64),
        "status discloses the recorded overlap: {report}"
    );
}

// _(Derived default workspace identity)_ — with no workspace supplied, the identity is derived from
// the workspace root's directory name, and it namespaces every persisted symbol.
#[test]
fn default_workspace_derived_from_root_name() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("my-codebase");
    std::fs::create_dir(&root).unwrap();

    let derived = resolve_workspace(None, &root).unwrap();
    assert_eq!(derived.as_str(), "my-codebase", "derived from the root directory name");

    // The derived identity namespaces every persisted symbol.
    let db = parent.path().join("index.db");
    build_from_index(&db, derived.as_str(), &root, &support::fixture_index(), &sources()).unwrap();
    let store = GraphStore::open(&db).unwrap();
    let connect = project_one(
        &derived,
        &Descriptor::new(
            "mycrate",
            vec![
                DescriptorSegment::new("net", SegmentKind::Module),
                DescriptorSegment::new("Client", SegmentKind::Type),
                DescriptorSegment::new("connect", SegmentKind::Method),
            ],
        ),
    );
    assert!(
        connect.as_str().starts_with("my-codebase::"),
        "identity is namespaced by the derived workspace: {connect}"
    );
    assert!(
        store.symbol(&connect).unwrap().is_some(),
        "the derived-namespace symbol is persisted"
    );
}

// _(Derived default workspace identity — supplied branch)_ — an explicit workspace is used verbatim.
#[test]
fn supplied_workspace_overrides_the_default() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("my-codebase");
    std::fs::create_dir(&root).unwrap();
    let resolved = resolve_workspace(Some("explicit-name"), &root).unwrap();
    assert_eq!(
        resolved.as_str(),
        "explicit-name",
        "the supplied identity wins over the derived default"
    );
}

/// Build an index of `n` distinctly-named symbols, each a definition pointing at the single token
/// `x` on line 0 — so each is a text-mismatch with a distinct expected name, i.e. `n` distinct
/// discrepancy groups. Persist it and return the database path (kept alive by the returned tempdir).
fn build_n_discrepancy_groups(n: usize) -> (tempfile::TempDir, std::path::PathBuf) {
    build_n_discrepancy_groups_in(Language::Rust, n)
}

/// The document, its text, and the 0-based range of the token `x` that the discrepancy fixture for
/// `language` points every symbol at.
fn discrepancy_token(language: Language) -> (&'static str, &'static str, SourceRange) {
    match language {
        Language::Rust => ("m.rs", "let x = 1;\n", SourceRange::new(0, 4, 0, 5)),
        Language::Python => ("m.py", "def f():\n    x = 1\n", SourceRange::new(1, 4, 1, 5)),
    }
}

/// [`build_n_discrepancy_groups`] over a document in `language`, indexed under that backend's
/// provenance.
fn build_n_discrepancy_groups_in(language: Language, n: usize) -> (tempfile::TempDir, std::path::PathBuf) {
    let (doc, source, token) = discrepancy_token(language);
    let symbols: Vec<ExtractedSymbol> = (0..n)
        .map(|i| ExtractedSymbol {
            descriptor: Some(Descriptor::new(
                "c",
                vec![DescriptorSegment::new(format!("name{i}"), SegmentKind::Term)],
            )),
            kind: SymbolKind::Constant,
            class: SymbolClass::InWorkspace,
            // Points at "x": spells "x", not "name{i}" → text-mismatch.
            occurrences: vec![ExtractedOccurrence {
                document_path: doc.to_string(),
                range: token,
                role: OccurrenceRole::Definition,
            }],
        })
        .collect();
    let index = ExtractedIndex {
        provenance: support::backend_provenance(language),
        documents: vec![SourceDocument {
            path: doc.to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols,
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    build_from_index(
        &db,
        "op-ws",
        dir.path(),
        &index,
        &[(doc.to_string(), source.to_string())],
    )
    .unwrap();
    (dir, db)
}

// _(Join discrepancies are inspectable — truncation branch)_ — with more groups than the cap, the
// summary states it is truncated and its totals reflect every persisted discrepancy.
#[test]
fn discrepancy_summary_is_truncated_but_totals_cover_the_full_set() {
    let groups = DISCREPANCY_GROUP_CAP + 5;
    let (_dir, db) = build_n_discrepancy_groups(groups);
    let report = run_status(
        &db,
        Path::new("."),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        true,
        false,
        false,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&report).unwrap();

    let disc = &v["discrepancies"];
    assert_eq!(disc["listing"], "summary");
    assert_eq!(
        disc["truncated"], true,
        "more groups than the cap → truncated: {report}"
    );
    // Displayed groups are capped, but the totals summarize the whole persisted set.
    assert_eq!(
        disc["groups"].as_array().unwrap().len(),
        DISCREPANCY_GROUP_CAP,
        "displayed groups are capped"
    );
    assert_eq!(
        disc["total_groups"].as_u64().unwrap(),
        groups as u64,
        "total_groups counts every group, not only the displayed ones"
    );
    assert_eq!(
        disc["total_discrepancies"].as_u64().unwrap(),
        groups as u64,
        "total_discrepancies counts every persisted row"
    );
}

// _(Join discrepancies are inspectable — full-listing branch)_ — the explicit switch returns every
// persisted discrepancy row.
#[test]
fn full_listing_returns_every_row() {
    let groups = DISCREPANCY_GROUP_CAP + 5;
    let (_dir, db) = build_n_discrepancy_groups(groups);
    let report = run_status(
        &db,
        Path::new("."),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        false,
        true,
        false,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&report).unwrap();

    let disc = &v["discrepancies"];
    assert_eq!(disc["listing"], "all");
    assert_eq!(
        disc["rows"].as_array().unwrap().len(),
        groups,
        "the full listing returns every persisted discrepancy row, not the bounded summary"
    );
}

// _(Join discrepancies are inspectable — full-listing branch)_ — discrepancy detail appears only when
// asked for, and the full listing replaces the summary when both are asked for.
#[test]
fn status_reports_discrepancies_only_as_requested() {
    let (_dir, db) = build_n_discrepancy_groups(2);
    let status = |discrepancies: bool, all: bool| -> serde_json::Value {
        let report = run_status(
            &db,
            Path::new("."),
            "not-a-real-analyzer",
            &PythonExecutables::default(),
            true,
            discrepancies,
            all,
            false,
            silent_cartographer::cli::PositionUnit::Line,
            None,
            25,
            None,
        )
        .unwrap();
        serde_json::from_str(&report).unwrap()
    };

    assert_eq!(status(true, false)["discrepancies"]["listing"], "summary");
    assert!(
        status(false, false).get("discrepancies").is_none(),
        "no discrepancy detail unless requested"
    );
    let both = status(true, true);
    assert_eq!(both["discrepancies"]["listing"], "all");
    assert!(
        both["discrepancies"].get("groups").is_none(),
        "the full listing carries no summary: {both}"
    );
}

// _(Join discrepancies are inspectable — CLI surface)_ — each displayed group carries outcome kind,
// expected token, count, and an exemplar location.
#[test]
fn summary_group_shape_carries_kind_token_count_and_exemplar() {
    let (_dir, db) = build_n_discrepancy_groups(3);
    let report = run_status(
        &db,
        Path::new("."),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        true,
        false,
        false,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&report).unwrap();

    let groups = v["discrepancies"]["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 3, "all three groups displayed under the cap");
    for g in groups {
        assert_eq!(g["outcome"], "text_mismatch", "group carries its outcome kind");
        assert!(
            g["expected_name"].as_str().unwrap().starts_with("name"),
            "group carries its expected token: {g}"
        );
        assert_eq!(g["count"].as_u64().unwrap(), 1, "group carries its count");
        let ex = &g["exemplar"];
        assert_eq!(ex["document_path"], "m.rs", "exemplar carries a location document");
        assert!(
            ex["span_end"].as_u64().unwrap() >= ex["span_start"].as_u64().unwrap(),
            "exemplar carries a location span: {ex}"
        );
    }
}

// _(Discrepancy locations carry line and column)_ — full-listing rows and summary exemplars carry
// the line and column of the refused occurrence beside its byte offsets.
#[test]
fn discrepancy_rows_and_exemplars_carry_line_and_column() {
    for language in support::LANGUAGES {
        let (_dir, db) = build_n_discrepancy_groups_in(language, 1);
        let all = run_status(
            &db,
            Path::new("."),
            "not-a-real-analyzer",
            &PythonExecutables::default(),
            true,
            false,
            true,
            false,
            silent_cartographer::cli::PositionUnit::Line,
            None,
            25,
            None,
        )
        .unwrap();
        let all: serde_json::Value = serde_json::from_str(&all).unwrap();
        let summary = run_status(
            &db,
            Path::new("."),
            "not-a-real-analyzer",
            &PythonExecutables::default(),
            true,
            true,
            false,
            false,
            silent_cartographer::cli::PositionUnit::Line,
            None,
            25,
            None,
        )
        .unwrap();
        let summary: serde_json::Value = serde_json::from_str(&summary).unwrap();

        // The token `x` sits at columns 5..6 of line 1 in `let x = 1;` and of line 2 in `    x = 1`.
        let line = match language {
            Language::Rust => 1,
            Language::Python => 2,
        };
        for location in [
            &all["discrepancies"]["rows"][0],
            &summary["discrepancies"]["groups"][0]["exemplar"],
        ] {
            assert_eq!(location["start_line"], line, "{language:?}: {location}");
            assert_eq!(location["start_column"], 5, "{language:?}: {location}");
            assert_eq!(location["end_line"], line, "{language:?}: {location}");
            assert_eq!(location["end_column"], 6, "{language:?}: {location}");
            // The byte span is that of the token `x` in the document text.
            let offset = discrepancy_token(language).1.find('x').unwrap();
            assert_eq!(location["span_start"], offset, "{language:?}: {location}");
            assert_eq!(location["span_end"], offset + 1, "{language:?}: {location}");
        }

        let human = run_status(
            &db,
            Path::new("."),
            "not-a-real-analyzer",
            &PythonExecutables::default(),
            false,
            false,
            true,
            false,
            silent_cartographer::cli::PositionUnit::Line,
            None,
            25,
            None,
        )
        .unwrap();
        let doc = discrepancy_token(language).0;
        assert!(
            human.lines().any(|row| row.ends_with(&format!(" at {doc}:{line}:5"))),
            "{language:?}: the human row is located by line and column: {human}"
        );
    }
}

/// Lay down a pre-guard store shaped like the v1 index: an `index_metadata` table missing the
/// current accounting columns and no `PRAGMA user_version` stamp (reads as version 0).
fn write_pre_guard_store(db: &Path) {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.execute_batch(
        "CREATE TABLE index_metadata (
            id                  INTEGER PRIMARY KEY CHECK (id = 1),
            schema_version      INTEGER NOT NULL,
            workspace_id        TEXT    NOT NULL,
            analyzer_name       TEXT    NOT NULL,
            analyzer_version    TEXT    NOT NULL,
            content_hash        TEXT    NOT NULL,
            aligned_count       INTEGER NOT NULL DEFAULT 0,
            text_mismatch_count INTEGER NOT NULL DEFAULT 0,
            semantic_only_count INTEGER NOT NULL DEFAULT 0,
            syntax_only_count   INTEGER NOT NULL DEFAULT 0
        );
        INSERT INTO index_metadata VALUES (1, 1, 'old-ws', 'rust-analyzer', '1.0.0', 'deadbeef', 1, 0, 0, 0);",
    )
    .unwrap();
}

/// Lay down a store c10r recognizes as its own — carrying the ownership marker — at a schema version
/// this binary does not write. This is the shape the replace-or-refuse contract governs: replacement
/// reaches c10r's own stores at any version, and nothing else.
fn write_marked_old_store(db: &Path) {
    write_pre_guard_store(db);
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.pragma_update(
        None,
        "application_id",
        silent_cartographer::graph::store::APPLICATION_ID,
    )
    .unwrap();
    conn.pragma_update(None, "user_version", 1i64).unwrap();
}

// _(Incompatible index stores are replaced or refused — build branch)_ — a build over a store c10r
// created under a different schema version succeeds and leaves a store carrying the current version.
#[test]
fn build_replaces_an_incompatible_store() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    write_marked_old_store(&db);

    // The build succeeds despite the incompatible store — replace, not a raw storage failure.
    build_from_index(&db, "op-ws", dir.path(), &support::fixture_index(), &sources()).unwrap();

    // The resulting store carries the current schema version and answers queries.
    let conn = rusqlite::Connection::open(&db).unwrap();
    let stamped: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(
        stamped,
        silent_cartographer::graph::schema::SCHEMA_VERSION,
        "the replaced store is stamped with the current schema version"
    );
    drop(conn);
    let store = GraphStore::open(&db).unwrap();
    assert!(
        store.read_metadata().unwrap().is_some(),
        "the replaced store holds the new build"
    );
}

// _(Incompatible index stores are replaced or refused — query branch)_ — a query against a
// mismatched store refuses with a teaching error naming both versions and the recovery action,
// never a storage-level error.
#[test]
fn query_refuses_an_incompatible_store_with_guidance() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    write_marked_old_store(&db);

    let err = run_status(
        &db,
        dir.path(),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        false,
        false,
        false,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .expect_err("status against an incompatible store must refuse");

    // The refusal is the typed guard error, not a storage-level failure leaking through.
    let chain = format!("{err:#}");
    assert!(
        err.chain().any(|e| e
            .downcast_ref::<silent_cartographer::graph::store::StoreOpenError>()
            .is_some()),
        "the error is the typed store-open refusal: {chain}"
    );
    assert!(chain.contains("version 1"), "names the store's version: {chain}");
    assert!(
        chain.contains(&format!(
            "version {}",
            silent_cartographer::graph::schema::SCHEMA_VERSION
        )),
        "names the expected version: {chain}"
    );
    assert!(chain.contains("c10r build"), "names the recovery action: {chain}");
    assert!(
        !chain.contains("no column") && !chain.contains("no such"),
        "no storage-level error surfaces: {chain}"
    );
}

// _(Incompatible index stores are replaced or refused — build branch)_,
// _(Incompatible index stores are replaced or refused — query branch)_ — a Python store written under
// the previous schema version (the dotted module identities) is replaced by a build and refused by a
// query.
#[test]
fn previous_version_python_store_is_replaced_on_build_and_refused_on_query() {
    use silent_cartographer::graph::schema::SCHEMA_VERSION;

    let stamp = |db: &Path, version: i64| {
        let conn = rusqlite::Connection::open(db).unwrap();
        conn.pragma_update(None, "user_version", version).unwrap();
    };
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let build = || {
        build_from_index(
            &db,
            "op-ws",
            dir.path(),
            &support::python_fixture_index(),
            &support::python_fixture_sources(),
        )
        .unwrap()
    };
    build();

    stamp(&db, SCHEMA_VERSION - 1);
    let err = run_status(
        &db,
        dir.path(),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        false,
        false,
        false,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .expect_err("status against the previous schema version must refuse");
    let chain = format!("{err:#}");
    assert!(
        chain.contains(&format!("version {}", SCHEMA_VERSION - 1)) && chain.contains("c10r build"),
        "names the store's version and the recovery action: {chain}"
    );

    build();
    let conn = rusqlite::Connection::open(&db).unwrap();
    let stamped: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(stamped, SCHEMA_VERSION, "the build replaced the previous-version store");
}

// _(Incompatible index stores are replaced or refused — matching branch)_ — a current-version store
// opens and operates normally under every command.
#[test]
fn matching_version_store_operates_normally() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    build_from_index(&db, "op-ws", dir.path(), &support::fixture_index(), &sources()).unwrap();

    // A rebuild over the matching store succeeds (write path, no version error).
    build_from_index(&db, "op-ws", dir.path(), &support::fixture_index(), &sources()).unwrap();

    // Read paths operate normally.
    let report = run_status(
        &db,
        dir.path(),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        false,
        false,
        false,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .unwrap();
    assert!(report.contains("join_alignment"), "status answers normally: {report}");
    let store = GraphStore::open(&db).unwrap();
    let engine = QueryEngine::new(&store, support::provenance(), content_hash(&sources()), None);
    let answer = engine.get("net::Client::connect", Detail::Location, None, 1).unwrap();
    assert!(
        matches!(answer.outcome, Outcome::Found { .. }),
        "queries answer normally against a matching store"
    );
}

// _(Join alignment accounting — CLI surface)_ — `status` reports each alignment rule's acceptance
// count alongside the refusal counts.
#[test]
fn status_reports_per_rule_acceptance_buckets() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    build_from_index(&db, "op-ws", dir.path(), &support::fixture_index(), &sources()).unwrap();

    let report = run_status(
        &db,
        dir.path(),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        false,
        false,
        false,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&report).unwrap();
    let alignment = &v["join_alignment"];

    // Every rule in the vocabulary is reported, keyed by its stored tag — checked against the
    // vocabulary itself rather than a hand-copied list, so a rule added to it is reported here or
    // this fails. The all-exact fixture fills only the default rule; the rest report zero.
    let aligned = alignment["aligned"].as_object().expect("an aligned block");
    for rule in AlignmentRule::VARIANTS {
        assert!(
            aligned.contains_key(rule.tag()),
            "the {} bucket is reported: {report}",
            rule.tag()
        );
    }
    assert_eq!(
        aligned.len(),
        AlignmentRule::VARIANTS.len() + 1,
        "the block carries exactly the rule buckets plus the derived total: {report}"
    );
    assert!(
        aligned["exact"].as_u64().unwrap() > 0,
        "the all-exact fixture fills the default rule: {report}"
    );
    let bucket_sum: u64 = aligned
        .iter()
        .filter(|(name, _)| name.as_str() != "total")
        .map(|(_, value)| value.as_u64().expect("a count"))
        .sum();
    assert_eq!(
        aligned["total"].as_u64().unwrap(),
        bucket_sum,
        "the total is the sum of the rule buckets"
    );

    // The refusal counts sit alongside the acceptance buckets.
    for refusal in [
        "text_mismatch",
        "semantic_only",
        "duplicate_ambiguous",
        "unreadable_position",
        "syntax_only",
    ] {
        assert!(alignment[refusal].is_u64(), "{refusal} reported alongside: {report}");
    }
}

// _(The build line renders every acceptance bucket)_ — with every accounting field non-zero, the
// per-rule buckets inside the rendered line's parentheses sum to its `aligned=` total. A bucket
// added to the accounting without a render site breaks this sum, so a new rule can never silently
// vanish from the build output.
#[test]
fn accounting_line_renders_every_bucket() {
    // Every bucket non-zero and distinct, in rule order. The array length is the rule count, so
    // this literal stops compiling when the vocabulary grows — which is what keeps "every bucket"
    // meaning every bucket.
    let accounting = JoinAccounting::with_counts([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], 13, 14, 15, 17, 16);
    let line = build_accounting_line(&accounting);

    // The rendered line in full. Pinned because `build` prints it to a human on every invocation:
    // the bucket order, the parenthesisation, and each label are the output's shape, not incidental.
    assert_eq!(
        line,
        "built: aligned=78 (exact=1 crate_root=2 operator_desugar=3 module_span=4 self_keyword=5 \
         module_name=6 self_name=7 module_marker=8 import_alias=9 range_literal=10 use_list_self=11 \
         super_keyword=12) text_mismatch=13 semantic_only=14 duplicate_ambiguous=15 unreadable_position=17 syntax_only=16"
    );

    let aligned_total: u64 = line
        .split_whitespace()
        .find_map(|token| token.strip_prefix("aligned="))
        .expect("the line carries an aligned= total")
        .parse()
        .expect("the aligned= total is a count");
    assert_eq!(aligned_total, accounting.aligned_total(), "the total is the real total");

    let open = line.find('(').expect("the per-rule buckets are parenthesized");
    let close = line.find(')').expect("the per-rule buckets are parenthesized");
    let bucket_sum: u64 = line[open + 1..close]
        .split_whitespace()
        .map(|pair| {
            pair.split('=')
                .nth(1)
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or_else(|| panic!("every parenthesized entry is a bucket=count pair: {pair:?}"))
        })
        .sum();
    assert_eq!(
        bucket_sum, aligned_total,
        "the rendered buckets sum to the aligned= total — a bucket missing from the line breaks this: {line}"
    );

    // The refusal and syntax-only counts render alongside.
    for (label, value) in [
        ("text_mismatch", accounting.text_mismatch),
        ("semantic_only", accounting.semantic_only),
        ("duplicate_ambiguous", accounting.duplicate_ambiguous),
        ("unreadable_position", accounting.unreadable_position),
        ("syntax_only", accounting.syntax_only),
    ] {
        assert!(
            line.contains(&format!("{label}={value}")),
            "{label} renders on the line: {line}"
        );
    }
}

// _(The `--json build` projection carries every acceptance bucket)_ — with every accounting field
// non-zero, the machine projection's per-rule buckets sum to its aligned total, and the refusal
// counts are present. A bucket added to the accounting without a projection site breaks this sum, so
// a new rule can never silently vanish from `--json build`.
#[test]
fn build_json_projection_carries_every_bucket() {
    // Every bucket non-zero and distinct, in rule order. The array length is the rule count, so
    // this literal stops compiling when the vocabulary grows — which is what keeps "every bucket"
    // meaning every bucket.
    let accounting = JoinAccounting::with_counts([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], 13, 14, 15, 17, 16);
    let json = build_accounting_json(&accounting);

    let aligned = json["aligned"]
        .as_object()
        .expect("the projection carries an aligned block");
    assert_eq!(
        json["aligned"]["total"].as_u64(),
        Some(accounting.aligned_total()),
        "the projection's aligned total is the real total"
    );

    // Every per-rule bucket except the derived `total` sums to the aligned total.
    let bucket_sum: u64 = aligned
        .iter()
        .filter(|(name, _)| name.as_str() != "total")
        .map(|(name, value)| {
            value
                .as_u64()
                .unwrap_or_else(|| panic!("bucket {name} is a count: {value}"))
        })
        .sum();
    assert_eq!(
        bucket_sum,
        accounting.aligned_total(),
        "the projection's buckets sum to the aligned total — a bucket missing from it breaks this: {json}"
    );

    // The refusal and syntax-only counts sit alongside the acceptance buckets.
    for (label, value) in [
        ("text_mismatch", accounting.text_mismatch),
        ("semantic_only", accounting.semantic_only),
        ("duplicate_ambiguous", accounting.duplicate_ambiguous),
        ("unreadable_position", accounting.unreadable_position),
        ("syntax_only", accounting.syntax_only),
    ] {
        assert_eq!(
            json[label].as_u64(),
            Some(value),
            "{label} is carried in the projection: {json}"
        );
    }
}

// _(Scenario: Rebuilding an unchanged workspace analyzes nothing — the report)_ — the two build
// outcomes render distinctly: a skip's human line names the index current and the explicit rebuild
// option, and the machine projection carries `rebuilt` for both outcomes.
#[test]
fn build_outcome_renders_distinguish_a_skip_from_a_build() {
    let accounting = JoinAccounting::default();

    let skip = silent_cartographer::commands::BuildOutcome {
        accounting,
        undetermined_units: Default::default(),
        changed_during_build: Vec::new(),
        rebuilt: false,
        replaced_store: None,
        removed_temporary_stores: Vec::new(),
        environment_inputs: Vec::new(),
    };
    let line = silent_cartographer::commands::build_outcome_line(&skip);
    assert!(line.contains("already current"), "the skip line says so: {line}");
    assert!(line.contains("--force"), "the skip line names the escape hatch: {line}");
    let json = silent_cartographer::commands::build_outcome_json(&skip);
    assert_eq!(json["rebuilt"], serde_json::Value::Bool(false), "a skip: {json}");

    let built = silent_cartographer::commands::BuildOutcome {
        accounting,
        undetermined_units: Default::default(),
        changed_during_build: Vec::new(),
        rebuilt: true,
        replaced_store: None,
        removed_temporary_stores: Vec::new(),
        environment_inputs: Vec::new(),
    };
    let line = silent_cartographer::commands::build_outcome_line(&built);
    assert!(
        line.starts_with("built:"),
        "a build renders the accounting line: {line}"
    );
    let json = silent_cartographer::commands::build_outcome_json(&built);
    assert_eq!(json["rebuilt"], serde_json::Value::Bool(true), "a build: {json}");
}

/// An index over two documents, each defining `dupcrate::Widget` under an identical descriptor — a
/// duplicated-descriptor group with no group-addressed references (the disclosure surface cares only
/// about the group's shared descriptor and its definitions).
fn duplicated_group_index() -> ExtractedIndex {
    let widget = |doc: &str| ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "dupcrate",
            vec![DescriptorSegment::new("Widget", SegmentKind::Type)],
        )),
        kind: SymbolKind::Type,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: doc.to_string(),
            range: SourceRange::new(0, 7, 0, 13),
            role: OccurrenceRole::Definition,
        }],
    };
    ExtractedIndex {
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
        symbols: vec![widget("a.rs"), widget("b.rs")],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    }
}

// _(Duplicated descriptors are disclosed — retrievable branch)_ — a build with a duplicated
// descriptor discloses the group count in the summary and, with `--duplicates`, the group's shared
// descriptor and member definitions.
#[test]
fn duplicated_groups_are_retrievable_with_descriptor_and_definitions() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let a_source = "struct Widget;\n";
    let b_source = "struct Widget;\n";
    build_from_index(
        &db,
        "op-ws",
        dir.path(),
        &duplicated_group_index(),
        &[
            ("a.rs".to_string(), a_source.to_string()),
            ("b.rs".to_string(), b_source.to_string()),
        ],
    )
    .unwrap();

    let report = run_status(
        &db,
        dir.path(),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        false,
        false,
        true,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&report).unwrap();

    assert_eq!(
        v["duplicated_descriptors"]["group_count"].as_u64(),
        Some(1),
        "the summary discloses one duplicated group: {report}"
    );
    let groups = v["duplicated_descriptors"]["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "one group detail returned: {report}");
    let group = &groups[0];
    let defs = group["definitions"].as_array().unwrap();
    assert_eq!(
        defs.len(),
        2,
        "both definitions sharing the descriptor are listed: {group}"
    );
    let docs: std::collections::HashSet<&str> = defs.iter().map(|d| d["document_path"].as_str().unwrap()).collect();
    assert_eq!(
        docs,
        std::collections::HashSet::from(["a.rs", "b.rs"]),
        "each definition's own document is disclosed: {group}"
    );
}

// Descriptors that share segment names but differ in a segment kind are distinct descriptors, so
// their duplicates form separate groups and the group count counts them separately.
#[test]
fn descriptors_differing_only_in_segment_kind_are_separate_duplicated_groups() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    // Each symbol kind is the one translation derives from the descriptor's last segment.
    let definitions = [
        ("t0.rs", SegmentKind::Term, SymbolKind::Constant),
        ("t1.rs", SegmentKind::Term, SymbolKind::Constant),
        ("m0.rs", SegmentKind::Method, SymbolKind::Function),
        ("m1.rs", SegmentKind::Method, SymbolKind::Function),
    ];
    let index = ExtractedIndex {
        provenance: support::provenance(),
        documents: definitions
            .iter()
            .map(|(path, _, _)| SourceDocument {
                path: path.to_string(),
                encoding: PositionEncoding::Utf8,
            })
            .collect(),
        symbols: definitions
            .iter()
            .map(|(path, segment, kind)| ExtractedSymbol {
                descriptor: Some(Descriptor::new("dupcrate", vec![DescriptorSegment::new("f", *segment)])),
                kind: *kind,
                class: SymbolClass::InWorkspace,
                occurrences: vec![ExtractedOccurrence {
                    document_path: path.to_string(),
                    range: SourceRange::new(0, 3, 0, 4),
                    role: OccurrenceRole::Definition,
                }],
            })
            .collect(),
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let sources: Vec<(String, String)> = definitions
        .iter()
        .map(|(path, _, _)| (path.to_string(), "fn f() {}\n".to_string()))
        .collect();
    build_from_index(&db, "op-ws", dir.path(), &index, &sources).unwrap();

    let report = run_status(
        &db,
        dir.path(),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        false,
        false,
        true,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&report).unwrap();

    assert_eq!(v["duplicated_descriptors"]["group_count"].as_u64(), Some(2), "{report}");
    let groups = v["duplicated_descriptors"]["groups"].as_array().unwrap();
    let mut documents: Vec<Vec<(&str, &str)>> = groups
        .iter()
        .map(|g| {
            let mut docs: Vec<(&str, &str)> = g["definitions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| (d["document_path"].as_str().unwrap(), d["kind"].as_str().unwrap()))
                .collect();
            docs.sort();
            docs
        })
        .collect();
    documents.sort();
    assert_eq!(
        documents,
        vec![
            vec![("m0.rs", "function"), ("m1.rs", "function")],
            vec![("t0.rs", "constant"), ("t1.rs", "constant")],
        ],
        "{report}"
    );

    let human = run_status(
        &db,
        dir.path(),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        false,
        false,
        false,
        true,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .unwrap();
    for (document, kind) in [("t0.rs", "constant"), ("m0.rs", "function")] {
        assert!(
            human
                .lines()
                .any(|line| line.contains(&format!("(f, {kind}) {document}"))),
            "each listed definition shows its kind: {human}"
        );
    }
}

// _(Duplicated descriptors are disclosed — no-duplicates branch)_ — a build with no duplicated
// descriptor discloses a definite zero group count, distinct from an unavailable answer.
#[test]
fn no_duplicates_is_a_definite_zero_group_count() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    build_from_index(&db, "op-ws", dir.path(), &support::fixture_index(), &sources()).unwrap();

    let report = run_status(
        &db,
        dir.path(),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        false,
        false,
        true,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&report).unwrap();

    assert_eq!(
        v["duplicated_descriptors"]["group_count"].as_u64(),
        Some(0),
        "a definite zero, not a missing field: {report}"
    );
    assert_eq!(
        v["duplicated_descriptors"]["groups"].as_array().unwrap().len(),
        0,
        "an explicit empty set of groups: {report}"
    );
}

// _(Duplicated descriptors are disclosed — summary surface)_ — the duplicated-group count is present
// in `status` JSON even without the `--duplicates` detail flag.
#[test]
fn status_json_always_carries_the_duplicated_group_count() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let a_source = "struct Widget;\n";
    let b_source = "struct Widget;\n";
    build_from_index(
        &db,
        "op-ws",
        dir.path(),
        &duplicated_group_index(),
        &[
            ("a.rs".to_string(), a_source.to_string()),
            ("b.rs".to_string(), b_source.to_string()),
        ],
    )
    .unwrap();

    // No --duplicates flag: the count is still present, but not the per-group detail.
    let report = run_status(
        &db,
        dir.path(),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        false,
        false,
        false,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(
        v["duplicated_descriptors"]["group_count"].as_u64(),
        Some(1),
        "the group count is always disclosed alongside the join-outcome counts: {report}"
    );
    assert!(
        v["duplicated_descriptors"].get("groups").is_none(),
        "per-group detail is withheld without --duplicates: {report}"
    );
}

/// Write a minimal manifest of the given name into `dir`.
fn write_manifest(dir: &Path, name: &str) {
    std::fs::write(dir.join(name), "# fixture manifest\n").unwrap();
}

/// The fixture index as a Rust build records it: with the target inventory its package declares and the
/// digest of the manifest `dir` holds, which the currency check compares.
fn fixture_index_with_targets(dir: &Path) -> ExtractedIndex {
    let mut index = support::fixture_index();
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    index.targets = TargetInventory::Available {
        targets: vec![BuildTarget {
            package: "mycrate".to_string(),
            kind: "lib".to_string(),
            name: "mycrate".to_string(),
            root: support::DOC.to_string(),
            manifest: "Cargo.toml".to_string(),
        }],
        manifests: [("Cargo.toml".to_string(), text_hash(&manifest))].into(),
    };
    index
}

// _(Scenario: Single-language workspace selects its backend)_ — a workspace declaring only a
// pyproject.toml selects the Python backend with no explicit selection, and the selected backend's
// analyzer identity (what build records as provenance) is scip-python.
#[test]
fn python_manifest_selects_python_backend() {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), "pyproject.toml");

    let language = detect_language(None, dir.path()).unwrap();
    assert_eq!(language, Language::Python, "pyproject.toml marks Python");
    assert_eq!(
        PythonIndexer::ScipPython.analyzer_name(),
        "scip-python",
        "the selected backend's provenance identity"
    );

    // Driving `build` down the selected path reaches the Python backend: with the indexer
    // deterministically absent, the refusal names scip-python — evidence of the selection.
    std::fs::create_dir(dir.path().join(".venv")).unwrap();
    let db = dir.path().join("index.db");
    let missing_tool = dir.path().join("no-tools").join("scip-python");
    let err = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        "rust-analyzer",
        &scip_python_at(missing_tool.to_str().unwrap()),
        None,
        None,
        None,
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the indexer is absent");
    assert!(
        err.to_string().contains("scip-python"),
        "the build went down the Python path: {err}"
    );
}

// _(Scenario: Two manifests without a selection refuse)_ — both manifests and no explicit selection
// is a typed refusal naming the selection mechanism, and no store is written from the attempt.
#[test]
fn two_manifests_without_selection_refuse() {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), "Cargo.toml");
    write_manifest(dir.path(), "pyproject.toml");

    let db = dir.path().join("index.db");
    let err = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        "rust-analyzer",
        &scip_python_at("scip-python"),
        None,
        None,
        None,
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("two manifests are ambiguous");
    assert!(
        err.to_string().contains("--language"),
        "the refusal names the selection mechanism: {err}"
    );
    assert!(!db.exists(), "no store is written from the refused attempt");
}

// _(Scenario: Explicit selection overrides detection)_ — with both manifests present, an explicit
// selection chooses the backend; an explicit selection also needs no manifest at all (legacy
// layouts are served by the flag rather than detection heuristics).
#[test]
fn explicit_selection_overrides_detection() {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), "Cargo.toml");
    write_manifest(dir.path(), "pyproject.toml");

    assert_eq!(
        detect_language(Some(Language::Rust), dir.path()).unwrap(),
        Language::Rust
    );
    assert_eq!(
        detect_language(Some(Language::Python), dir.path()).unwrap(),
        Language::Python
    );

    let bare = tempfile::tempdir().unwrap();
    assert_eq!(
        detect_language(Some(Language::Python), bare.path()).unwrap(),
        Language::Python,
        "an explicit selection needs no manifest"
    );

    // And with no manifest and no selection, the refusal says no supported project was detected.
    let err = detect_language(None, bare.path()).expect_err("nothing to detect");
    assert!(
        err.to_string().contains("no supported project"),
        "the refusal is a teaching error: {err}"
    );
}

// _(Scenario: Missing indexer tool refuses with guidance — the store-untouched clause)_ — a build
// attempt that fails on an unavailable tool leaves an existing store's rows and metadata
// byte-identical, on both backends' refusal paths.
#[test]
fn failed_build_leaves_existing_store_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    build_from_index(&db, "op-ws", dir.path(), &support::fixture_index(), &sources()).unwrap();
    let before = std::fs::read(&db).unwrap();

    // The Rust path, refused on an unavailable rust-analyzer.
    write_manifest(dir.path(), "Cargo.toml");
    let missing_analyzer = dir.path().join("no-tools").join("rust-analyzer");
    run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        missing_analyzer.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        None,
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the analyzer is absent");
    assert_eq!(
        std::fs::read(&db).unwrap(),
        before,
        "the store is byte-identical after the refused Rust build"
    );

    // The Python path, refused on an unavailable scip-python (explicitly selected so the ambient
    // machine's manifests play no part).
    std::fs::create_dir(dir.path().join(".venv")).unwrap();
    let missing_scip = dir.path().join("no-tools").join("scip-python");
    run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        "rust-analyzer",
        &scip_python_at(missing_scip.to_str().unwrap()),
        None,
        None,
        Some(Language::Python),
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the indexer is absent");
    assert_eq!(
        std::fs::read(&db).unwrap(),
        before,
        "the store is byte-identical after the refused Python build"
    );
}

// _(Scenario: Unresolvable environment refuses with guidance — explicit-flag half)_ — an explicit
// `--environment` pointing at a nonexistent path refuses with the typed environment error before
// the tool is even looked up (environment resolution precedes adapter construction) and before any
// store is touched.
#[test]
fn explicit_environment_refusal_precedes_tool_lookup() {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), "pyproject.toml");

    let db = dir.path().join("index.db");
    let missing_env = dir.path().join("no-such-venv");
    // The scip-python argument is also deliberately absent: seeing the *environment* error proves
    // resolution ran first and the tool was never looked up.
    let missing_tool = dir.path().join("no-tools").join("scip-python");
    let err = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        "rust-analyzer",
        &scip_python_at(missing_tool.to_str().unwrap()),
        None,
        Some(missing_env.as_path()),
        None,
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the explicit environment does not exist");
    let message = err.to_string();
    assert!(
        message.contains("environment") && message.contains("no-such-venv"),
        "the typed refusal names the explicit environment problem: {message}"
    );
    assert!(
        !message.contains("scip-python"),
        "the refusal precedes any tool lookup: {message}"
    );
    assert!(!db.exists(), "no store is touched by the refused attempt");
}

/// A workspace directory holding the fixture's single source file at its real path, so a query from
/// it recomputes exactly the content hash the fixture build recorded — which keeps freshness out of
/// the way when a test is about workspace identity rather than drift.
fn workspace_with_fixture_source() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(support::DOC);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, support::SOURCE).unwrap();
    dir
}

/// Retrieve a symbol through the `get` handler, in machine or human form.
fn get_answer(db: &Path, root: &Path, json: bool) -> String {
    silent_cartographer::commands::run_get(
        db,
        root,
        "not-a-real-analyzer",
        Some("net::Client::connect"),
        /* at */ None,
        Detail::Location,
        /* max_lines */ 0,
        /* from */ 1,
        /* max_lines_explicit */ false,
        /* from_explicit */ false,
        /* limit */ 25,
        /* cursor */ None,
        json,
        /* styled */ false,
        silent_cartographer::cli::PositionUnit::Line,
    )
    .expect("the query answers")
}

// _(Read operations create no store)_ — a query and a status request against a path where no file
// exists both refuse, name the build that would fix it, and leave the path empty. A read that
// silently conjured an empty store would answer later queries from a graph nobody built.
#[test]
fn a_query_or_status_against_a_missing_store_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");

    let query_err = silent_cartographer::commands::run_get(
        &db,
        dir.path(),
        "not-a-real-analyzer",
        Some("net::Client"),
        None,
        Detail::Location,
        0,
        1,
        false,
        false,
        25,
        None,
        true,
        false,
        silent_cartographer::cli::PositionUnit::Line,
    )
    .expect_err("a query against nothing refuses");
    let status_err = run_status(
        &db,
        dir.path(),
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        false,
        false,
        false,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .expect_err("a status request against nothing refuses");

    for (what, err) in [("query", query_err), ("status", status_err)] {
        let message = format!("{err:#}");
        assert!(message.contains("c10r build"), "{what} names the remedy: {message}");
        assert_eq!(
            silent_cartographer::exit::classify(&err),
            silent_cartographer::exit::ExitCode::NoIndex,
            "{what} refuses as an absent index: {message}"
        );
    }
    assert!(!db.exists(), "neither read brought a store into being");
}

// _(Stores record and disclose their workspace: matching workspace carries no marker)_ — an answer
// from the workspace its store was built for carries no workspace disclosure at all, in the machine
// answer or the human render.
#[test]
fn a_matching_workspace_carries_no_marker() {
    let dir = workspace_with_fixture_source();
    let db = dir.path().join("index.db");
    build_from_index(&db, "op-ws", dir.path(), &support::fixture_index(), &sources()).unwrap();

    let machine: serde_json::Value = serde_json::from_str(&get_answer(&db, dir.path(), true)).unwrap();
    assert!(
        machine.get("workspace_relation").is_none(),
        "a matched workspace carries no marker: {machine}"
    );
    assert_eq!(
        machine["stale"], false,
        "the fixture source is on disk, so nothing drifted"
    );

    let human = get_answer(&db, dir.path(), false);
    assert!(
        !human.contains("workspace"),
        "the human render carries no workspace line: {human}"
    );
}

// _(Stores record and disclose their workspace: different workspace carries the marker)_ — an answer
// from a store built for somewhere else carries the mismatch marker, naming the root it was built
// for, in the machine answer and the human render alike. The graph is confidently about another
// project, which is the one thing an unmarked answer would hide.
#[test]
fn a_different_workspace_carries_the_marker_in_both_renderings() {
    let built_in = workspace_with_fixture_source();
    let queried_from = workspace_with_fixture_source();
    let db = built_in.path().join("index.db");
    build_from_index(&db, "op-ws", built_in.path(), &support::fixture_index(), &sources()).unwrap();

    let recorded = std::fs::canonicalize(built_in.path()).unwrap().display().to_string();

    let machine: serde_json::Value = serde_json::from_str(&get_answer(&db, queried_from.path(), true)).unwrap();
    assert_eq!(
        machine["workspace_relation"]["state"], "mismatched",
        "the answer discloses the mismatch: {machine}"
    );
    assert_eq!(
        machine["workspace_relation"]["recorded_root"], recorded,
        "the disclosure names the workspace the store describes: {machine}"
    );

    let human = get_answer(&db, queried_from.path(), false);
    assert!(
        human.contains("different workspace") && human.contains(&recorded) && human.contains("c10r build"),
        "the human render names the mismatch and the recorded root: {human}"
    );
}

// _(Stores record and disclose their workspace: the marker composes with staleness)_ — a store built
// elsewhere whose sources have also drifted carries both the mismatch marker and the staleness flag,
// each independently. Staleness says the graph is behind; the marker says it is about somewhere else,
// and reporting only the first would explain the wrong problem.
#[test]
fn the_mismatch_marker_composes_with_staleness() {
    let built_in = workspace_with_fixture_source();
    let queried_from = workspace_with_fixture_source();
    let db = built_in.path().join("index.db");
    build_from_index(&db, "op-ws", built_in.path(), &support::fixture_index(), &sources()).unwrap();

    // Drift the queried workspace's source away from what the store recorded.
    std::fs::write(
        queried_from.path().join(support::DOC),
        format!("{}\n// drifted\n", support::SOURCE),
    )
    .unwrap();

    let machine: serde_json::Value = serde_json::from_str(&get_answer(&db, queried_from.path(), true)).unwrap();
    assert_eq!(
        machine["workspace_relation"]["state"], "mismatched",
        "the mismatch is disclosed: {machine}"
    );
    assert_eq!(
        machine["stale"], true,
        "the staleness flag stands on its own: {machine}"
    );
    assert_eq!(machine["freshness"], "stale_content", "with its own reason: {machine}");
}

// _(Stores record and disclose their workspace: an unevaluable comparison is disclosed as unknown)_
// — a store that records no workspace root cannot be compared against anything, so its answers say
// the relationship is unknown rather than carrying no marker. Silence is what a match looks like, and
// "I could not tell" must never be served as "they match".
#[test]
fn a_store_recording_no_workspace_is_disclosed_as_unknown() {
    let dir = workspace_with_fixture_source();
    let db = dir.path().join("index.db");
    build_from_index(&db, "op-ws", dir.path(), &support::fixture_index(), &sources()).unwrap();

    // A root that could not be recorded exactly — what a build over a workspace path that will not
    // convert to text leaves behind.
    {
        let store = GraphStore::open_or_replace(&db).unwrap();
        let mut meta = store.read_metadata().unwrap().expect("the fixture recorded metadata");
        meta.workspace_root = None;
        store.write_metadata(&meta).unwrap();
    }

    let machine: serde_json::Value = serde_json::from_str(&get_answer(&db, dir.path(), true)).unwrap();
    assert_eq!(
        machine["workspace_relation"]["state"], "unknown",
        "the answer discloses that the comparison could not be made: {machine}"
    );
    assert!(
        machine["workspace_relation"].get("recorded_root").is_none(),
        "there is no root to name: {machine}"
    );

    let human = get_answer(&db, dir.path(), false);
    assert!(
        human.contains("could not compare") && human.contains("c10r build"),
        "the human render says so too: {human}"
    );
}

// _(Stores record and disclose their workspace: every query family discloses)_ — the disclosure is a
// property of the answer envelope, not of one command, so `trace` (both its plain-relation and its
// `dependents` answer), `find`, and `status` carry it too.
#[test]
fn every_query_family_carries_the_workspace_disclosure() {
    let built_in = workspace_with_fixture_source();
    let queried_from = workspace_with_fixture_source();
    let db = built_in.path().join("index.db");
    build_from_index(&db, "op-ws", built_in.path(), &support::fixture_index(), &sources()).unwrap();
    let root = queried_from.path();

    let trace = silent_cartographer::commands::run_trace(
        &db,
        root,
        "not-a-real-analyzer",
        "net::Client",
        silent_cartographer::query::Relation::Contains,
        None,
        None,
        0,
        false,
        silent_cartographer::query::OrderMode::Ranked,
        false,
        25,
        None,
        true,
        false,
        silent_cartographer::cli::PositionUnit::Line,
    )
    .expect("trace answers");
    // `dependents` assembles its own answer shape, so it is a separate site the disclosure has to
    // reach — a relation-by-relation check, not a single wiring point.
    let dependents = silent_cartographer::commands::run_trace(
        &db,
        root,
        "not-a-real-analyzer",
        "net::Client::connect",
        silent_cartographer::query::Relation::Dependents,
        Some(1),
        None,
        0,
        false,
        silent_cartographer::query::OrderMode::Ranked,
        false,
        25,
        None,
        true,
        false,
        silent_cartographer::cli::PositionUnit::Line,
    )
    .expect("dependents answers");
    let find = silent_cartographer::commands::run_find(
        &db,
        root,
        "not-a-real-analyzer",
        "connect",
        25,
        None,
        true,
        false,
        silent_cartographer::cli::PositionUnit::Line,
    )
    .expect("find answers");
    let status = run_status(
        &db,
        root,
        "not-a-real-analyzer",
        &PythonExecutables::default(),
        true,
        false,
        false,
        false,
        silent_cartographer::cli::PositionUnit::Line,
        None,
        25,
        None,
    )
    .expect("status answers");

    for (command, answer) in [
        ("trace", trace),
        ("dependents", dependents),
        ("find", find),
        ("status", status),
    ] {
        let value: serde_json::Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(
            value["workspace_relation"]["state"], "mismatched",
            "{command} discloses the mismatch: {value}"
        );
    }
}

// _(Stores record and disclose their workspace: a build hands a store between workspaces)_ — building
// over a store recorded for a different workspace succeeds and re-records the workspace the store now
// describes, which clears the marker for later queries from there.
#[test]
fn a_build_over_another_workspaces_store_re_records_the_workspace() {
    let first = workspace_with_fixture_source();
    let second = workspace_with_fixture_source();
    let db = second.path().join("index.db");
    build_from_index(&db, "op-ws", first.path(), &support::fixture_index(), &sources()).unwrap();

    build_from_index(&db, "op-ws", second.path(), &support::fixture_index(), &sources()).unwrap();

    let machine: serde_json::Value = serde_json::from_str(&get_answer(&db, second.path(), true)).unwrap();
    assert!(
        machine.get("workspace_relation").is_none(),
        "the rebuild re-recorded the workspace, clearing the marker: {machine}"
    );
}

// _(Store ownership recognition: a redirected path is refused)_ — a `--db` path that resolves through
// a symlink to a database c10r did not create is refused, and the link's target is left
// byte-identical. A symlinked `.c10r` directory is exactly how a mis-pointed path stops looking
// mis-pointed.
#[cfg(unix)]
#[test]
fn a_symlinked_path_to_a_foreign_database_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("someone-elses.db");
    {
        let conn = rusqlite::Connection::open(&target).unwrap();
        conn.execute_batch("CREATE TABLE payroll (x); INSERT INTO payroll VALUES (1);")
            .unwrap();
        conn.pragma_update(None, "user_version", 4i64).unwrap();
    }
    let before = std::fs::read(&target).unwrap();

    let link = dir.path().join("index.db");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let err = build_from_index(&link, "op-ws", dir.path(), &support::fixture_index(), &sources())
        .expect_err("a build through the link refuses");
    assert!(
        err.chain().any(|e| matches!(
            e.downcast_ref::<silent_cartographer::graph::store::StoreOpenError>(),
            Some(silent_cartographer::graph::store::StoreOpenError::UnrecognizedStore { .. })
        )),
        "the refusal is the typed ownership error: {err:#}"
    );
    assert_eq!(
        std::fs::read(&target).unwrap(),
        before,
        "the link's target is untouched"
    );
}

/// Write an executable stub analyzer that answers `--version` with `version` and fails every other
/// invocation, so a test can tell whether a build attempted analysis.
fn write_version_only_stub(dir: &Path, name: &str, version: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join(name);
    std::fs::write(
        &path,
        format!("#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo \"{version}\"\n  exit 0\nfi\nexit 1\n"),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).unwrap();
    path
}

/// A workspace whose store already describes it, alongside a stub analyzer that reports the recorded
/// version and fails if asked to analyze.
fn already_built_workspace() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), "Cargo.toml");
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join(support::DOC), support::SOURCE).unwrap();

    let db = dir.path().join("index.db");
    build_from_index(
        &db,
        "op-ws",
        dir.path(),
        &fixture_index_with_targets(dir.path()),
        &sources(),
    )
    .unwrap();

    let stub = write_version_only_stub(dir.path(), "rust-analyzer", &support::provenance().analyzer_version);
    (dir, db, stub)
}

// _(Scenario: Rebuilding an unchanged workspace analyzes nothing)_ — the stub analyzer fails on any
// invocation other than `--version`, so a build that reports the index already current is a build
// that never analyzed; the store's bytes are unchanged.
#[test]
fn a_build_over_an_unchanged_workspace_analyzes_nothing() {
    let (dir, db, stub) = already_built_workspace();
    let before = std::fs::read(&db).unwrap();

    let outcome = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        stub.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect("an already-current index is not an error");

    assert!(!outcome.rebuilt, "the build reports the index already current");
    assert_eq!(std::fs::read(&db).unwrap(), before, "the store is byte-identical");
}

// _(Scenario: A changed chunk parameter rebuilds)_ — the same workspace, sources, analyzer, and
// environment under a different chunk size is not current: the build analyzes (which the stub
// refuses, surfacing as an indexing failure), while the unchanged-parameter arm still skips.
#[test]
fn a_changed_chunk_parameter_rebuilds() {
    use silent_cartographer::graph::chunk::ChunkParams;

    let (dir, db, stub) = already_built_workspace();

    let outcome = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        stub.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect("unchanged parameters remain current");
    assert!(!outcome.rebuilt, "the unchanged-parameter arm skips");

    let err = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        stub.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        ForcedBuild::No,
        &ChunkParams {
            chunk_size: 256,
            overlap: 0,
        },
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("a changed chunk size drives the build to analyze, which the stub refuses");
    assert!(
        err.to_string().contains("could not index the workspace"),
        "the changed-parameter build attempted analysis: {err}"
    );
}

// _(Scenario: A renamed binary rebuilds)_, unavailable arm — a Rust store recorded while the
// target inventory was unavailable carries no unit marker, so it is never current: the next build
// analyzes (which the stub refuses), however unchanged the workspace is.
#[test]
fn a_rust_store_recorded_without_an_inventory_is_not_current() {
    use silent_cartographer::semantic::model::InventoryFailure;

    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), "Cargo.toml");
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join(support::DOC), support::SOURCE).unwrap();
    let mut index = fixture_index_with_targets(dir.path());
    index.targets = TargetInventory::Unavailable(InventoryFailure::MetadataTimeout);
    let db = dir.path().join("index.db");
    build_from_index(&db, "op-ws", dir.path(), &index, &sources()).unwrap();
    let stub = write_version_only_stub(dir.path(), "rust-analyzer", &support::provenance().analyzer_version);

    let err = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        stub.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("an unavailable recorded inventory drives the build to analyze, which the stub refuses");
    assert!(
        err.to_string().contains("could not index the workspace"),
        "the build attempted analysis: {err}"
    );
}

// _(Scenario: An explicit rebuild ignores currency)_ — with the explicit option the same workspace is
// analyzed, which the stub refuses, so the attempt surfaces as an indexing failure rather than as a
// skip.
#[test]
fn an_explicit_rebuild_analyzes_an_unchanged_workspace() {
    let (dir, db, stub) = already_built_workspace();

    let err = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        stub.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        ForcedBuild::Confirmed,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the stub analyzer refuses to analyze");
    assert!(
        err.to_string().contains("could not index the workspace"),
        "the forced build attempted analysis: {err}"
    );
}

// _(Scenario: Rebuilding an unchanged workspace analyzes nothing — unreadable-metadata arm)_ — a
// recognized store whose recorded metadata cannot be read is not current: the build analyzes and
// re-records rather than aborting on the corrupt row.
#[test]
fn corrupt_metadata_in_a_recognized_store_rebuilds() {
    let (dir, db, stub) = already_built_workspace();
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute("UPDATE index_metadata SET environment = 'not json'", [])
            .unwrap();
    }

    let err = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        stub.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the stub analyzer refuses to analyze");
    assert!(
        err.to_string().contains("could not index the workspace"),
        "corrupt metadata drove the build to analyze: {err}"
    );
}

// _(Scenario: An edited source rebuilds)_ — editing one source file makes the store stale, so the
// build analyzes rather than reporting the index current.
#[test]
fn an_edited_source_rebuilds() {
    let (dir, db, stub) = already_built_workspace();
    std::fs::write(
        dir.path().join(support::DOC),
        format!("{}\n// edited\n", support::SOURCE),
    )
    .unwrap();

    let err = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        stub.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the stub analyzer refuses to analyze");
    assert!(
        err.to_string().contains("could not index the workspace"),
        "the changed source drove the build to analyze: {err}"
    );
}

// _(Scenario: A changed analyzer rebuilds)_ — the same sources under a different analyzer version are
// not current, because resolution can differ between analyzer versions.
#[test]
fn a_changed_analyzer_version_rebuilds() {
    let (dir, db, _) = already_built_workspace();
    let newer = write_version_only_stub(dir.path(), "rust-analyzer-next", "9.99.0");

    let err = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        newer.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the stub analyzer refuses to analyze");
    assert!(
        err.to_string().contains("could not index the workspace"),
        "the changed analyzer version drove the build to analyze: {err}"
    );
}

/// A fake Python environment under `dir/.venv`: a version-only `bin/python` stub and a
/// site-packages directory holding one installed distribution — enough for `environment_facts` to
/// resolve an interpreter version and a package fingerprint.
fn write_fake_venv(dir: &Path) -> std::path::PathBuf {
    let venv = dir.join(".venv");
    let bin = venv.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_version_only_stub(&bin, "python", "Python 3.12.0");
    let site = venv.join("lib").join("python3.12").join("site-packages");
    std::fs::create_dir_all(site.join("foo-1.0.dist-info")).unwrap();
    venv
}

// _(Scenario: A changed environment rebuilds)_ — the same sources under the same analyzer but a
// drifted interpreter environment (here, one more installed distribution) are not current, because
// Python resolution depends on the installed packages.
#[test]
fn a_changed_declared_environment_rebuilds() {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), "pyproject.toml");
    std::fs::write(dir.path().join("app.py"), "x = 1\n").unwrap();
    let venv = write_fake_venv(dir.path());
    // Canonical, matching what `run_build` below resolves the same `venv` argument to, so the
    // sanity check's "unchanged" comparison actually compares the same spelling.
    let canonical_venv = std::fs::canonicalize(&venv).unwrap();
    let stub = write_version_only_stub(dir.path(), "scip-python", "0.6.0");

    // Record the store exactly as a Python build would: scip-python provenance, the environment
    // facts in effect, and the hash of the sources discovery collects.
    let index = ExtractedIndex {
        provenance: AnalyzerProvenance {
            analyzer_name: "scip-python".to_string(),
            analyzer_version: "0.6.0".to_string(),
        },
        documents: vec![],
        symbols: vec![],
        duplicate_groups: vec![],
        targets: Default::default(),
        environment: Some(environment_facts(&canonical_venv).unwrap()),
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    let db = dir.path().join("index.db");
    let collected = collect_python_sources(dir.path()).unwrap();
    build_from_index(&db, "op-ws", dir.path(), &index, &collected).unwrap();

    // Sanity: with the environment unchanged the build reports the index already current, so the
    // rebuild below is attributable to the environment alone.
    let outcome = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        "rust-analyzer",
        &scip_python_at(stub.to_str().unwrap()),
        None,
        Some(venv.as_path()),
        None,
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect("an unchanged environment is current");
    assert!(!outcome.rebuilt, "the unchanged environment reports the index current");

    // Install one more distribution: the package fingerprint drifts.
    std::fs::create_dir(
        venv.join("lib")
            .join("python3.12")
            .join("site-packages")
            .join("bar-2.0.dist-info"),
    )
    .unwrap();

    let err = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        "rust-analyzer",
        &scip_python_at(stub.to_str().unwrap()),
        None,
        Some(venv.as_path()),
        None,
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the stub indexer refuses to analyze");
    assert!(
        err.to_string().contains("could not index the workspace"),
        "the changed environment drove the build to analyze: {err}"
    );
}

// _(Scenario: An absent index builds)_ — with no store at the path there is nothing to compare
// against, so the build analyzes.
#[test]
fn an_absent_index_builds() {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), "Cargo.toml");
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join(support::DOC), support::SOURCE).unwrap();
    let stub = write_version_only_stub(dir.path(), "rust-analyzer", "1.85.0");

    let err = run_build(
        &dir.path().join("absent.db"),
        Some("op-ws"),
        dir.path(),
        stub.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the stub analyzer refuses to analyze");
    assert!(
        err.to_string().contains("could not index the workspace"),
        "the absent index drove the build to analyze: {err}"
    );
}

// _(Scenario: An absent index builds — incompatible-store arm)_ — the other way to have no
// compatible store to compare against: one c10r created under a schema version this binary does not
// recognize. It is never reported current; the build analyzes and replaces it, leaving a store at
// the current schema version.
#[test]
fn an_incompatible_store_builds_rather_than_reporting_it_current() {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), "Cargo.toml");
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join(support::DOC), support::SOURCE).unwrap();

    let db = dir.path().join("index.db");
    write_marked_old_store(&db);
    let stub = write_indexing_stub(dir.path(), "rust-analyzer", "1.85.0");

    let outcome = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        stub.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect("an incompatible store is c10r's own to replace, not a refusal");

    assert!(outcome.rebuilt, "the incompatible store drove the build to analyze");
    let conn = rusqlite::Connection::open(&db).unwrap();
    let stamped: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(
        stamped,
        silent_cartographer::graph::schema::SCHEMA_VERSION,
        "the replaced store carries the current schema version"
    );
}

// _(Source discovery excludes undecodable files — build completes and stays queryable)_ — a
// workspace holding a source file whose bytes are not valid UTF-8, alongside the fixture's decodable
// document, still builds to a queryable index: `collect_rust_sources` (the same discovery `run_build`
// calls) excludes the undecodable file rather than failing, and the fixture's symbol is retrievable
// exactly as it is from a workspace holding no undecodable file.
#[test]
fn a_build_completes_and_stays_queryable_with_an_undecodable_file_present() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join(support::DOC), support::SOURCE).unwrap();
    // A CP-1251 encoding of a Cyrillic comment: bytes that are not valid UTF-8.
    std::fs::write(dir.path().join("src/undecodable.rs"), [b'/', b'/', 0xCF, 0xF0, b'\n']).unwrap();

    let collected = collect_rust_sources(dir.path()).expect("discovery excludes the bad file, not fails");
    assert!(
        collected.iter().all(|(path, _)| path != "src/undecodable.rs"),
        "the undecodable file is excluded from what a build would ingest"
    );

    let db = dir.path().join("index.db");
    build_from_index(&db, "op-ws", dir.path(), &support::fixture_index(), &collected).unwrap();

    let store = GraphStore::open(&db).unwrap();
    let engine = QueryEngine::new(&store, support::provenance(), content_hash(&collected), None);
    let answer = engine.get("net::Client::connect", Detail::Body, None, 1).unwrap();
    assert!(
        matches!(answer.outcome, Outcome::Found { .. }),
        "a symbol from the decodable sibling is retrievable: {answer:?}"
    );
}

// _(Source discovery excludes undecodable files — build and currency check agree)_ — the store is
// seeded exactly as `build_from_index` above seeds it, over sources `collect_rust_sources` has
// already excluded the undecodable file from. `run_build`'s currency check recollects and rehashes
// through the same discovery, so the index it just built reports current: the build side and the
// currency-check side exclude the same file.
#[test]
fn a_build_and_the_currency_check_agree_on_an_undecodable_file() {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), "Cargo.toml");
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join(support::DOC), support::SOURCE).unwrap();
    std::fs::write(dir.path().join("src/undecodable.rs"), [b'/', b'/', 0xCF, 0xF0, b'\n']).unwrap();

    let collected = collect_rust_sources(dir.path()).unwrap();
    let db = dir.path().join("index.db");
    build_from_index(
        &db,
        "op-ws",
        dir.path(),
        &fixture_index_with_targets(dir.path()),
        &collected,
    )
    .unwrap();

    let stub = write_version_only_stub(dir.path(), "rust-analyzer", &support::provenance().analyzer_version);
    let outcome = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        stub.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect("the seeded index is current");

    assert!(
        !outcome.rebuilt,
        "the currency check sees the same discovered set the seeding build did"
    );
}

// _(Scenario: A store recorded for another workspace builds)_ — the same sources under a different
// workspace identity produce different canonical identities, so a store recorded for another
// workspace is never current: the build analyzes and re-records rather than skipping.
#[test]
fn a_store_recorded_for_another_workspace_is_not_current() {
    let (dir, db, stub) = already_built_workspace();

    let err = run_build(
        &db,
        Some("a-different-workspace"),
        dir.path(),
        stub.to_str().unwrap(),
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the stub analyzer refuses to analyze");
    assert!(
        err.to_string().contains("could not index the workspace"),
        "the workspace mismatch drove the build to analyze: {err}"
    );
}

/// Write an executable stub analyzer that answers `--version` with `version` and, for any other
/// invocation, writes an empty SCIP index to the path after `--output` and succeeds — so a build
/// driven by it runs to completion without a real analyzer.
fn write_indexing_stub(dir: &Path, name: &str, version: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join(name);
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then\n  echo \"{version}\"\n  exit 0\nfi\n\
             while [ $# -gt 0 ]; do\n\
             \x20 if [ \"$1\" = \"--output\" ]; then\n    : > \"$2\"\n    exit 0\n  fi\n\
             \x20 shift\n\
             done\n\
             exit 1\n"
        ),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).unwrap();
    path
}

// _(Scenario: A store recorded for another workspace builds)_ — the recorded workspace root is part
// of the same comparison, and the whole outcome holds: the build analyzes rather than reporting the
// index current, discloses the handoff naming both roots, and leaves the store recording the
// workspace it now describes. Driven through the built binary, because the disclosure is a
// stderr-stream guarantee.
#[test]
fn a_store_recorded_at_another_root_builds_discloses_and_re_records() {
    // The original workspace is kept alive for the store it holds, but the build runs against the
    // second one below.
    let (dir, db, _) = already_built_workspace();
    let stub = write_indexing_stub(
        dir.path(),
        "rust-analyzer-indexing",
        &support::provenance().analyzer_version,
    );
    let recorded_root = std::fs::canonicalize(dir.path()).unwrap();

    // A second workspace holding byte-identical sources, so only the recorded root differs.
    let elsewhere = tempfile::tempdir().unwrap();
    write_manifest(elsewhere.path(), "Cargo.toml");
    std::fs::create_dir_all(elsewhere.path().join("src")).unwrap();
    std::fs::write(elsewhere.path().join(support::DOC), support::SOURCE).unwrap();
    let new_root = std::fs::canonicalize(elsewhere.path()).unwrap();

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_c10r"))
        .arg("--db")
        .arg(&db)
        .args(["--workspace", "op-ws", "build"])
        .arg(elsewhere.path())
        .arg("--rust-analyzer")
        .arg(&stub)
        .args(["--language", "rust"])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "the handoff build succeeds: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let notice = String::from_utf8_lossy(&out.stderr);
    assert!(
        notice.contains(recorded_root.to_str().unwrap()) && notice.contains(new_root.to_str().unwrap()),
        "the handoff is disclosed naming both roots: {notice}"
    );

    let store = GraphStore::open(&db).unwrap();
    let metadata = store.read_metadata().unwrap().expect("the handoff build re-recorded");
    assert_eq!(
        metadata.workspace_root.as_deref(),
        new_root.to_str(),
        "the store records the workspace it now describes"
    );
}

/// A workspace built through the built `c10r` for one language backend, with stub analyzers pinned
/// first on `PATH` and no inherited `$VIRTUAL_ENV`, so freshness depends only on what a test edits.
struct StatusWorkspace {
    dir: tempfile::TempDir,
    language: Language,
    path: std::ffi::OsString,
}

impl StatusWorkspace {
    /// Build `language`'s workspace: source files `a`, `b`, `c`, and a README that is not a source file.
    fn build(language: Language) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join(".stub-bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let (manifest, tool, manifest_text) = match language {
            // A manifest `cargo metadata` can read, so the build records the target inventory the
            // currency check requires of a Rust store.
            Language::Rust => (
                "Cargo.toml",
                "rust-analyzer",
                "[package]\nname = \"status-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                 [lib]\npath = \"src/a.rs\"\n\n[workspace]\n",
            ),
            Language::Python => ("pyproject.toml", "scip-python", "# fixture manifest\n"),
        };
        std::fs::write(dir.path().join(manifest), manifest_text).unwrap();
        support::write_indexing_stub(&bin_dir, tool, "1.85.0");
        if language == Language::Python {
            let venv_bin = dir.path().join(".venv/bin");
            std::fs::create_dir_all(&venv_bin).unwrap();
            support::write_indexing_stub(&venv_bin, "python", "Python 3.12.0");
            std::fs::create_dir_all(dir.path().join(".venv/lib/python3.12/site-packages/foo-1.0.dist-info")).unwrap();
        }
        let built_bin_dir = Path::new(env!("CARGO_BIN_EXE_c10r")).parent().unwrap().to_path_buf();
        let path = support::prepend_path(&[&built_bin_dir, &bin_dir]);
        let workspace = Self { dir, language, path };
        for name in ["a", "b", "c"] {
            workspace.write(name, "one");
        }
        std::fs::write(workspace.dir.path().join("README.md"), "# readme\n").unwrap();
        let build = workspace.run(&["build", "--language", workspace.language_flag()]);
        assert!(
            build.status.success(),
            "the build succeeds: {}",
            String::from_utf8_lossy(&build.stderr)
        );
        workspace
    }

    fn language_flag(&self) -> &'static str {
        match self.language {
            Language::Rust => "rust",
            Language::Python => "python",
        }
    }

    /// The workspace-relative path of source file `name`.
    fn file(&self, name: &str) -> String {
        match self.language {
            Language::Rust => format!("src/{name}.rs"),
            Language::Python => format!("{name}.py"),
        }
    }

    /// The text of source file `name` holding a definition distinguished by `marker`.
    fn text(&self, name: &str, marker: &str) -> String {
        match self.language {
            Language::Rust => format!("pub fn {name}_{marker}() {{}}\n"),
            Language::Python => format!("def {name}_{marker}():\n    pass\n"),
        }
    }

    /// Write source file `name` holding a definition distinguished by `marker`.
    fn write(&self, name: &str, marker: &str) {
        let path = self.dir.path().join(self.file(name));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, self.text(name, marker)).unwrap();
    }

    /// Make the stub analyzer run `script` (a shell script) while it analyzes, in every later build.
    fn edit_while_building(&self, script: &str) {
        std::fs::write(self.dir.path().join(".stub-bin/on_analyze"), script).unwrap();
    }

    /// A shell command that writes source file `name` with `marker`.
    fn shell_write(&self, name: &str, marker: &str) -> String {
        let path = self.dir.path().join(self.file(name));
        format!("printf '%s' '{}' > '{}'\n", self.text(name, marker), path.display())
    }

    /// A shell command that deletes source file `name`.
    fn shell_remove(&self, name: &str) -> String {
        format!("rm '{}'\n", self.dir.path().join(self.file(name)).display())
    }

    /// `--json build --force` against this workspace, parsed.
    fn rebuild(&self) -> serde_json::Value {
        let out = self.run(&[
            "--json",
            "build",
            "--language",
            self.language_flag(),
            "--force",
            "--yes",
        ]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn remove(&self, name: &str) {
        std::fs::remove_file(self.dir.path().join(self.file(name))).unwrap();
    }

    /// Run the built `c10r` against this workspace's index with `args`.
    fn run(&self, args: &[&str]) -> std::process::Output {
        std::process::Command::new(env!("CARGO_BIN_EXE_c10r"))
            .arg("--db")
            .arg(self.dir.path().join("index.db"))
            .args(args)
            .current_dir(self.dir.path())
            .env("PATH", &self.path)
            .env_remove("VIRTUAL_ENV")
            .output()
            .unwrap()
    }

    /// `status --json` with `args`, parsed.
    fn status(&self, args: &[&str]) -> serde_json::Value {
        let mut full = vec!["--json", "status"];
        full.extend_from_slice(args);
        let out = self.run(&full);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// The human `status` text with `args`.
    fn status_human(&self, args: &[&str]) -> String {
        let mut full = vec!["status"];
        full.extend_from_slice(args);
        let out = self.run(&full);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }
}

/// Replace the executable at `path` with one that never answers.
fn replace_with_hanging_stub(path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    // A standard PATH inside the stub so `sleep` resolves under the test's restricted PATH.
    std::fs::write(path, "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\nexec sleep 300\n").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

// _(Query freshness probes are bounded and their timeouts disclosed — Python)_ — a query against a
// Python index whose environment interpreter and `scip-python` both hang still answers, and discloses
// each unresponsive tool by name with what it means for the freshness label.
#[test]
fn a_query_discloses_a_hanging_interpreter_and_a_hanging_scip_python() {
    let workspace = StatusWorkspace::build(Language::Python);
    replace_with_hanging_stub(&workspace.dir.path().join(".venv/bin/python"));
    replace_with_hanging_stub(&workspace.dir.path().join(".stub-bin/scip-python"));

    let out = workspace.run(&["--json", "status"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "the query still answers: {stderr}");
    assert!(
        stderr.contains("Python interpreter did not answer"),
        "names the interpreter: {stderr}"
    );
    assert!(
        stderr.contains("treated the environment as missing") && stderr.contains("Run the interpreter by hand"),
        "states the effect and the next step for the interpreter: {stderr}"
    );
    assert!(
        stderr.contains("scip-python version check did not answer"),
        "names the version check: {stderr}"
    );
    assert!(
        stderr.contains("version recorded at build time"),
        "states the effect for the version check: {stderr}"
    );
}

// _(Unresolvable environment refuses with guidance — hanging interpreter)_ — a rebuild whose
// environment interpreter does not answer is refused naming the interpreter and the flag that points
// elsewhere, and the existing store is byte-identical afterwards.
#[test]
fn a_hanging_interpreter_refuses_the_build_and_leaves_the_store_untouched() {
    let workspace = StatusWorkspace::build(Language::Python);
    let db = workspace.dir.path().join("index.db");
    let before = std::fs::read(&db).unwrap();
    replace_with_hanging_stub(&workspace.dir.path().join(".venv/bin/python"));

    let out = workspace.run(&["build", "--language", "python", "--force", "--yes"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_ne!(out.status.code(), Some(0), "the build is refused: {stderr}");
    assert!(
        stderr.contains("bin/python") && stderr.contains("did not answer"),
        "names the interpreter and what it failed to do: {stderr}"
    );
    assert!(stderr.contains("--environment"), "names the flag: {stderr}");
    assert_eq!(std::fs::read(&db).unwrap(), before, "the store is byte-identical");
}

// _(Unavailable backend is a typed refusal, never a partial index — unresolvable environment)_ — a
// rebuild in a workspace where no environment resolves is refused naming all three ways to supply
// one, and the existing store is byte-identical afterwards.
#[test]
fn an_unresolvable_environment_refuses_the_build_and_leaves_the_store_untouched() {
    let workspace = StatusWorkspace::build(Language::Python);
    let db = workspace.dir.path().join("index.db");
    let before = std::fs::read(&db).unwrap();
    std::fs::remove_dir_all(workspace.dir.path().join(".venv")).unwrap();

    let out = workspace.run(&["build", "--language", "python", "--force", "--yes"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_ne!(out.status.code(), Some(0), "the build is refused: {stderr}");
    assert!(
        stderr.contains("no Python environment resolved"),
        "says what failed: {stderr}"
    );
    assert!(stderr.contains("--environment"), "names the flag: {stderr}");
    assert!(stderr.contains("$VIRTUAL_ENV"), "names the activation route: {stderr}");
    assert!(stderr.contains(".venv"), "names the directory route: {stderr}");
    assert_eq!(std::fs::read(&db).unwrap(), before, "the store is byte-identical");
}

/// The `(document_path, change)` pairs of a status report's file list.
fn listed_files(report: &serde_json::Value) -> Vec<(String, String)> {
    report["files"]
        .as_array()
        .unwrap_or_else(|| panic!("the report carries a file list: {report}"))
        .iter()
        .map(|f| {
            (
                f["document_path"].as_str().unwrap().to_string(),
                f["change"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// After `edit` runs, `status --detail files` names exactly `name` as `change` and reports stale
/// content, on every language backend.
fn assert_one_file_named(name: &str, change: &str, edit: impl Fn(&StatusWorkspace)) {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        edit(&workspace);
        let report = workspace.status(&["--detail", "files"]);
        assert_eq!(
            listed_files(&report),
            vec![(workspace.file(name), change.to_string())],
            "{language:?}: {report}"
        );
        assert_eq!(report["freshness"], "stale_content", "{language:?}: {report}");
    }
}

// _(Scenario: A changed file is named)_ — an edited source file is named as changed.
#[test]
fn status_names_an_edited_file_as_changed() {
    assert_one_file_named("b", "changed", |w| w.write("b", "two"));
}

// _(Scenario: An added file is named)_ — a new source file is named as added.
#[test]
fn status_names_a_new_file_as_added() {
    assert_one_file_named("d", "added", |w| w.write("d", "one"));
}

// _(Scenario: A removed file is named)_ — a deleted source file is named as removed.
#[test]
fn status_names_a_deleted_file_as_removed() {
    assert_one_file_named("c", "removed", |w| w.remove("c"));
}

/// The `(document_path, change)` pairs of a build answer's `changed_during_build`.
fn changed_during_build(answer: &serde_json::Value) -> Vec<(String, String)> {
    answer["changed_during_build"]
        .as_array()
        .unwrap_or_else(|| panic!("the build answer carries the list: {answer}"))
        .iter()
        .map(|f| {
            (
                f["document_path"].as_str().unwrap().to_string(),
                f["change"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// A build during which `edit` changes the workspace names exactly `name` as `change`, succeeds, and
/// leaves `status` reporting stale content, on every language backend.
fn assert_build_names_concurrent_edit(name: &str, change: &str, edit: impl Fn(&StatusWorkspace) -> String) {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        workspace.edit_while_building(&edit(&workspace));
        let answer = workspace.rebuild();
        assert_eq!(
            changed_during_build(&answer),
            vec![(workspace.file(name), change.to_string())],
            "{language:?}: {answer}"
        );
        let report = workspace.status(&[]);
        assert_eq!(report["freshness"], "stale_content", "{language:?}: {report}");

        let workspace = StatusWorkspace::build(language);
        workspace.edit_while_building(&edit(&workspace));
        let human = workspace.run(&["build", "--language", workspace.language_flag(), "--force", "--yes"]);
        assert!(human.status.success(), "{language:?}: the human build succeeds");
        let human = String::from_utf8(human.stdout).unwrap();
        assert!(
            human.contains(&format!("{change} during build: {}", workspace.file(name))),
            "{language:?}: {human}"
        );
    }
}

// _(Scenario: A file edited during the build is named)_ — an edit made while the analyzer runs is
// named as changed.
#[test]
fn build_names_a_file_edited_during_the_build_as_changed() {
    assert_build_names_concurrent_edit("b", "changed", |w| w.shell_write("b", "two"));
}

// _(Scenario: A file created during the build is named)_ — a file created while the analyzer runs is
// named as added.
#[test]
fn build_names_a_file_created_during_the_build_as_added() {
    assert_build_names_concurrent_edit("d", "added", |w| w.shell_write("d", "one"));
}

// _(Scenario: A file deleted during the build is named)_ — a file deleted while the analyzer runs is
// named as removed.
#[test]
fn build_names_a_file_deleted_during_the_build_as_removed() {
    assert_build_names_concurrent_edit("c", "removed", |w| w.shell_remove("c"));
}

// _(Scenario: An undisturbed build names no file)_ — a build during which nothing changes carries an
// empty list and prints no file line, and a build that finds the index already current carries one
// too.
#[test]
fn build_without_concurrent_edits_names_no_file() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        let answer = workspace.rebuild();
        assert_eq!(answer["rebuilt"], true, "{language:?}: {answer}");
        assert_eq!(answer["changed_during_build"], serde_json::json!([]), "{language:?}");
        let out = workspace.run(&["build", "--language", workspace.language_flag(), "--force", "--yes"]);
        let human = String::from_utf8(out.stdout).unwrap();
        assert!(!human.contains("during build"), "{language:?}: {human}");

        let out = workspace.run(&["--json", "build", "--language", workspace.language_flag()]);
        let current: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(current["rebuilt"], false, "{language:?}: {current}");
        assert_eq!(current["changed_during_build"], serde_json::json!([]), "{language:?}");
    }
}

// A source entry that cannot be read because its target is absent (a dangling symlink) is treated
// as absent: the build succeeds and names no file, rather than failing.
#[test]
fn build_skips_a_dangling_source_symlink() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        let link = workspace.dir.path().join(workspace.file("dangling"));
        std::os::unix::fs::symlink("missing", &link).unwrap();
        let answer = workspace.rebuild();
        assert_eq!(answer["rebuilt"], true, "{language:?}: {answer}");
        assert_eq!(answer["changed_during_build"], serde_json::json!([]), "{language:?}");
        let report = workspace.status(&["--detail", "files"]);
        assert_eq!(report["freshness"], "fresh", "{language:?}: {report}");
    }
}

// A source file that becomes unreadable while the build runs fails the build with an error naming the
// file; the index the build wrote before that check stays in the store.
#[test]
fn build_fails_naming_a_source_that_becomes_unreadable_during_the_build() {
    use std::os::unix::fs::PermissionsExt;

    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        let store = || silent_cartographer::graph::store::GraphStore::open(&workspace.dir.path().join("index.db"));
        let before = store().unwrap().read_metadata().unwrap().unwrap().content_hash;
        workspace.write("a", "two");

        let unreadable = workspace.dir.path().join(workspace.file("d"));
        let unreadable_path = unreadable.display();
        workspace.edit_while_building(&format!(
            "printf x > '{unreadable_path}'\nchmod 000 '{unreadable_path}'\n"
        ));
        let out = workspace.run(&["build", "--language", workspace.language_flag()]);
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o644)).unwrap();

        assert!(!out.status.success(), "{language:?}: the build fails");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(&workspace.file("d")),
            "{language:?}: the error names the file: {stderr}"
        );
        let store = store().unwrap();
        assert_ne!(
            store.read_metadata().unwrap().unwrap().content_hash,
            before,
            "{language:?}: the store holds the new build"
        );
        assert!(
            store.source_files().unwrap().contains(&(
                workspace.file("a"),
                silent_cartographer::graph::text_hash(&workspace.text("a", "two"))
            )),
            "{language:?}: the stored fingerprints are the new build's"
        );
    }
}

// Every stored value `status` reports comes from the one build it read: a build that commits while
// `status` probes the analyzer (a stub whose version probe adds a file and rebuilds under another
// workspace identity) changes none of the report's stored values.
#[test]
fn status_reports_one_build_when_another_commits_during_the_probe() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        let first = workspace.status(&["--discrepancies", "--all"]);
        let tool_dir = workspace.dir.path().join(".stub-bin");
        let rebuild = format!(
            "{}'{}' --db '{}' build --language {} --force --yes --workspace second >/dev/null 2>&1\n",
            workspace.shell_write("d", "one"),
            env!("CARGO_BIN_EXE_c10r"),
            workspace.dir.path().join("index.db").display(),
            workspace.language_flag(),
        );
        std::fs::write(tool_dir.join("on_version"), rebuild).unwrap();
        let report = workspace.status(&["--detail", "files", "--discrepancies", "--all"]);
        assert!(
            tool_dir.join("on_version.ran").exists(),
            "{language:?}: the probe ran the rebuild"
        );
        let second = workspace.status(&[]);
        assert_eq!(second["workspace"], "second", "{language:?}: the rebuild committed");

        assert_eq!(report["workspace"], first["workspace"], "{language:?}: {report}");
        assert_eq!(report["join_alignment"], first["join_alignment"], "{language:?}");
        assert_eq!(report["discrepancies"], first["discrepancies"], "{language:?}");
        assert_eq!(report["freshness"], "fresh", "{language:?}: {report}");
        assert_eq!(report["files"], serde_json::json!([]), "{language:?}: {report}");
    }
}

// _(Scenario: Counts appear without the file detail)_ — two edits and one creation are counted and
// no file is named without `--detail`.
#[test]
fn status_counts_differences_without_naming_files() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        workspace.write("a", "two");
        workspace.write("b", "two");
        workspace.write("d", "one");
        let report = workspace.status(&[]);
        assert_eq!(
            report["changed_files"],
            serde_json::json!({ "changed": 2, "added": 1, "removed": 0 }),
            "{language:?}: {report}"
        );
        assert!(
            report.get("files").is_none(),
            "{language:?}: no file is named: {report}"
        );
    }
}

// _(Scenario: A bare detail flag names the files)_ — `--detail` alone reports what `--detail files`
// does.
#[test]
fn a_bare_detail_flag_means_the_file_detail() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        workspace.write("a", "two");
        let bare = workspace.status(&["--detail"]);
        assert_eq!(bare, workspace.status(&["--detail", "files"]), "{language:?}");
        assert_eq!(listed_files(&bare).len(), 1, "{language:?}: {bare}");
    }
}

// _(Scenario: A fresh index names no file; A fresh index names no reason)_ — an unchanged workspace
// lists no file, carries no counts, and names no staleness reason in either rendering.
#[test]
fn a_fresh_index_names_no_file_and_no_reason() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        let report = workspace.status(&["--detail", "files"]);
        assert!(listed_files(&report).is_empty(), "{language:?}: {report}");
        assert!(report.get("changed_files").is_none(), "{language:?}: {report}");
        assert_eq!(report["freshness"], "fresh", "{language:?}: {report}");
        assert_eq!(report["stale_reasons"], serde_json::json!([]), "{language:?}: {report}");
        let human = workspace.status_human(&["--detail", "files"]);
        assert!(!human.contains("stale reasons"), "{language:?}: {human}");
    }
}

// _(Scenario: A file that is not a source file is not named)_ — an edited README is neither named nor
// a reason to read the index stale.
#[test]
fn an_edited_readme_is_not_named_and_the_index_stays_fresh() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        std::fs::write(workspace.dir.path().join("README.md"), "# edited\n").unwrap();
        let report = workspace.status(&["--detail", "files"]);
        assert!(listed_files(&report).is_empty(), "{language:?}: {report}");
        assert_eq!(report["freshness"], "fresh", "{language:?}: {report}");
    }
}

// _(Scenario: The human rendering names the files)_ — the human report names an edited file as
// changed and a deleted one as removed.
#[test]
fn the_human_status_report_names_changed_and_removed_files() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        workspace.write("a", "two");
        workspace.remove("c");
        let human = workspace.status_human(&["--detail", "files"]);
        assert!(
            human.contains(&format!("changed: {}", workspace.file("a"))),
            "{language:?}: {human}"
        );
        assert!(
            human.contains(&format!("removed: {}", workspace.file("c"))),
            "{language:?}: {human}"
        );
    }
}

// _(Scenario: Counts appear without the file detail)_ — the human report prints the count line when
// content differs.
#[test]
fn the_human_status_report_prints_the_changed_files_count_line() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        workspace.write("a", "two");
        workspace.write("d", "one");
        let human = workspace.status_human(&[]);
        let counts = human
            .lines()
            .find(|l| l.starts_with("changed files"))
            .unwrap_or_else(|| panic!("{language:?}: the report has a changed-files count line: {human}"));
        for count in ["1 changed", "1 added", "0 removed"] {
            assert!(counts.contains(count), "{language:?}: {count} in {counts}");
        }
    }
}

// _(Scenario: The file list is bounded and resumable; A token is refused after further edits)_ — a
// list longer than the limit truncates and discloses, its cursor returns the rest, and the cursor is
// refused once another source file changes.
#[test]
fn a_long_file_list_is_paged_and_its_cursor_is_refused_after_further_edits() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        for name in ["a", "b", "c"] {
            workspace.write(name, "two");
        }
        let first = workspace.status(&["--detail", "files", "--limit", "2"]);
        assert_eq!(listed_files(&first).len(), 2, "{language:?}: {first}");
        assert_eq!(first["page"]["truncated"], true, "{language:?}: {first}");
        assert_eq!(first["page"]["total"], 3, "{language:?}: {first}");
        let cursor = first["page"]["cursor"]
            .as_str()
            .expect("a truncated page carries a cursor");

        let second = workspace.status(&["--detail", "files", "--limit", "2", "--cursor", cursor]);
        assert_eq!(
            listed_files(&second),
            vec![(workspace.file("c"), "changed".to_string())],
            "{language:?}: {second}"
        );
        assert_eq!(second["page"]["truncated"], false, "{language:?}: {second}");

        let human = workspace.status_human(&["--detail", "files", "--limit", "2"]);
        assert!(human.contains("(truncated)"), "{language:?}: {human}");
        assert!(human.contains("--cursor"), "{language:?}: {human}");

        workspace.write("d", "one");
        let refused = workspace.run(&[
            "--json", "status", "--detail", "files", "--limit", "2", "--cursor", cursor,
        ]);
        assert_eq!(
            refused.status.code(),
            Some(2),
            "{language:?}: a stale token is a usage error"
        );
    }
}

// _(Scenario: A token is refused after further edits)_ — editing the content of a file that is
// already listed adds and removes no file, yet the cursor is still refused.
#[test]
fn a_file_list_cursor_is_refused_after_a_content_only_edit() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        for name in ["a", "b", "c"] {
            workspace.write(name, "two");
        }
        let first = workspace.status(&["--detail", "files", "--limit", "2"]);
        let cursor = first["page"]["cursor"]
            .as_str()
            .expect("a truncated page carries a cursor");

        workspace.write("a", "three");
        let refused = workspace.run(&[
            "--json", "status", "--detail", "files", "--limit", "2", "--cursor", cursor,
        ]);
        assert_eq!(
            refused.status.code(),
            Some(2),
            "{language:?}: the token is a usage error after a content-only edit"
        );
    }
}

// _(Scenario: Content and analyzer both changed)_ — an edit plus a different analyzer version names
// both reasons, in JSON and in the human report, and the single freshness value is the first.
#[test]
fn status_names_content_and_analyzer_reasons_when_both_changed() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        workspace.write("a", "two");
        let tool = match language {
            Language::Rust => "rust-analyzer",
            Language::Python => "scip-python",
        };
        support::write_indexing_stub(&workspace.dir.path().join(".stub-bin"), tool, "9.9.9");
        let report = workspace.status(&[]);
        assert_eq!(
            report["stale_reasons"],
            serde_json::json!(["stale_content", "stale_version"]),
            "{language:?}: {report}"
        );
        assert_eq!(report["freshness"], "stale_content", "{language:?}: {report}");
        let human = workspace.status_human(&[]);
        assert!(
            human.contains("stale reasons: stale_content, stale_version"),
            "{language:?}: {human}"
        );
    }
}

// _(Scenario: Only the environment changed)_ — a drifted interpreter environment alone names only the
// environment reason. The Rust backend declares no environment, so only Python can drift.
#[test]
fn status_names_only_the_environment_when_only_it_changed() {
    let workspace = StatusWorkspace::build(Language::Python);
    std::fs::create_dir(
        workspace
            .dir
            .path()
            .join(".venv/lib/python3.12/site-packages/bar-2.0.dist-info"),
    )
    .unwrap();
    let report = workspace.status(&[]);
    assert_eq!(
        report["stale_reasons"],
        serde_json::json!(["stale_environment"]),
        "{report}"
    );
    let human = workspace.status_human(&[]);
    assert!(human.contains("stale reasons: stale_environment"), "{human}");
}

// _(A stale label claims no cause the system did not observe)_ — an environment that no longer
// resolves is indistinguishable from one that changed, so the label names both possibilities rather
// than asserting a change; the machine value is unchanged.
#[test]
fn an_unresolvable_environment_does_not_render_as_a_changed_one() {
    let workspace = StatusWorkspace::build(Language::Python);
    std::fs::remove_dir_all(workspace.dir.path().join(".venv")).unwrap();

    let machine = workspace.run(&["--json", "get", "a_one"]);
    let answer: serde_json::Value = serde_json::from_slice(&machine.stdout).unwrap();
    assert_eq!(answer["freshness"], "stale_environment", "{answer}");

    let human = workspace.run(&["--color", "never", "get", "a_one"]);
    let header = String::from_utf8(human.stdout).unwrap();
    let header = header.lines().next().expect("the answer has a header line");
    assert!(header.contains("stale"), "{header}");
    assert!(
        header.contains("could not be checked"),
        "the label names the unobserved possibility: {header}"
    );
    let label = header
        .split_once("stale (")
        .map(|(_, rest)| rest)
        .expect("the header carries a stale label");
    assert!(
        !label.starts_with("environment changed)"),
        "the label is not the bare changed-environment claim: {header}"
    );
}

/// The executables a build is pointed at when only scip-python is of interest: `path` for scip-python
/// and a path that is never present for ty-scip, so the result does not depend on what the host has
/// installed.
fn scip_python_at(path: &str) -> PythonExecutables<'_> {
    PythonExecutables {
        ty_scip: "/nonexistent/ty-scip",
        scip_python: path,
    }
}

/// A Python workspace with a fake environment and a directory for stub indexers. Each stub the test
/// installs is found through the injected executables, so the build never reaches a real indexer.
struct PythonWorkspace {
    dir: tempfile::TempDir,
    venv: std::path::PathBuf,
}

impl PythonWorkspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        write_manifest(dir.path(), "pyproject.toml");
        std::fs::write(dir.path().join("app.py"), "x = 1\n").unwrap();
        let venv = write_fake_venv(dir.path());
        std::fs::create_dir(dir.path().join(".stub-bin")).unwrap();
        Self { dir, venv }
    }

    fn db(&self) -> std::path::PathBuf {
        self.dir.path().join("index.db")
    }

    fn stub_bin(&self) -> std::path::PathBuf {
        self.dir.path().join(".stub-bin")
    }

    fn tool(&self, indexer: PythonIndexer) -> String {
        self.stub_bin().join(indexer.executable()).to_str().unwrap().to_string()
    }

    /// Install a stub for `indexer` that answers `--version` and writes an empty SCIP index.
    fn install(&self, indexer: PythonIndexer, version: &str) {
        support::write_indexing_stub(&self.stub_bin(), indexer.executable(), version);
    }

    fn uninstall(&self, indexer: PythonIndexer) {
        std::fs::remove_file(self.tool(indexer)).unwrap();
    }

    fn build(&self, python_indexer: Option<PythonIndexer>) -> anyhow::Result<BuildOutcome> {
        run_build(
            &self.db(),
            Some("op-ws"),
            self.dir.path(),
            "rust-analyzer",
            &PythonExecutables {
                ty_scip: &self.tool(PythonIndexer::TyScip),
                scip_python: &self.tool(PythonIndexer::ScipPython),
            },
            python_indexer,
            Some(self.venv.as_path()),
            Some(Language::Python),
            ForcedBuild::No,
            &Default::default(),
            &|_| false,
            &silent_cartographer::graph::store::free_bytes,
        )
    }

    /// The machine `status` report from the built `c10r`, which finds the stub indexers by their fixed
    /// names on `PATH`, with no inherited `$VIRTUAL_ENV` so freshness depends only on the stubs.
    fn status(&self) -> serde_json::Value {
        let built_bin_dir = Path::new(env!("CARGO_BIN_EXE_c10r")).parent().unwrap().to_path_buf();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_c10r"))
            .arg("--db")
            .arg(self.db())
            .args(["--json", "status"])
            .current_dir(self.dir.path())
            .env("PATH", support::prepend_path(&[&built_bin_dir, &self.stub_bin()]))
            .env_remove("VIRTUAL_ENV")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// The analyzer name the store records, or `None` when no store was persisted.
    fn recorded_analyzer(&self) -> Option<String> {
        let store = GraphStore::open(&self.db()).ok()?;
        Some(store.read_metadata().unwrap().unwrap().provenance.analyzer_name)
    }
}

// _(Scenario: An explicit selection names the indexer)_
#[test]
fn an_explicit_python_indexer_builds_the_store() {
    let ws = PythonWorkspace::new();
    ws.install(PythonIndexer::TyScip, "0.1.0");
    ws.install(PythonIndexer::ScipPython, "0.6.0");

    ws.build(Some(PythonIndexer::TyScip)).unwrap();

    assert_eq!(ws.recorded_analyzer().as_deref(), Some("ty-scip"));
}

// _(Scenario: An explicit selection names the indexer — through the binary)_ — the `--python-indexer`
// flag reaches the build: with both stub indexers on `PATH`, the built `c10r` records ty-scip.
#[test]
fn the_python_indexer_flag_selects_the_indexer_through_the_binary() {
    let ws = PythonWorkspace::new();
    ws.install(PythonIndexer::TyScip, "0.1.0");
    ws.install(PythonIndexer::ScipPython, "0.6.0");

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_c10r"))
        .arg("--db")
        .arg(ws.db())
        .args([
            "build",
            "--language",
            "python",
            "--python-indexer",
            "ty-scip",
            "--environment",
        ])
        .arg(&ws.venv)
        .arg(ws.dir.path())
        .current_dir(ws.dir.path())
        .env("PATH", support::prepend_path(&[&ws.stub_bin()]))
        .env_remove("VIRTUAL_ENV")
        .output()
        .unwrap();

    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(ws.recorded_analyzer().as_deref(), Some("ty-scip"));
}

// _(Scenario: A new store defaults to scip-python)_
#[test]
fn a_new_python_store_defaults_to_scip_python() {
    let ws = PythonWorkspace::new();
    ws.install(PythonIndexer::TyScip, "0.1.0");
    ws.install(PythonIndexer::ScipPython, "0.6.0");

    ws.build(None).unwrap();

    assert_eq!(ws.recorded_analyzer().as_deref(), Some("scip-python"));
}

// _(Scenario: The default indexer absent refuses instead of using ty-scip)_
#[test]
fn an_absent_default_indexer_refuses_instead_of_using_ty_scip() {
    let ws = PythonWorkspace::new();
    ws.install(PythonIndexer::TyScip, "0.1.0");

    let err = ws.build(None).expect_err("scip-python is absent");

    let message = format!("{err:#}");
    assert!(
        message.contains("scip-python") && message.contains("npm install"),
        "the refusal names the indexer and how to install it: {message}"
    );
    assert_eq!(classify(&err), ExitCode::IndexerSetup);
    assert_eq!(ws.recorded_analyzer(), None, "no store is persisted");
}

// _(Scenario: An unresponsive selected indexer refuses instead of falling back)_
#[test]
fn an_unresponsive_selected_indexer_refuses_instead_of_falling_back() {
    let ws = PythonWorkspace::new();
    ws.install(PythonIndexer::TyScip, "0.1.0");
    support::write_hanging_stub(&ws.stub_bin(), "scip-python");

    let err = ws.build(None).expect_err("scip-python does not answer");

    let message = format!("{err:#}");
    assert!(
        message.contains("scip-python") && message.contains("did not answer"),
        "the refusal names the indexer as unresponsive: {message}"
    );
    assert_eq!(classify(&err), ExitCode::IndexerSetup);
    assert_eq!(ws.recorded_analyzer(), None, "no store is persisted");
}

// _(Scenario: The option on a non-Python workspace is a usage error)_
#[test]
fn the_python_indexer_option_on_a_rust_workspace_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), "Cargo.toml");
    let db = dir.path().join("index.db");

    let err = run_build(
        &db,
        Some("op-ws"),
        dir.path(),
        "rust-analyzer",
        &scip_python_at("scip-python"),
        Some(PythonIndexer::TyScip),
        None,
        None,
        ForcedBuild::No,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the option does not apply to a Rust workspace");

    assert_eq!(classify(&err), ExitCode::Usage);
    assert!(!db.exists(), "no store is persisted");
}

// _(Scenario: A store keeps the indexer it was built with)_
#[test]
fn a_ty_scip_store_with_changed_sources_rebuilds_with_ty_scip() {
    let ws = PythonWorkspace::new();
    ws.install(PythonIndexer::TyScip, "0.1.0");
    ws.install(PythonIndexer::ScipPython, "0.6.0");
    ws.build(Some(PythonIndexer::TyScip)).unwrap();
    std::fs::write(ws.dir.path().join("app.py"), "x = 2\n").unwrap();

    let outcome = ws.build(None).unwrap();

    assert!(outcome.rebuilt, "the changed source is analyzed");
    assert_eq!(ws.recorded_analyzer().as_deref(), Some("ty-scip"));
}

// _(Scenario: An explicit selection switches the store's indexer)_
#[test]
fn an_explicit_selection_switches_a_ty_scip_store_to_scip_python() {
    let ws = PythonWorkspace::new();
    // Both stubs report the same version, so only the indexer's name can make the store stale.
    ws.install(PythonIndexer::TyScip, "1.0.0");
    ws.install(PythonIndexer::ScipPython, "1.0.0");
    ws.build(Some(PythonIndexer::TyScip)).unwrap();

    let switched = ws.build(Some(PythonIndexer::ScipPython)).unwrap();
    assert!(
        switched.rebuilt,
        "the unchanged sources are analyzed by the other indexer"
    );
    assert_eq!(ws.recorded_analyzer().as_deref(), Some("scip-python"));

    let following = ws.build(None).unwrap();
    assert!(
        !following.rebuilt,
        "the store is current under the indexer it now records"
    );
}

// _(Scenario: The recorded indexer absent refuses instead of using the other)_
#[test]
fn an_absent_recorded_indexer_refuses_and_leaves_the_store_untouched() {
    let ws = PythonWorkspace::new();
    ws.install(PythonIndexer::TyScip, "0.1.0");
    ws.install(PythonIndexer::ScipPython, "0.6.0");
    ws.build(Some(PythonIndexer::TyScip)).unwrap();
    let before = std::fs::read(ws.db()).unwrap();
    ws.uninstall(PythonIndexer::TyScip);

    let err = ws.build(None).expect_err("ty-scip is absent");

    let message = format!("{err:#}");
    assert!(
        message.contains("ty-scip") && message.contains("uv tool install"),
        "the refusal names the recorded indexer and how to install it: {message}"
    );
    assert_eq!(classify(&err), ExitCode::IndexerSetup);
    assert_eq!(std::fs::read(ws.db()).unwrap(), before, "the store is byte-identical");
}

// _(Scenario: An unchanged index stays current and fresh — build half)_ — a build without the option
// reports a store current under whichever indexer built it.
#[test]
fn an_unchanged_store_reads_current_on_rebuild_for_each_indexer() {
    for indexer in [PythonIndexer::TyScip, PythonIndexer::ScipPython] {
        let ws = PythonWorkspace::new();
        ws.install(indexer, "1.2.3");
        ws.build(Some(indexer)).unwrap();

        let outcome = ws.build(None).unwrap();

        assert!(!outcome.rebuilt, "{} store reads current", indexer.analyzer_name());
    }
}

// _(Scenario: An unchanged index stays current and fresh — status half)_ — `status` judges a store
// against the live version of the indexer that built it.
#[test]
fn an_unchanged_store_reads_fresh_in_status_for_each_indexer() {
    for indexer in [PythonIndexer::TyScip, PythonIndexer::ScipPython] {
        let ws = PythonWorkspace::new();
        ws.install(indexer, "1.2.3");
        ws.build(Some(indexer)).unwrap();

        let status = ws.status();

        assert_eq!(
            status["freshness"],
            "fresh",
            "{} store reads fresh: {status}",
            indexer.analyzer_name()
        );
    }
}

// _(Scenario: A changed version of the recorded indexer makes the index stale)_
#[test]
fn a_ty_scip_store_reads_stale_in_status_when_ty_scip_reports_another_version() {
    let ws = PythonWorkspace::new();
    ws.install(PythonIndexer::TyScip, "0.1.0");
    ws.build(Some(PythonIndexer::TyScip)).unwrap();
    ws.install(PythonIndexer::TyScip, "0.2.0");

    let status = ws.status();

    assert_eq!(status["freshness"], "stale_version", "{status}");
}

/// A workspace whose ty-scip stub refuses to index, naming `rejected` as the file it cannot give a
/// module name, over a source file at `rejected` holding `text`.
fn ty_scip_refusing_workspace(rejected: &str, text: &str) -> PythonWorkspace {
    let ws = PythonWorkspace::new();
    let file = ws.dir.path().join(rejected);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    support::write_refusing_stub(
        &ws.stub_bin(),
        "ty-scip",
        "0.1.0",
        &format!("project file has no importable module name: {rejected}"),
    );
    ws
}

// _(Scenario: A file carrying inline script metadata is refused with the script remedy)_
#[test]
fn a_pep_723_script_is_refused_with_the_script_remedy() {
    let ws = ty_scip_refusing_workspace(
        "scripts/convert.py",
        "# /// script\n# requires-python = \">=3.12\"\n# ///\nprint(1)\n",
    );

    let err = ws
        .build(Some(PythonIndexer::TyScip))
        .expect_err("ty-scip refuses the script");

    let message = format!("{err:#}");
    assert!(
        message.contains("scripts/convert.py") && message.contains("exclude-scripts"),
        "the refusal names the file and the script remedy: {message}"
    );
    assert_eq!(ws.recorded_analyzer(), None, "no store is persisted");
}

// _(Scenario: A file whose path is not an importable name is refused with the exclude remedy)_
#[test]
fn a_non_importable_path_is_refused_with_the_exclude_remedy() {
    let ws = ty_scip_refusing_workspace("test-examples/case.py", "x = 1\n");

    let err = ws
        .build(Some(PythonIndexer::TyScip))
        .expect_err("ty-scip refuses the path");

    let message = format!("{err:#}");
    assert!(
        message.contains("test-examples/case.py") && message.contains("`exclude`"),
        "the refusal names the file and the exclude remedy: {message}"
    );
    assert_eq!(ws.recorded_analyzer(), None, "no store is persisted");
}

// _(Scenario: A refused build leaves the existing store untouched)_
#[test]
fn a_refused_ty_scip_build_leaves_the_existing_store_untouched() {
    let ws = PythonWorkspace::new();
    ws.install(PythonIndexer::TyScip, "0.1.0");
    ws.build(Some(PythonIndexer::TyScip)).unwrap();
    let before = std::fs::read(ws.db()).unwrap();
    std::fs::create_dir(ws.dir.path().join("test-examples")).unwrap();
    std::fs::write(ws.dir.path().join("test-examples/case.py"), "x = 1\n").unwrap();
    support::write_refusing_stub(
        &ws.stub_bin(),
        "ty-scip",
        "0.1.0",
        "project file has no importable module name: test-examples/case.py",
    );

    ws.build(None).expect_err("ty-scip refuses the new file");

    assert_eq!(std::fs::read(ws.db()).unwrap(), before, "the store is byte-identical");
}

// _(Package whose units cannot be listed has no markers)_ — a build whose `cargo metadata` never
// answers still succeeds, and both answers name the package whose units could not be determined and
// why: the machine answer in `undetermined_units.packages`, the human answer as a warning line.
// Driven through the built binary with a hanging `cargo` first on `PATH`; each build waits out the
// probe's full deadline.
#[test]
fn a_build_whose_target_list_times_out_names_the_package_in_both_answers() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = support::rust_fixture_root();
    std::fs::copy(fixture.join("Cargo.toml"), dir.path().join("Cargo.toml")).unwrap();
    for rel in support::RUST_FIXTURE_FILES {
        let to = dir.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(fixture.join(rel), to).unwrap();
    }
    // The analyzer answers with the committed index, whose in-workspace symbols belong to `libbin`.
    let bin_dir = dir.path().join(".stub-bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let analyzer = bin_dir.join("rust-analyzer");
    std::fs::write(
        &analyzer,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo \"1.85.0\"\n  exit 0\nfi\n\
             cp '{}' \"$4\"\n",
            fixture.join("index.scip").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&analyzer, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    support::write_hanging_stub(&bin_dir, "cargo");
    let path = support::prepend_path(&[&bin_dir]);

    let run = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_c10r"))
            .arg("--db")
            .arg(dir.path().join("index.db"))
            .args(args)
            .current_dir(dir.path())
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "the build succeeds: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };

    let json: serde_json::Value = serde_json::from_str(&run(&["--json", "build", "--language", "rust"])).unwrap();
    assert_eq!(json["rebuilt"], serde_json::Value::Bool(true), "{json}");
    assert_eq!(
        json["undetermined_units"]["packages"],
        serde_json::json!([{"package": "libbin", "reason": "metadata_timeout"}]),
        "{json}"
    );

    let human = run(&["build", "--language", "rust"]);
    assert!(
        human.contains("warning: could not determine the Cargo targets of package libbin"),
        "the human answer carries the warning: {human}"
    );
}

// Forced builds replace the store whole, ask before they do, and clean up after stopped builds.

/// A Rust workspace holding the fixture source, with a stub analyzer that indexes it to an empty index.
fn forced_build_workspace() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), "Cargo.toml");
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join(support::DOC), support::SOURCE).unwrap();
    let stub = write_indexing_stub(dir.path(), "rust-analyzer", &support::provenance().analyzer_version);
    (dir, stub)
}

/// Write a store holding the fixture index's rows for the workspace at `dir`.
fn seed_store(dir: &Path, db: &Path) {
    build_from_index(db, "op-ws", dir, &fixture_index_with_targets(dir), &sources()).unwrap();
}

/// A Rust build of `root` into `db` with the stub `analyzer`.
fn rust_build(
    db: &Path,
    root: &Path,
    analyzer: &str,
    force: bool,
    yes: bool,
    confirm: &dyn Fn(&str) -> bool,
    free_bytes: &dyn Fn(&Path) -> std::io::Result<u64>,
) -> anyhow::Result<BuildOutcome> {
    run_build(
        db,
        Some("op-ws"),
        root,
        analyzer,
        &scip_python_at("scip-python"),
        None,
        None,
        Some(Language::Rust),
        match (force, yes) {
            (false, _) => ForcedBuild::No,
            (true, false) => ForcedBuild::AskFirst,
            (true, true) => ForcedBuild::Confirmed,
        },
        &Default::default(),
        confirm,
        free_bytes,
    )
}

/// A Rust build with the real free-space reader, never asking.
fn plain_build(db: &Path, root: &Path, analyzer: &str, force: bool) -> anyhow::Result<BuildOutcome> {
    rust_build(
        db,
        root,
        analyzer,
        force,
        force,
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
}

/// The row count of every ordinary table in the store at `db`, by table name.
fn table_row_counts(db: &Path) -> std::collections::BTreeMap<String, i64> {
    let conn = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let names: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
             AND sql NOT LIKE 'CREATE VIRTUAL%'",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    names
        .into_iter()
        .map(|name| {
            let count = conn
                .query_row(&format!("SELECT count(*) FROM \"{name}\""), [], |row| row.get(0))
                .unwrap();
            (name, count)
        })
        .collect()
}

/// The names in `dir` that look like temporary stores.
fn temporary_stores_in(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".c10r-tmp-"))
        .collect()
}

/// A process id that has exited.
fn exited_process_id() -> u32 {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    child.wait().unwrap();
    child.id()
}

/// Place a recognized store at `<db>.c10r-tmp-<pid>`.
fn place_temporary_store(db: &Path, pid: u32) -> std::path::PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(format!(".c10r-tmp-{pid}"));
    let path = std::path::PathBuf::from(name);
    drop(GraphStore::open_or_replace(&path).unwrap());
    path
}

// _(Scenario: A forced build over a current store starts from empty)_ — the seeded store holds rows the
// stub's empty index does not derive, so rows that survive would show in the counts.
#[test]
fn a_forced_build_over_a_current_store_starts_from_empty() {
    let (dir, stub) = forced_build_workspace();
    let db = dir.path().join("index.db");
    seed_store(dir.path(), &db);
    let seeded = table_row_counts(&db);

    let (fresh_dir, fresh_stub) = forced_build_workspace();
    let fresh_db = fresh_dir.path().join("index.db");
    let fresh = plain_build(&fresh_db, fresh_dir.path(), fresh_stub.to_str().unwrap(), false).unwrap();
    assert!(fresh.replaced_store.is_none());

    let outcome = plain_build(&db, dir.path(), stub.to_str().unwrap(), true).unwrap();

    assert!(outcome.rebuilt, "the workspace was analyzed");
    assert_eq!(outcome.replaced_store.as_deref(), Some(db.as_path()));
    let rebuilt = table_row_counts(&db);
    assert_ne!(rebuilt, seeded, "the seeded rows did not survive");
    assert_eq!(
        rebuilt,
        table_row_counts(&fresh_db),
        "the rows are those of a build from empty"
    );
}

// _(Scenario: A forced build over a current store starts from empty — Python)_
#[test]
fn a_forced_python_build_over_a_current_store_starts_from_empty() {
    let ws = PythonWorkspace::new();
    ws.install(PythonIndexer::ScipPython, "0.6.0");
    ws.build(None).unwrap();
    let fresh = PythonWorkspace::new();
    fresh.install(PythonIndexer::ScipPython, "0.6.0");
    fresh.build(None).unwrap();

    let outcome = run_build(
        &ws.db(),
        Some("op-ws"),
        ws.dir.path(),
        "rust-analyzer",
        &PythonExecutables {
            ty_scip: &ws.tool(PythonIndexer::TyScip),
            scip_python: &ws.tool(PythonIndexer::ScipPython),
        },
        None,
        Some(ws.venv.as_path()),
        Some(Language::Python),
        ForcedBuild::Confirmed,
        &Default::default(),
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .unwrap();

    assert!(outcome.rebuilt, "the workspace was analyzed");
    assert_eq!(outcome.replaced_store.as_deref(), Some(ws.db().as_path()));
    assert_eq!(table_row_counts(&ws.db()), table_row_counts(&fresh.db()));
}

// _(Scenario: A forced build replaces a store whose tables differ)_
#[test]
fn a_forced_build_replaces_a_store_whose_tables_differ() {
    let (dir, stub) = forced_build_workspace();
    let db = dir.path().join("index.db");
    seed_store(dir.path(), &db);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("ALTER TABLE index_metadata DROP COLUMN syntax_only_count", [])
        .unwrap();
    drop(conn);

    plain_build(&db, dir.path(), stub.to_str().unwrap(), true).unwrap();

    let conn = rusqlite::Connection::open(&db).unwrap();
    let has_column: bool = conn
        .query_row(
            "SELECT count(*) > 0 FROM pragma_table_info('index_metadata') WHERE name = 'syntax_only_count'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(has_column, "the replacement store has the column the binary writes");
}

// _(Scenario: A forced build with no store creates one)_
#[test]
fn a_forced_build_with_no_store_creates_one() {
    let (dir, stub) = forced_build_workspace();
    let db = dir.path().join("index.db");

    let outcome = plain_build(&db, dir.path(), stub.to_str().unwrap(), true).unwrap();

    assert!(outcome.rebuilt);
    assert!(outcome.replaced_store.is_none(), "there was no store to replace");
    GraphStore::open(&db).expect("the store exists");
}

// _(Scenario: A failed forced build keeps the existing store)_
#[test]
fn a_failed_forced_build_keeps_the_existing_store() {
    let (dir, _) = forced_build_workspace();
    let db = dir.path().join("index.db");
    seed_store(dir.path(), &db);
    let failing = write_version_only_stub(dir.path(), "failing-analyzer", &support::provenance().analyzer_version);
    let before = std::fs::read(&db).unwrap();

    let err = plain_build(&db, dir.path(), failing.to_str().unwrap(), true).expect_err("the analyzer exits non-zero");

    assert!(err.to_string().contains("could not index the workspace"), "{err}");
    assert_eq!(std::fs::read(&db).unwrap(), before, "the store is byte-identical");
    let store = GraphStore::open(&db).unwrap();
    assert!(
        store.read_metadata().unwrap().is_some(),
        "the old store still answers a query"
    );
    assert!(temporary_stores_in(dir.path()).is_empty(), "no temporary store remains");
}

// _(Scenario: A forced build without room for a second store fails first)_ — the analyzer is absent,
// so reaching analyzer resolution would fail with a different error.
#[test]
fn a_forced_build_without_room_fails_before_analysis() {
    let (dir, _) = forced_build_workspace();
    let db = dir.path().join("index.db");
    seed_store(dir.path(), &db);
    let before = std::fs::read(&db).unwrap();
    let needed = before.len() as u64 + (before.len() as u64).div_ceil(10);

    let err = rust_build(
        &db,
        dir.path(),
        "/nonexistent/rust-analyzer",
        true,
        true,
        &|_| false,
        &|_| Ok(10),
    )
    .expect_err("there is no room");

    let message = err.to_string();
    assert_eq!(classify(&err), ExitCode::General, "{message}");
    assert!(message.contains(&format!("needs {needed} bytes")), "{message}");
    assert!(message.contains("10 bytes free"), "{message}");
    assert!(message.contains(db.to_str().unwrap()), "{message}");
    assert_eq!(std::fs::read(&db).unwrap(), before, "the store is byte-identical");
}

// _(Scenario: A forced build without room for a second store fails first)_ — the free space measured
// is that of the directory holding the store, where the second store is written.
#[test]
fn a_forced_build_measures_the_free_space_beside_the_store() {
    let (dir, _) = forced_build_workspace();
    let store_dir = dir.path().join("stores");
    std::fs::create_dir(&store_dir).unwrap();
    let db = store_dir.join("index.db");
    seed_store(dir.path(), &db);
    let measured = std::cell::RefCell::new(Vec::new());

    rust_build(
        &db,
        dir.path(),
        "/nonexistent/rust-analyzer",
        true,
        true,
        &|_| false,
        &|path| {
            measured.borrow_mut().push(path.to_path_buf());
            Ok(10)
        },
    )
    .expect_err("there is no room");

    assert_eq!(measured.into_inner(), vec![store_dir]);
}

// A store named by a bare file name sits in the current directory, which is where the free space is measured.
#[test]
fn a_forced_build_over_a_store_named_by_a_bare_file_name_succeeds() {
    let (dir, stub) = forced_build_workspace();
    seed_store(dir.path(), &dir.path().join("index.db"));

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_c10r"))
        .current_dir(dir.path())
        .args(["--db", "index.db", "--workspace", "op-ws", "build", "."])
        .arg("--rust-analyzer")
        .arg(&stub)
        .args(["--language", "rust", "--force", "--yes"])
        .output()
        .unwrap();

    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

// _(Scenario: A forced build through a symbolic link keeps the link)_
#[test]
fn a_forced_build_through_a_symbolic_link_keeps_the_link() {
    let (dir, stub) = forced_build_workspace();
    let target = dir.path().join("elsewhere.db");
    seed_store(dir.path(), &target);
    let seeded = table_row_counts(&target);
    let link = dir.path().join("index.db");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let outcome = plain_build(&link, dir.path(), stub.to_str().unwrap(), true).unwrap();

    assert_eq!(
        std::fs::read_link(&link).unwrap(),
        target,
        "the link still names its target"
    );
    assert_ne!(table_row_counts(&target), seeded, "the target holds the new store");
    assert_eq!(outcome.replaced_store.as_deref(), Some(target.as_path()));
    let human = silent_cartographer::commands::build_outcome_line(&outcome);
    assert!(
        human.contains(target.to_str().unwrap()),
        "the human answer names the replaced store: {human}"
    );
}

// A link whose target does not exist: the store is created at the target and the link stays.
#[test]
fn a_forced_build_through_a_dangling_symbolic_link_creates_the_target() {
    let (dir, stub) = forced_build_workspace();
    let target = dir.path().join("elsewhere.db");
    let link = dir.path().join("index.db");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let outcome = plain_build(&link, dir.path(), stub.to_str().unwrap(), true).unwrap();

    assert_eq!(std::fs::read_link(&link).unwrap(), target);
    GraphStore::open(&target).expect("the target holds a store");
    assert!(outcome.replaced_store.is_none());
}

// _(Scenario: A forced build shrinks a store left large by an earlier build)_
#[test]
fn a_forced_build_shrinks_a_store_left_large_by_an_earlier_build() {
    let (dir, stub) = forced_build_workspace();
    let db = dir.path().join("index.db");
    let analyzer = stub.to_str().unwrap();
    for n in 0..300 {
        let body = format!("pub fn function_{n}() -> u64 {{ {n} }}\n").repeat(40);
        std::fs::write(dir.path().join(format!("src/extra_{n}.rs")), body).unwrap();
    }
    plain_build(&db, dir.path(), analyzer, false).unwrap();
    let large = std::fs::metadata(&db).unwrap().len();

    for n in 0..300 {
        std::fs::remove_file(dir.path().join(format!("src/extra_{n}.rs"))).unwrap();
    }
    plain_build(&db, dir.path(), analyzer, false).unwrap();
    let (fresh_dir, fresh_stub) = forced_build_workspace();
    let fresh_db = fresh_dir.path().join("index.db");
    plain_build(&fresh_db, fresh_dir.path(), fresh_stub.to_str().unwrap(), false).unwrap();
    let fresh = std::fs::metadata(&fresh_db).unwrap().len();
    assert!(
        std::fs::metadata(&db).unwrap().len() > fresh,
        "the in-place rebuild left the file large (was {large}, fresh {fresh})"
    );

    plain_build(&db, dir.path(), analyzer, true).unwrap();

    assert!(
        std::fs::metadata(&db).unwrap().len() <= fresh,
        "the forced build shrank the file"
    );
}

// A forced build over a file the system did not create is refused and leaves it unchanged.
#[test]
fn a_forced_build_over_an_unrecognized_file_is_refused() {
    let (dir, stub) = forced_build_workspace();
    let db = dir.path().join("index.db");
    std::fs::write(&db, b"not a store of this system").unwrap();

    let err = plain_build(&db, dir.path(), stub.to_str().unwrap(), true).expect_err("the file is foreign");

    assert_eq!(classify(&err), ExitCode::UnrecognizedStore, "{err:#}");
    assert_eq!(std::fs::read(&db).unwrap(), b"not a store of this system");
    assert!(temporary_stores_in(dir.path()).is_empty());
}

// _(Scenario: A stopped forced build's temporary store is removed)_ — through a build that analyzes
// and through a build that finds the index current.
#[test]
fn a_stopped_builds_temporary_store_is_removed_and_named() {
    let (dir, stub) = forced_build_workspace();
    let db = dir.path().join("index.db");
    let leftover = place_temporary_store(&db, exited_process_id());

    let outcome = plain_build(&db, dir.path(), stub.to_str().unwrap(), false).unwrap();
    assert!(outcome.rebuilt);
    assert_eq!(outcome.removed_temporary_stores, vec![leftover.clone()]);
    assert!(!leftover.exists());

    let (dir, db, stub) = already_built_workspace();
    let leftover = place_temporary_store(&db, exited_process_id());
    let outcome = plain_build(&db, dir.path(), stub.to_str().unwrap(), false).unwrap();
    assert!(!outcome.rebuilt, "the index was current");
    assert_eq!(outcome.removed_temporary_stores, vec![leftover.clone()]);
    assert!(!leftover.exists());
    let json = silent_cartographer::commands::build_outcome_json(&outcome);
    assert_eq!(
        json["removed_temporary_stores"],
        serde_json::json!([leftover.to_str().unwrap()])
    );
}

// _(Scenario: A running build's temporary store is kept)_ and _(An unrecognized file with a
// temporary-store name is kept)_
#[test]
fn a_running_builds_and_an_unrecognized_temporary_store_are_kept() {
    let (dir, stub) = forced_build_workspace();
    let db = dir.path().join("index.db");
    // Another build in progress is a different live process than the one under test.
    let mut other_build = std::process::Command::new("sleep").arg("30").spawn().unwrap();
    let running = place_temporary_store(&db, other_build.id());
    let foreign = dir.path().join(format!("index.db.c10r-tmp-{}", exited_process_id()));
    std::fs::write(&foreign, b"not a store").unwrap();

    let outcome = plain_build(&db, dir.path(), stub.to_str().unwrap(), false).unwrap();

    other_build.kill().unwrap();
    other_build.wait().unwrap();
    assert!(outcome.removed_temporary_stores.is_empty());
    assert!(running.exists() && foreign.exists());
}

// A forced build over a store recorded for another workspace still discloses both roots.
#[test]
fn a_forced_build_over_another_workspaces_store_discloses_both_roots() {
    let (dir, _) = forced_build_workspace();
    let db = dir.path().join("index.db");
    seed_store(dir.path(), &db);
    let recorded_root = std::fs::canonicalize(dir.path()).unwrap();
    let (elsewhere, stub) = forced_build_workspace();
    let new_root = std::fs::canonicalize(elsewhere.path()).unwrap();

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_c10r"))
        .arg("--db")
        .arg(&db)
        .args(["--workspace", "op-ws", "build"])
        .arg(elsewhere.path())
        .arg("--rust-analyzer")
        .arg(&stub)
        .args(["--language", "rust", "--force", "--yes"])
        .output()
        .unwrap();

    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let notice = String::from_utf8_lossy(&out.stderr);
    assert!(
        notice.contains(recorded_root.to_str().unwrap()) && notice.contains(new_root.to_str().unwrap()),
        "the handoff is disclosed naming both roots: {notice}"
    );
}

// A build that does not replace a store keeps the answer it always had: neither new key appears.
#[test]
fn a_non_forced_builds_json_carries_neither_new_key() {
    let (dir, stub) = forced_build_workspace();
    let db = dir.path().join("index.db");

    let outcome = plain_build(&db, dir.path(), stub.to_str().unwrap(), false).unwrap();

    let json = silent_cartographer::commands::build_outcome_json(&outcome);
    let keys: std::collections::BTreeSet<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "aligned",
            "changed_during_build",
            "duplicate_ambiguous",
            "environment_inputs",
            "rebuilt",
            "semantic_only",
            "syntax_only",
            "text_mismatch",
            "undetermined_units",
            "unreadable_position",
        ]
        .into()
    );
}

// _(Scenario: A yes at the terminal confirms a forced build)_ and _(Any other answer refuses a forced
// build)_
#[test]
fn a_forced_build_asks_and_proceeds_only_on_yes() {
    let (dir, stub) = forced_build_workspace();
    let db = dir.path().join("index.db");
    seed_store(dir.path(), &db);
    let analyzer = stub.to_str().unwrap();
    let before = std::fs::read(&db).unwrap();

    let err = rust_build(
        &db,
        dir.path(),
        analyzer,
        true,
        false,
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the answer is no");
    assert_eq!(classify(&err), ExitCode::Usage);
    assert!(err.to_string().contains("--yes"), "{err}");
    assert_eq!(std::fs::read(&db).unwrap(), before, "the store is byte-identical");
    assert!(temporary_stores_in(dir.path()).is_empty());

    let questions = std::cell::RefCell::new(Vec::new());
    let outcome = rust_build(
        &db,
        dir.path(),
        analyzer,
        true,
        false,
        &|question| {
            questions.borrow_mut().push(question.to_string());
            true
        },
        &silent_cartographer::graph::store::free_bytes,
    )
    .unwrap();
    let questions = questions.into_inner();
    assert_eq!(questions.len(), 1);
    assert!(
        questions[0].contains("replaces the stored index at") && questions[0].contains(db.to_str().unwrap()),
        "{}",
        questions[0]
    );
    assert_eq!(outcome.replaced_store.as_deref(), Some(db.as_path()));
    assert_ne!(std::fs::read(&db).unwrap(), before, "the store was replaced");
}

// _(Scenario: The flag confirms a forced build without a terminal)_,
// _(A forced build without a terminal or the flag is refused)_, and
// _(The confirmation flag alone is a usage error)_, and
// _(Scenario: Runs to completion without a terminal)_ — through the built binary with no terminal.
#[test]
fn the_binary_confirms_with_the_flag_and_refuses_without_a_terminal() {
    let (dir, stub) = forced_build_workspace();
    let db = dir.path().join("index.db");
    seed_store(dir.path(), &db);
    let run = |args: &[&str], db: &Path| {
        std::process::Command::new(env!("CARGO_BIN_EXE_c10r"))
            .arg("--db")
            .arg(db)
            .args(["--workspace", "op-ws", "build"])
            .arg(dir.path())
            .arg("--rust-analyzer")
            .arg(&stub)
            .args(["--language", "rust"])
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let before = std::fs::read(&db).unwrap();

    let refused = run(&["--force"], &db);
    assert_eq!(refused.status.code(), Some(ExitCode::Usage.code()));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--yes"));
    assert_eq!(std::fs::read(&db).unwrap(), before, "the store is byte-identical");

    let alone_db = dir.path().join("alone.db");
    let alone = run(&["--yes"], &alone_db);
    assert_eq!(alone.status.code(), Some(ExitCode::Usage.code()));
    assert!(!alone_db.exists(), "no store is created");

    let confirmed = run(&["--force", "--yes"], &db);
    assert!(
        confirmed.status.success(),
        "{}",
        String::from_utf8_lossy(&confirmed.stderr)
    );
    assert_ne!(std::fs::read(&db).unwrap(), before, "the store was replaced");
}

// A refused forced build removes no leftover temporary store.
#[test]
fn a_refused_forced_build_removes_no_leftover() {
    let (dir, stub) = forced_build_workspace();
    let db = dir.path().join("index.db");
    seed_store(dir.path(), &db);
    let leftover = place_temporary_store(&db, exited_process_id());

    let err = rust_build(
        &db,
        dir.path(),
        stub.to_str().unwrap(),
        true,
        false,
        &|_| false,
        &silent_cartographer::graph::store::free_bytes,
    )
    .expect_err("the answer is no");
    assert_eq!(classify(&err), ExitCode::Usage);
    assert!(leftover.exists(), "the leftover is kept");
}

/// The workspace's indexer, replaced by a stub that writes `index` in place of an empty index, then
/// `build --force --yes` run over it.
fn rebuild_over_emitted_index(workspace: &StatusWorkspace, index: &scip::types::Index) -> std::process::Output {
    let emitted = workspace.dir.path().join("emitted.scip");
    std::fs::write(&emitted, protobuf::Message::write_to_bytes(index).unwrap()).unwrap();
    let tool = match workspace.language {
        Language::Rust => "rust-analyzer",
        Language::Python => "scip-python",
    };
    support::write_index_emitting_stub(&workspace.dir.path().join(".stub-bin"), tool, "1.85.0", &emitted);
    workspace.run(&["build", "--language", workspace.language_flag(), "--force", "--yes"])
}

/// An index over the workspace's source file `a` whose occurrences are the definition of `a_one`
/// with its position (when `readable`) and a reference to it with none.
fn index_over_a(workspace: &StatusWorkspace, readable: bool) -> scip::types::Index {
    let (symbol, range) = match workspace.language {
        Language::Rust => ("rust-analyzer cargo status-fixture 0.1.0 a_one().", vec![0, 7, 12]),
        Language::Python => ("scip-python python p 0 a_one().", vec![0, 4, 9]),
    };
    let mut definition = scip::types::Occurrence::new();
    definition.symbol = symbol.to_string();
    definition.symbol_roles = scip::types::SymbolRole::Definition as i32;
    if readable {
        definition.range = range;
    }
    let mut reference = scip::types::Occurrence::new();
    reference.symbol = symbol.to_string();
    let mut document = scip::types::Document::new();
    document.relative_path = workspace.file("a");
    document.occurrences = vec![definition, reference];
    let mut index = scip::types::Index::new();
    index.documents = vec![document];
    index
}

// _(Position encodings)_ — an index none of whose occurrences carries a readable position is
// refused naming the analyzer and its version, and the refusal exits with the general failure code.
#[test]
fn an_index_with_no_readable_position_is_refused_with_the_general_failure_code() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        let out = rebuild_over_emitted_index(&workspace, &index_over_a(&workspace, false));

        assert_eq!(out.status.code(), Some(ExitCode::General.code()), "{language:?}");
        let message = String::from_utf8_lossy(&out.stderr);
        let analyzer = match language {
            Language::Rust => "rust-analyzer",
            Language::Python => "scip-python",
        };
        assert!(
            message.contains(&format!("{analyzer} 1.85.0 wrote an index"))
                && message.contains("cannot read")
                && message.contains("no index was built"),
            "{language:?}: {message}"
        );
    }
}

// _(Position encodings)_ — a build refused for its positions leaves the existing store byte-identical.
#[test]
fn a_build_refused_for_unreadable_positions_leaves_the_existing_store_unchanged() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        let db = workspace.dir.path().join("index.db");
        let before = std::fs::read(&db).unwrap();

        let out = rebuild_over_emitted_index(&workspace, &index_over_a(&workspace, false));

        assert!(!out.status.success(), "{language:?}");
        assert_eq!(std::fs::read(&db).unwrap(), before, "{language:?}");
    }
}

// _(Position encodings)_ — an index in which only some occurrences are unreadable still builds.
#[test]
fn an_index_with_some_unreadable_occurrences_still_builds() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        let out = rebuild_over_emitted_index(&workspace, &index_over_a(&workspace, true));

        assert!(
            out.status.success(),
            "{language:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

// _(Position encodings)_ — an index with no occurrences has no position encoding to refuse.
#[test]
fn an_index_with_no_occurrences_is_not_refused_for_its_encoding() {
    for language in support::LANGUAGES {
        let workspace = StatusWorkspace::build(language);
        let mut index = index_over_a(&workspace, true);
        index.documents[0].occurrences.clear();

        let out = rebuild_over_emitted_index(&workspace, &index);

        assert!(
            out.status.success(),
            "{language:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
