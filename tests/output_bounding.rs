//! Output-bounding contract tests: the result-set cap with its truncation disclosure and opaque
//! continuation token, deterministic resume across pages, the per-result content cap with its
//! disclosure, and the usage-error rejection of a token presented against parameters or an index it
//! was not issued for.
//!
//! These drive the built `c10r` binary through `std::process::Command` so the bounding contract
//! (JSON disclosure shape, exit codes, diagnostics) is observed as a caller would. The continuation
//! token is treated as opaque throughout: it is only ever read from one answer and passed back
//! through `--cursor`.

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use silent_cartographer::graph::store::{EdgeKind, GraphStore, OccurrenceRow, PersistedClass, SymbolRow};
use silent_cartographer::identity::CanonicalId;

/// Build the exemplar Rust fixture into a store at `dir/index.db` and return its path.
fn build_fixture_db(dir: &Path) -> PathBuf {
    support::build_fixture_db(dir, "bound-ws")
}

/// A fresh invocation of the built binary (never the ambient `c10r` on `PATH`), run in an empty
/// directory so freshness scanning stays cheap and deterministic.
fn c10r(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_c10r"));
    cmd.current_dir(dir);
    cmd
}

/// Parse a `--json` answer from stdout, asserting the invocation succeeded.
fn json_answer(out: &std::process::Output) -> serde_json::Value {
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("the --json answer parses")
}

/// The `canonical_id` of each result in a found answer, in serialized order.
fn result_ids(answer: &serde_json::Value) -> Vec<String> {
    answer["outcome"]["results"]
        .as_array()
        .expect("a found result set")
        .iter()
        .map(|r| {
            // A trace reference row nests its identity under `subject`; a symbol row flattens it.
            let id = r["canonical_id"].as_str().or(r["subject"]["canonical_id"].as_str());
            format!(
                "{}@{}",
                id.expect("a canonical_id"),
                // References share a subject; the span disambiguates rows.
                r["location"]["span_start"].as_u64().unwrap_or(0)
            )
        })
        .collect()
}

/// The full `trace references` query the paging tests slice into pages: the fixture holds several
/// reference sites of `net::Client`, in a deterministic order.
const PAGED_QUERY: [&str; 4] = ["trace", "net::Client", "--relation", "references"];

// _(Result set capped and truncation disclosed)_ — a query whose results exceed `--limit` returns at
// most that many results, and the answer discloses the truncation with a continuation token.
#[test]
fn limit_caps_the_result_set_and_discloses_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    // The unbounded set (`--limit 0`) establishes how many results exist and carries no page block.
    let full = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .args(PAGED_QUERY)
        .args(["--limit", "0"])
        .output()
        .unwrap();
    let full = json_answer(&full);
    let total = result_ids(&full).len();
    assert!(total >= 2, "the fixture yields several references: {total}");
    assert!(
        full.get("page").is_none(),
        "--limit 0 is unbounded: no paging disclosure"
    );

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .args(PAGED_QUERY)
        .args(["--limit", "1"])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    assert_eq!(result_ids(&answer).len(), 1, "at most --limit results are returned");
    let page = &answer["page"];
    assert_eq!(page["truncated"], true, "the truncation is disclosed: {answer}");
    assert_eq!(page["total"].as_u64(), Some(total as u64), "the total is disclosed");
    assert!(
        page["cursor"].as_str().is_some_and(|c| !c.is_empty()),
        "a truncated answer carries the continuation token: {answer}"
    );
}

// _(The position unit does not change the machine answer)_ — a truncated `trace --json` answer,
// cursor included, is byte-identical under the line and byte position units.
#[test]
fn a_truncated_trace_answer_is_identical_under_both_position_units() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let run = |unit: &str| {
        c10r(dir.path())
            .arg("--db")
            .arg(&db)
            .args(["--json", "--position", unit])
            .args(PAGED_QUERY)
            .args(["--limit", "1"])
            .output()
            .unwrap()
    };
    let (by_line, by_byte) = (run("line"), run("byte"));
    let answer = json_answer(&by_line);
    assert!(
        answer["page"]["cursor"].as_str().is_some(),
        "the answer is truncated and carries a cursor: {answer}"
    );
    assert_eq!(
        String::from_utf8_lossy(&by_line.stdout),
        String::from_utf8_lossy(&by_byte.stdout),
        "the two units produce the same machine answer"
    );
}

// _(Continuation resumes deterministically)_ — resuming with the token returns the next page exactly
// where the prior page ended, with no overlap and no gap, and re-issuing the same page is identical.
#[test]
fn cursor_resumes_the_next_page_deterministically() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let full = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .args(PAGED_QUERY)
        .output()
        .unwrap();
    let all_ids = result_ids(&json_answer(&full));
    assert!(all_ids.len() >= 3, "enough rows for two pages at limit 2: {all_ids:?}");

    let page = |cursor: Option<&str>| {
        let mut cmd = c10r(dir.path());
        cmd.arg("--db").arg(&db).arg("--json");
        cmd.args(PAGED_QUERY).args(["--limit", "2"]);
        if let Some(token) = cursor {
            cmd.args(["--cursor", token]);
        }
        cmd.output().unwrap()
    };

    let first = json_answer(&page(None));
    let token = first["page"]["cursor"]
        .as_str()
        .expect("page 1 is truncated")
        .to_string();
    let first_ids = result_ids(&first);

    let second = json_answer(&page(Some(&token)));
    let second_ids = result_ids(&second);

    // The two pages tile the full ordered set: page 2 starts exactly where page 1 ended.
    let stitched: Vec<String> = first_ids.iter().chain(second_ids.iter()).cloned().collect();
    assert_eq!(
        stitched, all_ids,
        "the pages resume with no overlap and no gap over the deterministic order"
    );

    // Determinism: re-issuing the same page yields byte-identical output.
    let again = page(Some(&token));
    let second_raw = page(Some(&token));
    assert_eq!(
        String::from_utf8_lossy(&again.stdout),
        String::from_utf8_lossy(&second_raw.stdout),
        "re-issuing the same page is identical"
    );
    assert_eq!(second_ids, result_ids(&json_answer(&again)));
}

// _(Content bounded with truncation disclosed: a `get` body)_ — a body exceeding `--max-lines` is
// capped to the first N lines and the per-result truncation is disclosed, with the line window in the
// JSON answer and named in the human render alike.
#[test]
fn max_lines_caps_a_get_body_and_discloses_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    // `net::open`'s body spans five lines; a two-line cap keeps the first two and discloses the rest.
    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "get", "net::open", "--detail", "body", "--max-lines", "2"])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    let result = &answer["outcome"]["results"][0];
    let body = result["payload"]["body"].as_str().expect("a body");
    assert_eq!(
        body.lines().count(),
        2,
        "the body is capped to the first two lines: {body:?}"
    );
    assert_eq!(
        result["content_truncated"], true,
        "the per-result truncation is disclosed: {answer}"
    );
    assert_eq!(
        result["content_lines"]["start"], 1,
        "the window starts at line 1: {answer}"
    );
    assert_eq!(result["content_lines"]["end"], 2, "the window ends at line 2: {answer}");
    let total = result["content_lines"]["total"].as_u64().expect("a total line count");
    assert!(total > 2, "the total exceeds the window: {answer}");

    // The human render of the same answer names the line window and the next fetch.
    let human = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "net::open", "--detail", "body", "--max-lines", "2"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(
        text.contains(&format!("lines 1-2 of {total}")) && text.contains("--from 3"),
        "the human render names the window and the next fetch: {text}"
    );

    // Content within the bound passes through whole, with no disclosure.
    let within = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "get", "net::open", "--detail", "body", "--max-lines", "0"])
        .output()
        .unwrap();
    let within = json_answer(&within);
    assert!(
        within["outcome"]["results"][0].get("content_truncated").is_none(),
        "an untruncated result carries no disclosure: {within}"
    );
    assert!(
        within["outcome"]["results"][0].get("content_lines").is_none(),
        "the whole content carries no line-window block: {within}"
    );
}

// _(Content bounded with truncation disclosed: a `trace` content row)_ — the cap holds on the trace
// path too: a reference row's projected content is capped to the first N lines with the row's own
// disclosure, independently of `--limit`.
#[test]
fn max_lines_caps_a_trace_content_row_and_discloses_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    // `--limit 0` keeps the answer unbounded so the content cap is observed without any page block.
    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .args(PAGED_QUERY)
        .args(["--detail", "body", "--max-lines", "1", "--limit", "0"])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    let results = answer["outcome"]["results"].as_array().expect("found rows");
    let capped: Vec<&serde_json::Value> = results.iter().filter(|r| r["content"].as_str().is_some()).collect();
    assert!(!capped.is_empty(), "some rows project content: {answer}");
    for row in &capped {
        let content = row["content"].as_str().unwrap();
        assert!(
            content.split('\n').count() <= 1,
            "every content row is capped to the first line: {content:?}"
        );
    }
    // At least one enclosing declaration's body spans more than one line, so its row is truncated.
    assert!(
        capped.iter().any(|r| r["content_truncated"] == true),
        "a multi-line enclosing body's row discloses its truncation: {answer}"
    );
    // `--limit 0`: the content cap applied without any result-set paging.
    assert!(answer.get("page").is_none(), "--max-lines is independent of --limit");
}

// _(Mismatched continuation token refused: different parameters)_ — a token issued for one query is
// rejected as a usage error when presented with different query parameters, naming the recovery.
#[test]
fn token_with_different_parameters_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let first = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .args(PAGED_QUERY)
        .args(["--limit", "1"])
        .output()
        .unwrap();
    let token = json_answer(&first)["page"]["cursor"]
        .as_str()
        .expect("a continuation token")
        .to_string();

    // Same token, different subject and relation: refused, not silently mis-paged.
    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args([
            "trace",
            "net::Client",
            "--relation",
            "contains",
            "--limit",
            "1",
            "--cursor",
            &token,
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "a mismatched token is a usage error");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("re-issue the query without --cursor"),
        "the rejection names the recovery: {stderr}"
    );

    // Same query except the projection detail: still a different identity, still refused — the token
    // binds every parameter, not just the subject and relation.
    let detail_varied = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(PAGED_QUERY)
        .args(["--detail", "signature", "--limit", "1", "--cursor", &token])
        .output()
        .unwrap();
    assert_eq!(
        detail_varied.status.code(),
        Some(2),
        "a token presented at a different --detail is a usage error"
    );
    assert!(
        String::from_utf8_lossy(&detail_varied.stderr).contains("re-issue the query without --cursor"),
        "the rejection names the recovery"
    );

    // A cursor against an unbounded set (`--limit 0`) has no page to resume: a usage error naming the
    // requirement to re-issue with a positive limit.
    let unbounded = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(PAGED_QUERY)
        .args(["--limit", "0", "--cursor", &token])
        .output()
        .unwrap();
    assert_eq!(
        unbounded.status.code(),
        Some(2),
        "--cursor with --limit 0 (unbounded) is a usage error"
    );
    assert!(
        String::from_utf8_lossy(&unbounded.stderr).contains("--limit"),
        "the rejection names the positive-limit requirement"
    );
}

// _(Mismatched continuation token refused: rebuilt index)_ — a token issued before the index was
// rebuilt over changed sources is rejected as a usage error rather than resumed against shifted
// results.
#[test]
fn token_after_an_index_rebuild_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let first = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .args(PAGED_QUERY)
        .args(["--limit", "1"])
        .output()
        .unwrap();
    let token = json_answer(&first)["page"]["cursor"]
        .as_str()
        .expect("a continuation token")
        .to_string();

    // Rebuild the index over changed source content: the recorded content hash shifts.
    let changed = vec![(support::DOC.to_string(), format!("{}\n// changed\n", support::SOURCE))];
    silent_cartographer::commands::build_from_index(&db, "bound-ws", dir.path(), &support::fixture_index(), &changed)
        .unwrap();

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(PAGED_QUERY)
        .args(["--limit", "1", "--cursor", &token])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "a token from before the rebuild is a usage error: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("re-issue the query without --cursor"),
        "the rejection names the recovery"
    );
}

// _(Mismatched continuation token refused: rebuilt under a different analyzer)_ — a token binds to
// the recorded analyzer provenance as well as the source content-hash, so a rebuild under a different
// analyzer version — where extraction, and thus result order, may shift even over identical sources —
// invalidates the token even though the content-hash is unchanged.
#[test]
fn token_after_an_analyzer_version_change_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let first = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .args(PAGED_QUERY)
        .args(["--limit", "1"])
        .output()
        .unwrap();
    let token = json_answer(&first)["page"]["cursor"]
        .as_str()
        .expect("a continuation token")
        .to_string();

    // Rewrite the recorded metadata with a different analyzer version, leaving the content-hash
    // untouched — the same source, a different extractor build.
    {
        let store = GraphStore::open_or_replace(&db).unwrap();
        let mut meta = store.read_metadata().unwrap().expect("the fixture recorded metadata");
        meta.provenance.analyzer_version = format!("{}-changed", meta.provenance.analyzer_version);
        store.write_metadata(&meta).unwrap();
    }

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(PAGED_QUERY)
        .args(["--limit", "1", "--cursor", &token])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "a token from before the analyzer-version change is a usage error: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("re-issue the query without --cursor"),
        "the rejection names the recovery"
    );
}

// _(Mismatched continuation token refused: tampered token)_ — a cursor that is not a well-formed
// token at all — including multibyte text whose byte length looks plausible — is a usage error
// naming the recovery, never a crash.
#[test]
fn malformed_cursor_is_a_usage_error_not_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    // Multibyte text (non-ASCII, even byte length), plain garbage, odd-length hex, and hex that
    // decodes to no `hash:page` shape.
    for bogus in ["😀😀", "not-a-token", "abc", "deadbeef"] {
        let out = c10r(dir.path())
            .arg("--db")
            .arg(&db)
            .args(PAGED_QUERY)
            .args(["--limit", "1", "--cursor", bogus])
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "the malformed cursor {bogus:?} is a usage error, not a crash: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("re-issue the query without --cursor"),
            "the rejection names the recovery for {bogus:?}"
        );
    }
}

/// A symbol identity under the fixture workspace, for directly-built stores.
fn ws_id(name: &str) -> CanonicalId {
    CanonicalId::from_raw(format!("bound-ws::{name}"))
}

/// Insert a bare in-workspace symbol carrying `body` as its body/signature/interface tiers.
fn put_symbol(store: &GraphStore, id: &str, display: &str, body: Option<&str>) {
    store
        .insert_symbol(&SymbolRow {
            canonical_id: ws_id(id),
            display_name: display.to_string(),
            kind: "function".to_string(),
            class: PersistedClass::InWorkspace,
            document_path: Some("m.rs".to_string()),
            span: Some((0, 1)),
            line_column: None,
            header_end: None,
            span_text: body.map(str::to_string),
            signature_text: body.map(str::to_string),
            interface_text: body.map(str::to_string),
            duplicated: false,
            test_rule: None,
        })
        .unwrap();
}

/// A body of `n` lines, one `lineN` per line.
fn lines_body(n: usize) -> String {
    (1..=n).map(|i| format!("line{i}")).collect::<Vec<_>>().join("\n")
}

/// A store at `dir/index.db` holding `count` symbols named `widgetNN`, for result-set bounding.
fn build_widget_db(dir: &Path, count: usize) -> PathBuf {
    let db = dir.join("index.db");
    let store = GraphStore::open_or_replace(&db).unwrap();
    for i in 0..count {
        let name = format!("widget{i:02}");
        put_symbol(&store, &name, &name, None);
    }
    support::stamp_metadata(&store, "bound-ws", dir);
    db
}

/// A store at `dir/index.db` where `subject` is referenced from `count` test-classified callers,
/// for bounding the `tests` relation.
fn build_tests_relation_db(dir: &Path, count: usize) -> PathBuf {
    let db = dir.join("index.db");
    let store = GraphStore::open_or_replace(&db).unwrap();
    put_symbol(&store, "subject", "subject", None);
    for i in 0..count {
        let name = format!("tcase{i:02}");
        store
            .insert_symbol(&SymbolRow {
                canonical_id: ws_id(&name),
                display_name: name.clone(),
                kind: "function".to_string(),
                class: PersistedClass::InWorkspace,
                document_path: Some("m.rs".to_string()),
                span: Some((1000 + i * 20, 1010 + i * 20)),
                line_column: None,
                header_end: None,
                span_text: None,
                signature_text: None,
                interface_text: None,
                duplicated: false,
                test_rule: Some("test_attribute".to_string()),
            })
            .unwrap();
        store
            .insert_occurrence(&OccurrenceRow {
                symbol_id: ws_id("subject"),
                document_path: "m.rs".to_string(),
                span: (1002 + i * 20, 1009 + i * 20),
                line_column: None,
                role: "reference".to_string(),
                rule: "exact".to_string(),
                enclosing_id: Some(ws_id(&name)),
                locality: None,
            })
            .unwrap();
    }
    support::stamp_metadata(&store, "bound-ws", dir);
    db
}

// _(Scenario: Answer bounded past the result limit — tests relation)_ — a `tests` answer larger than
// the limit is truncated with disclosure, and its continuation token resumes the remainder
// deterministically.
#[test]
fn tests_relation_bounds_and_resumes_deterministically() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_tests_relation_db(dir.path(), 30);
    let query = ["--json", "trace", "subject", "--relation", "tests"];

    let first = json_answer(&c10r(dir.path()).arg("--db").arg(&db).args(query).output().unwrap());
    assert_eq!(
        first["outcome"]["results"].as_array().unwrap().len(),
        25,
        "the default limit caps the set: {first}"
    );
    assert_eq!(first["page"]["truncated"], true, "truncation is disclosed: {first}");
    assert_eq!(first["page"]["total"], 30, "the total is disclosed: {first}");
    assert_eq!(
        first["classification"], "convention",
        "the truncated page keeps the heuristic-grade marker: {first}"
    );
    let token = first["page"]["cursor"]
        .as_str()
        .expect("a truncated answer carries a cursor")
        .to_string();

    // The same query returns the identical first page: the ordering is deterministic.
    let again = json_answer(&c10r(dir.path()).arg("--db").arg(&db).args(query).output().unwrap());
    assert_eq!(
        first["outcome"]["results"], again["outcome"]["results"],
        "repeated identical queries return the identical page"
    );

    // The token resumes exactly the remaining five.
    let next = json_answer(
        &c10r(dir.path())
            .arg("--db")
            .arg(&db)
            .args(query)
            .args(["--cursor", &token])
            .output()
            .unwrap(),
    );
    assert_eq!(
        next["outcome"]["results"].as_array().unwrap().len(),
        5,
        "the second page holds the remainder: {next}"
    );
    assert_eq!(
        next["classification"], "convention",
        "the resumed page keeps the heuristic-grade marker: {next}"
    );
}

// _(Default bounding: a documented default bound applies with no limit requested)_ — a result set
// larger than the default limit is bounded to it, the truncation and total disclosed, and the
// continuation token resumes the remainder.
#[test]
fn default_limit_bounds_a_large_result_set_and_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_widget_db(dir.path(), 30);

    // No `--limit`: the default of 25 bounds the 30-symbol result set.
    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "find", "widget"])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    assert_eq!(
        answer["outcome"]["results"].as_array().unwrap().len(),
        25,
        "the default limit caps the set at 25: {answer}"
    );
    assert_eq!(
        answer["page"]["truncated"], true,
        "the truncation is disclosed: {answer}"
    );
    assert_eq!(answer["page"]["total"], 30, "the total is disclosed: {answer}");
    let token = answer["page"]["cursor"]
        .as_str()
        .expect("a truncated default-bounded answer carries a cursor")
        .to_string();

    // Resuming (the default limit still in force) returns the remaining five.
    let next = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "find", "widget", "--cursor", &token])
        .output()
        .unwrap();
    let next = json_answer(&next);
    assert_eq!(
        next["outcome"]["results"].as_array().unwrap().len(),
        5,
        "the second page holds the remaining five: {next}"
    );
}

// _(Explicit unbounded request is honored)_ — `--limit 0` returns the whole set with no page block.
#[test]
fn limit_zero_returns_the_whole_set_with_no_page_block() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_widget_db(dir.path(), 30);

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "find", "widget", "--limit", "0"])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    assert_eq!(
        answer["outcome"]["results"].as_array().unwrap().len(),
        30,
        "--limit 0 returns every result: {answer}"
    );
    assert!(
        answer.get("page").is_none(),
        "an unbounded set carries no page block: {answer}"
    );
}

// _(Bounded and resumable answers: page block suppressed when a positive limit is not exhausted)_ —
// a `--limit` larger than the result set returns the whole set on the first page, carrying no `page`
// block: the same suppression the unbounded (`--limit 0`) case gets, but reached through a positive,
// non-exhausting limit rather than the explicit-unbounded early return.
#[test]
fn page_block_is_suppressed_when_a_positive_limit_is_not_exhausted() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_widget_db(dir.path(), 10);

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "find", "widget", "--limit", "50"])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    assert_eq!(
        answer["outcome"]["results"].as_array().unwrap().len(),
        10,
        "every result is returned: {answer}"
    );
    assert!(
        answer.get("page").is_none(),
        "a positive limit that the set fits within carries no page block: {answer}"
    );
}

// _(Per-command content default: `get` body caps at 100 lines)_ — a `get` body longer than the
// per-command default is capped to the first 100 lines and the window disclosed, with no flag typed.
#[test]
fn get_body_default_max_lines_caps_at_one_hundred() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    {
        let store = GraphStore::open_or_replace(&db).unwrap();
        put_symbol(&store, "bigfn", "bigfn", Some(&lines_body(150)));
        support::stamp_metadata(&store, "bound-ws", dir.path());
    }

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "get", "bound-ws::bigfn", "--detail", "body"])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    let result = &answer["outcome"]["results"][0];
    let body = result["payload"]["body"].as_str().expect("a body");
    assert_eq!(
        body.lines().count(),
        100,
        "the default get bound is 100 lines: {}",
        body.lines().count()
    );
    assert_eq!(
        result["content_truncated"], true,
        "the truncation is disclosed: {answer}"
    );
    assert_eq!(
        result["content_lines"]["end"], 100,
        "the window ends at line 100: {answer}"
    );
    assert_eq!(
        result["content_lines"]["total"], 150,
        "the full line count is disclosed: {answer}"
    );
}

// _(Per-command content default: a `trace` row caps at 10 lines)_ — a trace row's projected content
// is capped to the first 10 lines by the per-command default, with no flag typed. `dependents` shares
// this default, since it runs through the `trace` command.
#[test]
fn trace_row_default_max_lines_caps_at_ten() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    {
        let store = GraphStore::open_or_replace(&db).unwrap();
        put_symbol(&store, "container", "container", None);
        put_symbol(&store, "member", "member", Some(&lines_body(20)));
        store
            .insert_edge(EdgeKind::Contains, &ws_id("container"), &ws_id("member"))
            .unwrap();
        support::stamp_metadata(&store, "bound-ws", dir.path());
    }

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args([
            "--json",
            "trace",
            "bound-ws::container",
            "--relation",
            "contains",
            "--detail",
            "body",
        ])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    let row = &answer["outcome"]["results"][0];
    let content = row["content"].as_str().expect("the member row projects its body");
    assert_eq!(
        content.lines().count(),
        10,
        "the default trace row bound is 10 lines: {content:?}"
    );
    assert_eq!(
        row["content_truncated"], true,
        "the row's truncation is disclosed: {answer}"
    );
}

// _(Windowed content access on `get`)_ — `--from` selects a line window with its position and total
// disclosed; a window past the end returns empty content naming the total, not an error.
#[test]
fn from_windows_get_content_and_handles_past_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    {
        let store = GraphStore::open_or_replace(&db).unwrap();
        put_symbol(&store, "win", "win", Some(&lines_body(5)));
        support::stamp_metadata(&store, "bound-ws", dir.path());
    }

    // A middle window: two lines from line 2.
    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args([
            "--json",
            "get",
            "bound-ws::win",
            "--detail",
            "body",
            "--from",
            "2",
            "--max-lines",
            "2",
        ])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    let result = &answer["outcome"]["results"][0];
    assert_eq!(
        result["payload"]["body"], "line2\nline3",
        "the window is lines 2-3: {answer}"
    );
    assert_eq!(
        result["content_lines"]["start"], 2,
        "the window start is disclosed: {answer}"
    );
    assert_eq!(
        result["content_lines"]["end"], 3,
        "the window end is disclosed: {answer}"
    );
    assert_eq!(result["content_lines"]["total"], 5, "the total is disclosed: {answer}");
    assert_eq!(
        result["content_truncated"], true,
        "a partial window is truncated: {answer}"
    );

    // The human render names the next window fragment.
    let human = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args([
            "get",
            "bound-ws::win",
            "--detail",
            "body",
            "--from",
            "2",
            "--max-lines",
            "2",
        ])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&human.stdout).contains("--from 4"),
        "the human render names the next window: {}",
        String::from_utf8_lossy(&human.stdout)
    );

    // Past the end: empty content, disclosure names the total; a data-dependent outcome, not an error.
    let past = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "get", "bound-ws::win", "--detail", "body", "--from", "9"])
        .output()
        .unwrap();
    let past = json_answer(&past);
    let past_result = &past["outcome"]["results"][0];
    assert_eq!(
        past_result["payload"]["body"], "",
        "a window past the end is empty content: {past}"
    );
    assert_eq!(
        past_result["content_lines"]["total"], 5,
        "the total line count is disclosed: {past}"
    );
    assert_eq!(
        past_result["content_truncated"], true,
        "empty content does not cover the whole text"
    );
}

// _(Modal teaching errors)_ — explicitly passing a content bound (`--max-lines`/`--from`) when no
// content-bearing detail is in play is a usage error naming the accepting details, on `get` and
// `trace` alike; a defaulted value stays dormant.
#[test]
fn explicit_content_bounds_on_non_content_details_are_modal_usage_errors() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    // Each of these types a content bound where the detail carries no content.
    let cases: [(&[&str], &str); 4] = [
        (&["get", "net::Client", "--max-lines", "3"], "--max-lines"),
        (&["get", "net::Client", "--from", "2"], "--from"),
        (
            &["get", "net::Client", "--detail", "location", "--max-lines", "3"],
            "--max-lines",
        ),
        (
            &["trace", "net::Client", "--relation", "contains", "--max-lines", "3"],
            "--max-lines",
        ),
    ];
    for (args, flag) in cases {
        let out = c10r(dir.path()).arg("--db").arg(&db).args(args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "an explicit {flag} without a content detail is a usage error: {:?} → {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(flag) && stderr.contains("signature"),
            "the modal error names {flag} and the accepting details: {stderr}"
        );
    }

    // A defaulted bound stays dormant: a plain `get` at the location default is not an error.
    let dormant = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "net::Client"])
        .output()
        .unwrap();
    assert_eq!(
        dormant.status.code(),
        Some(0),
        "a defaulted content bound raises no error"
    );
}

// _(Ambiguous-candidate cap)_ — an ambiguous reference's candidate list is capped at the effective
// limit and the total disclosed; a candidate set is a refusal, so it carries no cursor.
#[test]
fn ambiguous_candidates_capped_with_disclosed_remainder() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    {
        let store = GraphStore::open_or_replace(&db).unwrap();
        // Four distinct symbols sharing the shortname `dup`.
        for i in 0..4 {
            put_symbol(&store, &format!("dup{i}"), "dup", None);
        }
        support::stamp_metadata(&store, "bound-ws", dir.path());
    }

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "get", "dup", "--limit", "2"])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    assert_eq!(
        answer["outcome"]["outcome"], "ambiguous",
        "a shared shortname is ambiguous: {answer}"
    );
    assert_eq!(
        answer["outcome"]["candidates"].as_array().unwrap().len(),
        2,
        "the candidate list is capped at the effective limit: {answer}"
    );
    assert_eq!(
        answer["outcome"]["candidates_total"], 4,
        "the total candidate count is disclosed when capped: {answer}"
    );
    assert!(
        answer.get("page").is_none(),
        "a refusal carries no page/cursor: {answer}"
    );

    // The human render names the withheld remainder.
    let human = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "dup", "--limit", "2"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&human.stdout).contains("and 2 more — narrow the reference"),
        "the human render names the withheld candidates: {}",
        String::from_utf8_lossy(&human.stdout)
    );
}

/// A store at `dir/index.db` for dependents paging: a subject with `direct` direct dependents (each a
/// `uses` edge into the subject) plus one dependent two hops out (it uses `dep00`), so a default
/// depth-1 impact answer holds `direct` detailed rows and a nonempty beyond-bound aggregate.
fn build_dependents_db(dir: &Path, direct: usize) -> PathBuf {
    let db = dir.join("index.db");
    let store = GraphStore::open_or_replace(&db).unwrap();
    put_symbol(&store, "sub", "sub", None);
    for i in 0..direct {
        let name = format!("dep{i:02}");
        // A multi-line body on every direct dependent, so a content-bearing detail has a tail to cap.
        put_symbol(&store, &name, &name, Some(&lines_body(20)));
        store.insert_edge(EdgeKind::Uses, &ws_id(&name), &ws_id("sub")).unwrap();
    }
    put_symbol(&store, "deep", "deep", None);
    store
        .insert_edge(EdgeKind::Uses, &ws_id("deep"), &ws_id("dep00"))
        .unwrap();
    support::stamp_metadata(&store, "bound-ws", dir);
    db
}

/// The detailed dependent identities of a dependents answer, in serialized order.
fn dependent_ids(answer: &serde_json::Value) -> Vec<String> {
    answer["outcome"]["results"][0]["detail"]
        .as_array()
        .expect("a dependents report with detail rows")
        .iter()
        .map(|r| {
            r["symbol"]["canonical_id"]
                .as_str()
                .expect("a canonical_id")
                .to_string()
        })
        .collect()
}

// _(Dependents detail rows are bounded and resumable)_ — a subject whose direct dependents exceed the
// result limit details at most the limit's rows, discloses the truncation with a continuation token,
// and repeats the beyond-bound aggregate and horizon disclosure on every page.
#[test]
fn dependents_detail_rows_are_paged_and_the_summary_repeats_per_page() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_dependents_db(dir.path(), 30);

    let page = |cursor: Option<&str>| {
        let mut cmd = c10r(dir.path());
        cmd.arg("--db").arg(&db).arg("--json");
        cmd.args(["trace", "bound-ws::sub", "--relation", "dependents", "--limit", "5"]);
        if let Some(token) = cursor {
            cmd.args(["--cursor", token]);
        }
        cmd.output().unwrap()
    };

    let first = json_answer(&page(None));
    let report = &first["outcome"]["results"][0];
    let first_ids = dependent_ids(&first);
    assert_eq!(
        first_ids.len(),
        5,
        "the first page details at most --limit rows: {first}"
    );
    assert_eq!(first["page"]["truncated"], true, "the truncation is disclosed: {first}");
    assert_eq!(first["page"]["total"], 30, "the detail-row total is disclosed: {first}");
    // The summary metadata is context, present on the first page alongside the rows.
    assert_eq!(
        report["disclosure"], "beyond_bound",
        "the horizon disclosure accompanies the page"
    );
    assert!(
        !report["beyond_bound"].as_array().unwrap().is_empty(),
        "the beyond-bound aggregate accompanies the page: {first}"
    );
    let token = first["page"]["cursor"]
        .as_str()
        .expect("a cursor on a truncated page")
        .to_string();

    let second = json_answer(&page(Some(&token)));
    let second_report = &second["outcome"]["results"][0];
    let second_ids = dependent_ids(&second);
    assert_eq!(
        second["page"]["page_index"], 1,
        "the cursor resumes the second page: {second}"
    );
    // The rows resume with no overlap; the summary is repeated on the resumed page.
    assert!(
        first_ids.iter().all(|id| !second_ids.contains(id)),
        "the second page's rows do not overlap the first: {first_ids:?} / {second_ids:?}"
    );
    assert_eq!(
        second_report["disclosure"], "beyond_bound",
        "the horizon disclosure is repeated on page two: {second}"
    );
    assert!(
        !second_report["beyond_bound"].as_array().unwrap().is_empty(),
        "the beyond-bound aggregate is repeated on page two: {second}"
    );
}

// _(Dependents detail rows are bounded by default)_ — with no explicit limit, the default caps the
// detailed rows and discloses the truncation, exactly as a row-bearing answer does.
#[test]
fn default_limit_binds_dependents_detail_rows() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_dependents_db(dir.path(), 30);

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "trace", "bound-ws::sub", "--relation", "dependents"])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    assert_eq!(
        dependent_ids(&answer).len(),
        25,
        "the default limit of 25 caps the detailed dependents: {answer}"
    );
    assert_eq!(
        answer["page"]["truncated"], true,
        "the truncation is disclosed: {answer}"
    );
    assert_eq!(
        answer["page"]["total"], 30,
        "the detail-row total is disclosed: {answer}"
    );
}

// _(Bounded and resumable answers: dependents content cap)_ — a `dependents` detail row's projected
// content is capped by `--max-lines` exactly as any other content-bearing row, with the truncation
// disclosed on the row itself.
#[test]
fn dependents_detail_row_content_is_capped_and_disclosed() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_dependents_db(dir.path(), 3);

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .args([
            "trace",
            "bound-ws::sub",
            "--relation",
            "dependents",
            "--detail",
            "body",
            "--max-lines",
            "2",
        ])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    let report = &answer["outcome"]["results"][0];
    let detail = report["detail"].as_array().expect("dependents detail rows");
    assert!(!detail.is_empty(), "the direct dependents are detailed: {answer}");
    for row in detail {
        let content = row["content"].as_str().expect("the row projects its content");
        assert_eq!(
            content.lines().count(),
            2,
            "the row's content is capped to --max-lines: {content:?}"
        );
        assert_eq!(
            row["content_truncated"], true,
            "the row's truncation is disclosed: {row}"
        );
    }
}

/// The human rendering of `args` over `db`, asserting success.
fn human_output(dir: &Path, db: &Path, args: &[&str]) -> String {
    let out = c10r(dir)
        .arg("--db")
        .arg(db)
        .args(["--color", "never"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("the human render is UTF-8")
}

// _(Content bounded with truncation disclosed)_ — human half: a `trace` or `dependents` row whose
// content `--max-lines` capped carries a truncation note under it, and an uncapped row carries none.
#[test]
fn capped_content_rows_carry_a_truncation_note_in_the_human_render() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_dependents_db(dir.path(), 3);
    let notes = |text: &str| text.lines().filter(|l| l.contains("truncated")).count();

    let capped = human_output(
        dir.path(),
        &db,
        &[
            "trace",
            "bound-ws::sub",
            "--relation",
            "dependents",
            "--detail",
            "body",
            "--max-lines",
            "2",
        ],
    );
    assert_eq!(notes(&capped), 3, "each of the three capped rows is noted: {capped}");
    assert!(capped.contains("--max-lines"), "the note names the bound: {capped}");

    let whole = human_output(
        dir.path(),
        &db,
        &[
            "trace",
            "bound-ws::sub",
            "--relation",
            "dependents",
            "--detail",
            "body",
            "--max-lines",
            "0",
        ],
    );
    assert_eq!(notes(&whole), 0, "whole content carries no note: {whole}");

    let fixture = build_fixture_db(dir.path());
    let trace = human_output(
        dir.path(),
        &fixture,
        &[
            "trace",
            "net::Client",
            "--relation",
            "references",
            "--detail",
            "body",
            "--max-lines",
            "1",
            "--limit",
            "0",
        ],
    );
    assert!(notes(&trace) >= 1, "a capped trace row is noted: {trace}");
}

// _(Windowed content access on `get`)_ — human half: a window past the end says so and names the total;
// a window starting on the last line is a normal window, not past the end; a window ending at the total
// points to the full text rather than to a next window.
#[test]
fn get_content_windows_disclose_their_position_and_recovery_in_the_human_render() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    {
        let store = GraphStore::open_or_replace(&db).unwrap();
        put_symbol(&store, "win", "win", Some(&lines_body(10)));
        support::stamp_metadata(&store, "bound-ws", dir.path());
    }
    let window = |extra: &[&str]| {
        let mut args = vec!["get", "bound-ws::win", "--detail", "body"];
        args.extend_from_slice(extra);
        human_output(dir.path(), &db, &args)
    };

    let past = window(&["--from", "50"]);
    assert!(past.contains("past the end"), "{past}");
    assert!(past.contains("10 lines"), "the total is named: {past}");

    let last = window(&["--from", "10"]);
    assert!(last.contains("line10"), "the last line is shown: {last}");
    assert!(
        !last.contains("past the end"),
        "the last line is inside the text: {last}"
    );

    let tail = window(&["--from", "6", "--max-lines", "5"]);
    assert!(tail.contains("line10"), "the window reaches the end: {tail}");
    assert!(tail.contains("--max-lines 0"), "the full text is the recovery: {tail}");
    assert!(!tail.contains("--from 11"), "no next window follows the end: {tail}");
}

/// A store at `dir/index.db` holding a chain `link00 <- link01 <- ...` of `len` symbols, each using the
/// one before it, so the dependents of `link00` reach `len - 1` hops.
fn build_chain_db(dir: &Path, len: usize) -> PathBuf {
    let db = dir.join("index.db");
    let store = GraphStore::open_or_replace(&db).unwrap();
    for i in 0..len {
        let name = format!("link{i:02}");
        put_symbol(&store, &name, &name, None);
        if i > 0 {
            store
                .insert_edge(EdgeKind::Uses, &ws_id(&name), &ws_id(&format!("link{:02}", i - 1)))
                .unwrap();
        }
    }
    support::stamp_metadata(&store, "bound-ws", dir);
    db
}

// _(Depth-bounded impact answer with an honest horizon)_ — human half: the `dependents` header says
// whether the reach ends within the bound, extends beyond it, or was cut at the internal horizon.
#[test]
fn the_dependents_header_states_how_the_reach_ends() {
    use silent_cartographer::graph::store::DEPENDENTS_HORIZON;

    let dir = tempfile::tempdir().unwrap();
    let db = build_dependents_db(dir.path(), 3);
    let header = |dir: &Path, db: &Path, subject: &str, depth: &str| {
        let text = human_output(
            dir,
            db,
            &["trace", subject, "--relation", "dependents", "--depth", depth],
        );
        text.lines()
            .find(|l| l.starts_with("dependents:"))
            .unwrap_or_else(|| panic!("no dependents header: {text}"))
            .to_string()
    };

    let within = header(dir.path(), &db, "bound-ws::sub", "2");
    assert!(within.contains("ends within bound"), "{within}");
    let beyond = header(dir.path(), &db, "bound-ws::sub", "1");
    assert!(beyond.contains("extends beyond bound"), "{beyond}");

    let chain_dir = tempfile::tempdir().unwrap();
    let chain = build_chain_db(chain_dir.path(), DEPENDENTS_HORIZON as usize + 3);
    let cut = header(chain_dir.path(), &chain, "bound-ws::link00", "1");
    assert!(cut.contains("cut at horizon"), "{cut}");

    for header in [&within, &beyond, &cut] {
        let labels = ["ends within bound", "extends beyond bound", "cut at horizon"];
        assert_eq!(
            labels.iter().filter(|l| header.contains(**l)).count(),
            1,
            "exactly one label: {header}"
        );
    }
}

// _(Windowed content arithmetic does not overflow)_ — a `--max-lines` near `usize::MAX` combined with
// a `--from` past line 1 must not overflow the window's end computation: the window simply runs to the
// end of the content, exit 0.
#[test]
fn a_huge_max_lines_with_a_nonzero_from_does_not_overflow() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    {
        let store = GraphStore::open_or_replace(&db).unwrap();
        put_symbol(&store, "win", "win", Some(&lines_body(5)));
        support::stamp_metadata(&store, "bound-ws", dir.path());
    }

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args([
            "--json",
            "get",
            "bound-ws::win",
            "--detail",
            "body",
            "--from",
            "2",
            "--max-lines",
            "18446744073709551615",
        ])
        .output()
        .unwrap();
    let answer = json_answer(&out);
    let result = &answer["outcome"]["results"][0];
    assert_eq!(
        result["payload"]["body"], "line2\nline3\nline4\nline5",
        "the window runs from line 2 to the end without overflowing: {answer}"
    );
    assert_eq!(
        result["content_lines"]["end"], 5,
        "the window reaches the last line: {answer}"
    );
}

// _(Ranged `--from` parser)_ — `--from 0` is rejected at parse time as a usage error naming the
// 1-based constraint, rather than silently coerced to line 1.
#[test]
fn from_zero_is_a_parse_time_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "net::open", "--detail", "body", "--from", "0"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "--from 0 is a usage error: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("0") && (stderr.contains("1..") || stderr.contains("not in")),
        "the diagnostic names the 1-based constraint: {stderr}"
    );
}

// _(Content bound is query-command-local: `find` carries no content)_ — `find` defines no
// `--max-lines`, so passing it is an unknown-argument usage error.
#[test]
fn find_rejects_max_lines_as_an_unknown_argument() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["find", "conn", "--max-lines", "5"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "find has no --max-lines, so it is an unknown argument: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Write an executable stub named `name` into `dir` that hangs on any invocation, standing in for a
/// wedged indexer on `PATH`.
#[cfg(unix)]
fn write_hanging_stub(dir: &Path, name: &str) {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join(name);
    // A standard PATH inside the stub so `sleep` resolves even though the probe runs it under the
    // test's restricted PATH (which holds only the stub itself).
    std::fs::write(&path, "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\nexec sleep 300\n").unwrap();
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).unwrap();
}

// _(Query freshness probe is bounded and its timeout disclosed)_ — a `get` against a built index with a
// hanging `rust-analyzer` on `PATH` still answers: the freshness/version probe times out, so the
// answer is served from recorded provenance on standard output while a timeout warning is disclosed on
// standard error — all within a bounded time, never an indefinite hang.
#[cfg(unix)]
#[test]
fn get_answers_despite_a_hanging_analyzer_and_discloses_the_timeout() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());
    // A wedged rust-analyzer resolved by the query's freshness probe.
    let bin_dir = tempfile::tempdir().unwrap();
    write_hanging_stub(bin_dir.path(), "rust-analyzer");

    let start = Instant::now();
    let out = c10r(dir.path())
        .env("PATH", bin_dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "get", "net::open"])
        .output()
        .unwrap();
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_secs(60),
        "the freshness probe is bounded, not waited on indefinitely: {elapsed:?}"
    );

    assert_eq!(
        out.status.code(),
        Some(0),
        "the query still answers from recorded state; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).expect("the --json answer parses");
    assert!(
        answer["outcome"]["results"].as_array().is_some_and(|r| !r.is_empty()),
        "the answer is intact on standard output: {answer}"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("rust-analyzer") && stderr.contains("did not answer"),
        "the timeout is disclosed on standard error: {stderr}"
    );
}

/// A store at `dir/index.db` for ranked paging: a subject with six direct dependents whose
/// codebase-wide importance differs — `dep05` is used by three further symbols, `dep03` by two,
/// `dep01` by one, and the rest by none — so the ranked distance-1 layer is
/// `dep05, dep03, dep01, dep00, dep02, dep04` (importance descending, identity breaking the ties).
fn build_ranked_dependents_db(dir: &Path) -> PathBuf {
    let db = dir.join("index.db");
    let store = GraphStore::open_or_replace(&db).unwrap();
    put_symbol(&store, "sub", "sub", None);
    for i in 0..6 {
        let name = format!("dep{i:02}");
        put_symbol(&store, &name, &name, None);
        store.insert_edge(EdgeKind::Uses, &ws_id(&name), &ws_id("sub")).unwrap();
    }
    let mut user = 0;
    for (dep, users) in [("dep05", 3), ("dep03", 2), ("dep01", 1)] {
        for _ in 0..users {
            let name = format!("user{user:02}");
            user += 1;
            put_symbol(&store, &name, &name, None);
            store.insert_edge(EdgeKind::Uses, &ws_id(&name), &ws_id(dep)).unwrap();
        }
    }
    support::stamp_metadata(&store, "bound-ws", dir);
    db
}

/// Run a `dependents` trace over the ranked fixture as JSON, with optional extra flags.
fn ranked_trace(dir: &Path, db: &Path, extra: &[&str]) -> std::process::Output {
    let mut cmd = c10r(dir);
    cmd.arg("--db").arg(db).arg("--json");
    cmd.args(["trace", "bound-ws::sub", "--relation", "dependents"]);
    cmd.args(extra);
    cmd.output().unwrap()
}

// _(Ranked ordering: a truncated page holds the head of the ordered sequence)_ — with a result
// limit smaller than the distance-1 layer, the detailed rows are the most important distance-1
// dependents, truncation is disclosed with a continuation, and resuming yields the next rows of
// the ranked sequence with no repeats or omissions.
#[test]
fn ranked_truncated_page_holds_the_most_important_head_and_resumes_without_gaps() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_ranked_dependents_db(dir.path());

    let first = json_answer(&ranked_trace(dir.path(), &db, &["--limit", "3"]));
    assert_eq!(
        dependent_ids(&first),
        vec!["bound-ws::dep05", "bound-ws::dep03", "bound-ws::dep01"],
        "the first page holds the most important distance-1 dependents, most important first"
    );
    assert_eq!(first["page"]["truncated"], true, "the truncation is disclosed: {first}");
    let token = first["page"]["cursor"].as_str().expect("a continuation").to_string();

    let second = json_answer(&ranked_trace(dir.path(), &db, &["--limit", "3", "--cursor", &token]));
    assert_eq!(
        dependent_ids(&second),
        vec!["bound-ws::dep00", "bound-ws::dep02", "bound-ws::dep04"],
        "the resumed page continues the ranked sequence with no repeats or omissions"
    );
}

// _(Dependents order selector: a continuation token binds its ordering)_ — a token issued under
// the ranked (default) ordering presented with `--order unranked` is rejected as a usage error
// rather than resumed against a differently-ordered sequence.
#[test]
fn a_token_issued_under_ranked_is_refused_under_unranked() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_ranked_dependents_db(dir.path());

    let first = json_answer(&ranked_trace(dir.path(), &db, &["--limit", "3"]));
    let token = first["page"]["cursor"].as_str().expect("a continuation").to_string();

    let out = ranked_trace(
        dir.path(),
        &db,
        &["--limit", "3", "--cursor", &token, "--order", "unranked"],
    );
    assert_eq!(
        out.status.code(),
        Some(2),
        "an ordering switch refuses the token as a usage error: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("different query parameters"),
        "the refusal names the identity mismatch: {stderr}"
    );
}

// _(Dependents order selector: unranked ordering on request)_ — `--order unranked` reproduces the
// structural `(distance, kind, identity)` order over the same fixture the ranked default reorders.
#[test]
fn explicit_unranked_reproduces_the_structural_order() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_ranked_dependents_db(dir.path());

    let answer = json_answer(&ranked_trace(dir.path(), &db, &["--order", "unranked", "--limit", "0"]));
    let d1_ids: Vec<String> = dependent_ids(&answer)
        .into_iter()
        .filter(|id| id.contains("::dep"))
        .collect();
    assert_eq!(
        d1_ids,
        (0..6).map(|i| format!("bound-ws::dep{i:02}")).collect::<Vec<_>>(),
        "the unranked distance-1 layer is in identity order"
    );
}

// _(Ordering disclosure: machine answer discloses the ordering in effect)_ — the JSON answer
// carries the single `ordering` field: `ranked` by default, `unranked` on request, and a
// typed-empty dependents answer still carries it.
#[test]
fn json_answers_disclose_the_ordering_in_effect() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_ranked_dependents_db(dir.path());

    let ranked = json_answer(&ranked_trace(dir.path(), &db, &[]));
    assert_eq!(ranked["ordering"], "ranked", "the default is disclosed: {ranked}");

    let unranked = json_answer(&ranked_trace(dir.path(), &db, &["--order", "unranked"]));
    assert_eq!(unranked["ordering"], "unranked", "the request is disclosed: {unranked}");

    // `user00` depends on `dep05` and nothing depends on it, so its dependents answer is
    // typed-empty — and still carries the disclosure.
    let mut cmd = c10r(dir.path());
    cmd.arg("--db").arg(&db).arg("--json");
    cmd.args(["trace", "bound-ws::user00", "--relation", "dependents"]);
    let empty = json_answer(&cmd.output().unwrap());
    assert_eq!(empty["outcome"]["outcome"], "empty", "a typed-empty answer: {empty}");
    assert_eq!(
        empty["ordering"], "ranked",
        "the disclosure survives an empty answer: {empty}"
    );
}

// _(Dependents order selector: an unknown order value is refused naming the valid set)_ — a value
// outside the closed vocabulary is rejected before any traversal, enumerating `ranked` and
// `unranked`.
#[test]
fn an_unknown_order_value_names_the_valid_set() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_ranked_dependents_db(dir.path());

    let out = ranked_trace(dir.path(), &db, &["--order", "bogus"]);
    assert_eq!(out.status.code(), Some(2), "an out-of-set value is a usage error");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("ranked") && stderr.contains("unranked"),
        "the rejection enumerates the valid set: {stderr}"
    );
}

// _(Dependents order selector: the real CLI distinguishes an explicit `--order` from its default)_
// — through the built binary, `trace --relation references --order ranked` is refused as a usage
// error naming where the selector applies, while the same invocation without the flag succeeds:
// the explicit-flag wiring, not just the handler's rejection, is what this pins.
#[test]
fn cli_rejects_explicit_order_on_references_but_not_the_default() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_ranked_dependents_db(dir.path());

    let trace_references = |extra: &[&str]| {
        let mut cmd = c10r(dir.path());
        cmd.arg("--db").arg(&db);
        cmd.args(["trace", "bound-ws::sub", "--relation", "references"]);
        cmd.args(extra);
        cmd.output().unwrap()
    };

    let explicit = trace_references(&["--order", "ranked"]);
    assert_eq!(
        explicit.status.code(),
        Some(2),
        "an explicit --order with references is a usage error: {}",
        String::from_utf8_lossy(&explicit.stderr)
    );
    let stderr = String::from_utf8_lossy(&explicit.stderr);
    assert!(
        stderr.contains("--order") && stderr.contains("references") && stderr.contains("dependents"),
        "the refusal names the flag, the offending relation, and where the selector applies: {stderr}"
    );

    let default = trace_references(&[]);
    assert_eq!(
        default.status.code(),
        Some(0),
        "the defaulted order stays dormant on references: {}",
        String::from_utf8_lossy(&default.stderr)
    );
}

/// Build [`support::grouped_references`] with `resolved` resolved references into `dir/index.db`.
fn build_grouped_db(dir: &Path, resolved: usize) -> PathBuf {
    let db = dir.join("index.db");
    let (index, sources) = support::grouped_references(resolved);
    silent_cartographer::commands::build_from_index(&db, "group-ws", dir, &index, &sources).unwrap();
    db
}

/// `trace target --relation references --limit <limit>` over `db`, plus any `extra` arguments.
fn grouped_references(dir: &Path, db: &Path, limit: &str, extra: &[&str]) -> serde_json::Value {
    json_answer(
        &c10r(dir)
            .arg("--db")
            .arg(db)
            .arg("--json")
            .args(["trace", "target", "--relation", "references", "--limit", limit])
            .args(extra)
            .output()
            .unwrap(),
    )
}

// _(The group is capped at the result limit)_,
// _(The unconfirmed-use group is capped at the result limit)_ — on an answer with resolved references
// and on one with none, each group lists the limit's number, carries the full total, is marked
// truncated, and issues no continuation token.
#[test]
fn both_groups_are_capped_at_the_limit_without_a_token() {
    for resolved in [2, 0] {
        let dir = tempfile::tempdir().unwrap();
        let db = build_grouped_db(dir.path(), resolved);

        let answer = grouped_references(dir.path(), &db, "2", &[]);

        for (group, list) in [("unresolved_calls", "calls"), ("unconfirmed_uses", "uses")] {
            assert_eq!(answer[group][list].as_array().unwrap().len(), 2, "{resolved}: {group}");
            assert_eq!(answer[group]["total"], 3, "{resolved}: {group}");
            assert_eq!(answer[group]["truncated"], true, "{resolved}: {group}");
            assert!(answer[group].get("cursor").is_none(), "{resolved}: {group}");
        }
        assert!(
            answer.get("page").is_none(),
            "{resolved}: only the groups were cut, so the answer issues no token: {answer}"
        );
    }
}

// _(An unbounded answer lists every unresolved call)_
#[test]
fn an_unbounded_answer_lists_every_group_entry() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    // Three unresolved calls from the fixture plus enough more to exceed the default limit of 25.
    let (index, mut sources) = support::grouped_references(2);
    for i in 0..30 {
        sources[0].1.push_str(&format!("fn extra{i}() {{ x.target(); }}\n"));
    }
    silent_cartographer::commands::build_from_index(&db, "group-ws", dir.path(), &index, &sources).unwrap();

    let default = json_answer(
        &c10r(dir.path())
            .arg("--db")
            .arg(&db)
            .arg("--json")
            .args(["trace", "target", "--relation", "references"])
            .output()
            .unwrap(),
    );
    assert_eq!(default["unresolved_calls"]["calls"].as_array().unwrap().len(), 25);
    assert_eq!(default["unresolved_calls"]["total"], 33);
    assert_eq!(default["unresolved_calls"]["truncated"], true);

    let answer = grouped_references(dir.path(), &db, "0", &[]);
    assert_eq!(answer["unresolved_calls"]["calls"].as_array().unwrap().len(), 33);
    assert_eq!(answer["unresolved_calls"]["truncated"], false);
    assert_eq!(answer["unconfirmed_uses"]["uses"].as_array().unwrap().len(), 3);
    assert_eq!(answer["unconfirmed_uses"]["truncated"], false);
}

// _(Every page carries the same group)_ and _(The group does not change the paging counts)_ — the
// page a continuation token resumes carries the same groups as the first, and the paging counts are
// those of the resolved references alone.
#[test]
fn every_page_carries_the_same_groups_and_the_counts_ignore_them() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_grouped_db(dir.path(), 4);

    let first = grouped_references(dir.path(), &db, "2", &[]);
    let token = first["page"]["cursor"].as_str().expect("results remain").to_string();
    let second = grouped_references(dir.path(), &db, "2", &["--cursor", &token]);

    assert_eq!(first["unresolved_calls"], second["unresolved_calls"]);
    assert_eq!(first["unconfirmed_uses"], second["unconfirmed_uses"]);
    assert_eq!(first["unresolved_calls"]["truncated"], true);
    for page in [&first["page"], &second["page"]] {
        assert_eq!(page["returned"], 2);
        assert_eq!(page["total"], 4);
    }
}
