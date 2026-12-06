//! Human-render contract tests: the default rendering is a faithful projection of the same answer the
//! `--json` path serializes — same results in the same order — content-bearing details render as
//! multi-line source text, and no styling ever reaches a redirected stream or the machine answer.
//!
//! These drive the built `c10r` binary so the rendered bytes are observed exactly as a caller sees
//! them (test processes are not attached to a terminal, so the default `--color=auto` renders plain).

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use silent_cartographer::graph::store::{EdgeKind, GraphStore, OccurrenceRow, PersistedClass, SymbolRow};
use silent_cartographer::identity::CanonicalId;

/// Build the exemplar Rust fixture into a store at `dir/index.db` and return its path.
fn build_fixture_db(dir: &Path) -> PathBuf {
    support::build_fixture_db(dir, "render-ws")
}

/// A fresh invocation of the built binary (never the ambient `c10r` on `PATH`), run in an empty
/// directory so freshness scanning stays cheap and deterministic.
fn c10r(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_c10r"));
    cmd.current_dir(dir);
    cmd
}

/// Write an executable `rust-analyzer` stub into `dir`, answering `--version` with `version` and
/// failing any other invocation.
///
/// A query resolves `rust-analyzer` from `PATH` with no way to redirect it explicitly, so a test that
/// needs a fresh answer under a fixed analyzer version puts this stub ahead of the ambient `PATH`
/// (see [`prepend_to_path`]) rather than depending on whichever `rust-analyzer` — if any — happens to
/// be installed on the host running the suite.
#[cfg(unix)]
fn write_rust_analyzer_stub(dir: &Path, version: &str) {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join("rust-analyzer");
    std::fs::write(
        &path,
        format!("#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo \"{version}\"\n  exit 0\nfi\nexit 1\n"),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).unwrap();
}

/// `PATH` with `dir` prepended to the inherited `PATH`, so a stub written into `dir` shadows any
/// same-named tool already on `PATH`.
#[cfg(unix)]
fn prepend_to_path(dir: &Path) -> std::ffi::OsString {
    let mut path = std::ffi::OsString::from(dir);
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    path
}

// _(Source-faithful content rendering: body renders as source)_ — a multi-line body is shown as
// multi-line source text, not an escaped single-line scalar.
#[test]
fn multi_line_body_renders_as_multi_line_source() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "net::open", "--detail", "body"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);

    // The body's own source lines appear verbatim, on separate physical lines.
    assert!(
        stdout.contains("pub fn open() -> Client {"),
        "the body opening line: {stdout}"
    );
    assert!(
        stdout.contains("        let c = Client;"),
        "an interior body line: {stdout}"
    );
    // Not a Debug/JSON-escaped single-line scalar: no literal backslash-n sequence stands in for the
    // real newlines, and the body genuinely spans several physical lines.
    assert!(
        !stdout.contains("\\n"),
        "the body is not escaped into one line: {stdout}"
    );
    assert!(
        stdout.lines().count() >= 5,
        "the body renders across multiple physical lines: {stdout}"
    );
}

// _(Answers report locations as line and column)_ — `get` at location detail names the symbol's
// start as `path:line:column` by default, and its start and end byte offsets under `--position byte`.
#[test]
fn get_renders_line_and_column_by_default_and_byte_offsets_on_request() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());
    let get = |extra: &[&str]| {
        let out = c10r(dir.path())
            .arg("--db")
            .arg(&db)
            .args(extra)
            .args(["get", "net::Client::connect"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    // `pub fn connect(&self) {}` is the fourth line of the fixture, indented eight columns.
    let start = support::SOURCE.find("pub fn connect").unwrap();
    let end = start + "pub fn connect(&self) {}".len();
    let by_line = get(&[]);
    assert!(
        by_line.lines().any(|l| l.trim() == format!("{}:4:16", support::DOC)),
        "the default rendering names line and column: {by_line}"
    );
    let by_byte = get(&["--position", "byte"]);
    assert!(
        by_byte
            .lines()
            .any(|l| l.trim() == format!("{}:{start}-{end}", support::DOC)),
        "the byte unit names the byte span: {by_byte}"
    );
}

/// The output of `get <reference> --detail location` against `db`, as JSON or as the human rendering.
fn get_location(dir: &Path, db: &Path, reference: &str, json: bool) -> String {
    let mut command = c10r(dir);
    command.arg("--db").arg(db);
    if json {
        command.arg("--json");
    }
    let out = command
        .args(["get", reference, "--detail", "location"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

// _(The default human rendering names line and column)_ — a symbol whose name starts after column 1
// is named at its name.
#[test]
fn the_default_rendering_names_the_line_and_column_of_the_name() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());
    let start = support::SOURCE.find("open").unwrap();
    let (line, column) = support::line_col(support::SOURCE, start);
    let human = get_location(dir.path(), &db, "net::open", false);
    assert!(
        human
            .lines()
            .any(|l| l.trim() == format!("{}:{}:{}", support::DOC, line + 1, column + 1)),
        "the rendering names the line and column of the name: {human}"
    );
}

// _(An attributed symbol's location covers its span and names its name)_ — the span starts at the
// attribute, the location carries the position of the name, and the rendering names the name.
#[test]
fn an_attributed_symbols_location_covers_its_span_and_names_its_name() {
    use silent_cartographer::graph::syntax::Language;
    use silent_cartographer::identity::SegmentKind;
    use silent_cartographer::semantic::model::SymbolKind;

    let source = "#[derive(Parser)]\npub struct Opts {\n    pub verbose: bool,\n}\n";
    let segments: &[(&str, SegmentKind)] = &[("Opts", SegmentKind::Type)];
    let decls = [support::Decl {
        segments,
        kind: SymbolKind::Type,
        within: "pub struct Opts",
    }];
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let index = support::declared_index(Language::Rust, "src/opts.rs", source, &decls);
    silent_cartographer::commands::build_from_index(
        &db,
        "test-ws",
        dir.path(),
        &index,
        &[("src/opts.rs".to_string(), source.to_string())],
    )
    .unwrap();
    let id = support::decl_id(segments);

    let json: serde_json::Value = serde_json::from_str(&get_location(dir.path(), &db, id.as_str(), true)).unwrap();
    let location = &json["outcome"]["results"][0]["payload"]["location"];
    assert_eq!(location["span_start"], 0, "{json}");
    let name_start = source.find("Opts").unwrap();
    assert_eq!(
        location["name"],
        serde_json::json!({
            "span_start": name_start,
            "span_end": name_start + "Opts".len(),
            "start_line": 2,
            "start_column": 12,
            "end_line": 2,
            "end_column": 16,
        }),
        "{json}"
    );

    let human = get_location(dir.path(), &db, id.as_str(), false);
    assert!(
        human.lines().any(|l| l.trim() == "src/opts.rs:2:12"),
        "the rendering names the line and column of Opts: {human}"
    );
}

// _(A decorated function's location names its name)_ — under each Python indexer, the rendering
// names the `def` line, not the decorator's.
#[test]
fn a_decorated_functions_location_names_its_name() {
    for file in ["index.scip", "ty-scip.scip"] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.db");
        silent_cartographer::commands::build_from_index(
            &db,
            "test-ws",
            dir.path(),
            &support::declaration_spans_python_index_from(file),
            &support::declaration_spans_python_sources(),
        )
        .unwrap();
        let human = get_location(dir.path(), &db, "test-ws::declaration-spans::pkg::handlers::run", false);
        // `def run(request):` follows the decorator on the next line; the name starts at column 5.
        assert!(
            human.lines().any(|l| l.trim() == "pkg/handlers.py:21:5"),
            "{file}: the rendering names the line and column of `run`: {human}"
        );
    }
}

/// The `canonical_id` of each result in a `--json` answer, in serialized order.
fn json_result_ids(stdout: &[u8]) -> Vec<String> {
    let answer: serde_json::Value = serde_json::from_slice(stdout).expect("the --json answer parses");
    answer["outcome"]["results"]
        .as_array()
        .expect("a found result set")
        .iter()
        .map(|r| r["canonical_id"].as_str().expect("a canonical_id").to_string())
        .collect()
}

// _(Output stream discipline: human render matches the JSON answer)_ — the same query rendered with
// `--json` and with the default human render presents the same results in the same order.
#[test]
fn human_and_json_present_the_same_results_in_the_same_order() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let query = ["trace", "net::Client", "--relation", "contains"];

    let json = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .args(query)
        .output()
        .unwrap();
    let human = c10r(dir.path()).arg("--db").arg(&db).args(query).output().unwrap();

    let ids = json_result_ids(&json.stdout);
    assert!(ids.len() >= 2, "the query returns several results: {ids:?}");

    let human_text = String::from_utf8_lossy(&human.stdout);
    // A result row is a two-space-indented line led by its identity; the identities in row order equal
    // the JSON list element by element, so no row is missing, extra, duplicated, or reordered.
    let human_ids: Vec<&str> = human_text
        .lines()
        .filter(|l| l.starts_with("  ") && !l[2..].starts_with(' '))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    assert_eq!(human_ids, ids, "human rows differ from the JSON results: {human_text}");
}

// _(Output stream discipline: human render matches the JSON answer)_ — the results header counts the
// rows, reading "1 result" for one and "N results" for several.
#[test]
fn the_results_header_counts_rows_in_singular_and_plural() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());
    let json = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "trace", "net::Client", "--relation", "contains"])
        .output()
        .unwrap();
    let count = json_result_ids(&json.stdout).len();
    assert!(count >= 2, "the plural case needs several results: {count}");
    let plural = human_trace(dir.path(), &db, "net::Client", "contains", &[]);
    assert!(
        plural.lines().any(|l| l == format!("{count} results")),
        "the header counts {count} results: {plural}"
    );

    let dir = tempfile::tempdir().unwrap();
    let db = build_unresolved_calls_python_db(dir.path());
    let singular = human_trace(dir.path(), &db, "fetch", "references", &[]);
    assert!(
        singular.lines().any(|l| l == "1 result"),
        "the header reads `1 result`: {singular}"
    );
}

// _(Source-faithful content rendering: no styling to a redirected stream)_ — piped (non-terminal)
// output carries no color/styling control sequences under the default `--color=auto`.
#[test]
fn piped_output_carries_no_styling() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "net::open", "--detail", "body"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains('\u{1b}'),
        "piped output carries no ANSI escape sequences: {stdout:?}"
    );
}

// _(Source-faithful content rendering: styling is structural only)_ — under `--color=always`, which
// forces styling even piped, ANSI escapes land on structural lines (the header, the symbol identity
// line) and never inside the source text: the source block always stays plain.
#[test]
fn forced_styling_marks_structure_but_never_source_text() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--color", "always", "get", "net::open", "--detail", "body"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);

    let styled_lines: Vec<&str> = stdout.lines().filter(|l| l.contains('\u{1b}')).collect();
    assert!(
        !styled_lines.is_empty(),
        "--color=always styles the structural lines even when piped: {stdout:?}"
    );
    // Every styled line is structural — the header or the symbol identity line — never source text.
    for line in &styled_lines {
        assert!(
            line.contains("rust-analyzer") || line.contains("net::open"),
            "only structural lines carry styling: {line:?}"
        );
    }
    // The body's own source lines are present and carry no escapes.
    for source_line in ["pub fn open() -> Client {", "        let c = Client;"] {
        let line = stdout
            .lines()
            .find(|l| l.contains(source_line))
            .unwrap_or_else(|| panic!("the body line {source_line:?} renders: {stdout}"));
        assert!(!line.contains('\u{1b}'), "source text carries no styling: {line:?}");
    }
}

// _(Source-faithful content rendering: no styling under JSON)_ — the machine answer carries no color
// or styling control sequences, even when styling is forced.
#[test]
fn json_output_carries_no_styling() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--color", "always", "--json", "get", "net::open", "--detail", "body"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains('\u{1b}'),
        "the --json answer carries no ANSI escape sequences: {stdout:?}"
    );
}

// Source-faithful content rendering — the sanitization clause: structural fields render safe,
// content and JSON render verbatim.

/// The hostile symbol's clean canonical identity — used to address it directly, so a test does not
/// depend on passing raw control bytes through argv.
const HOSTILE_ID: &str = "hostile-ws::evil";
/// The clean identity of the symbol that `contains` the hostile one, for the `trace` sanitization test.
const CONTAINER_ID: &str = "hostile-ws::container";
/// A `display_name` carrying the terminal-control injection payloads: an ESC-introduced ANSI escape
/// sequence, a C1 CSI (U+009B — a one-character control-sequence introducer that C1-honoring
/// terminals execute with no ESC byte), and a bidirectional override (U+202E, the Trojan-Source
/// display-spoofing class).
const HOSTILE_NAME: &str = "evil\x1b[31m\u{9b}31m\u{202e}name";
/// A `document_path` carrying an ANSI escape sequence and a raw newline — the newline is the row-
/// forging payload a structural field must never let through, since a row-bearing answer is one line
/// per result.
const HOSTILE_DOC: &str = "src/evil\x1b[31m\ninjected.rs";
/// Body/signature/interface tier text carrying an ANSI escape, a C1 CSI, and a bidirectional
/// override alongside a raw newline, to prove content sanitization neutralizes all three
/// terminal-control classes while the source text's own line break survives.
const HOSTILE_BODY: &str = "line one\x1b[31m\u{9b}31m\u{202e}\nline two";

/// A store at `dir/index.db` holding one in-workspace symbol whose `display_name`, `document_path`,
/// and content text all carry terminal-control bytes, inserted directly through the store API (bypassing
/// ingest/join, which is irrelevant to rendering), plus a clean container symbol that `contains` it —
/// so a `trace --relation contains` row projects the hostile fields too.
fn build_hostile_db(dir: &Path) -> PathBuf {
    let db = dir.join("index.db");
    let store = GraphStore::open_or_replace(&db).unwrap();
    store
        .insert_symbol(&SymbolRow {
            canonical_id: CanonicalId::from_raw(HOSTILE_ID.to_string()),
            display_name: HOSTILE_NAME.to_string(),
            kind: "function".to_string(),
            class: PersistedClass::InWorkspace,
            document_path: Some(HOSTILE_DOC.to_string()),
            span: Some((0, 4)),
            line_column: None,
            header_end: None,
            span_text: Some(HOSTILE_BODY.to_string()),
            signature_text: Some(HOSTILE_BODY.to_string()),
            interface_text: Some(HOSTILE_BODY.to_string()),
            duplicated: false,
            test_rule: None,
        })
        .unwrap();
    store
        .insert_symbol(&SymbolRow {
            canonical_id: CanonicalId::from_raw(CONTAINER_ID.to_string()),
            display_name: "container".to_string(),
            kind: "type".to_string(),
            class: PersistedClass::InWorkspace,
            document_path: Some("src/container.rs".to_string()),
            span: Some((0, 1)),
            line_column: None,
            header_end: None,
            span_text: None,
            signature_text: None,
            interface_text: None,
            duplicated: false,
            test_rule: None,
        })
        .unwrap();
    store
        .insert_edge(
            EdgeKind::Contains,
            &CanonicalId::from_raw(CONTAINER_ID.to_string()),
            &CanonicalId::from_raw(HOSTILE_ID.to_string()),
        )
        .unwrap();
    // A reference site of the hostile symbol itself, attributed to the hostile symbol's own
    // declaration — so a `trace --relation references` row projects both the hostile structural
    // fields (subject identity, location) and, at a content-bearing detail, the hostile content text.
    store
        .insert_occurrence(&OccurrenceRow {
            symbol_id: CanonicalId::from_raw(HOSTILE_ID.to_string()),
            document_path: HOSTILE_DOC.to_string(),
            span: (0, 4),
            line_column: None,
            role: "reference".to_string(),
            rule: "exact".to_string(),
            enclosing_id: Some(CanonicalId::from_raw(HOSTILE_ID.to_string())),
            locality: None,
        })
        .unwrap();
    support::stamp_fresh_metadata(&store, "hostile-ws", dir);
    db
}

// _(Source-faithful content rendering: `get` structural output)_ — a `get` at `location` detail (header
// plus identity plus location line — no content) renders no ANSI escape and no forged extra row: the
// hostile display name's escape and the hostile document path's raw newline are both replaced.
#[cfg(unix)]
#[test]
fn get_sanitizes_hostile_name_and_path_in_structural_output() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_hostile_db(dir.path());
    write_rust_analyzer_stub(dir.path(), &support::provenance().analyzer_version);

    let out = c10r(dir.path())
        .env("PATH", prepend_to_path(dir.path()))
        .arg("--db")
        .arg(&db)
        .args(["get", HOSTILE_ID, "--detail", "location"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains('\u{1b}'),
        "no ANSI escape reaches structural output: {stdout:?}"
    );
    assert!(
        !stdout.contains('\u{9b}'),
        "no C1 CSI reaches structural output: {stdout:?}"
    );
    assert!(
        !stdout.contains('\u{202e}'),
        "no bidirectional override reaches structural output: {stdout:?}"
    );
    assert!(!stdout.contains("stale"), "the answer is fresh: {stdout:?}");
    // header line + identity line + location line: the raw newline in the hostile path did not forge
    // a fourth line.
    assert_eq!(
        stdout.lines().count(),
        3,
        "the embedded newline forges no extra row: {stdout:?}"
    );
}

// _(Source-faithful content rendering: `find` and `trace` row output)_ — a row-bearing answer over the
// hostile symbol renders no ANSI escape and no forged row in either command.
#[cfg(unix)]
#[test]
fn find_and_trace_sanitize_hostile_rows() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_hostile_db(dir.path());
    write_rust_analyzer_stub(dir.path(), &support::provenance().analyzer_version);

    let find_out = c10r(dir.path())
        .env("PATH", prepend_to_path(dir.path()))
        .arg("--db")
        .arg(&db)
        .args(["find", "evil"])
        .output()
        .unwrap();
    assert_eq!(find_out.status.code(), Some(0));
    let find_stdout = String::from_utf8_lossy(&find_out.stdout);
    assert!(
        !find_stdout.contains('\u{1b}'),
        "find carries no ANSI escape: {find_stdout:?}"
    );
    assert!(
        !find_stdout.contains('\u{9b}') && !find_stdout.contains('\u{202e}'),
        "find carries no C1 CSI and no bidirectional override: {find_stdout:?}"
    );
    assert!(!find_stdout.contains("stale"), "the answer is fresh: {find_stdout:?}");
    // header line + "N results" line + one row: the embedded newline forges no extra row.
    assert_eq!(find_stdout.lines().count(), 3, "no forged row: {find_stdout:?}");

    let trace_out = c10r(dir.path())
        .env("PATH", prepend_to_path(dir.path()))
        .arg("--db")
        .arg(&db)
        .args(["trace", CONTAINER_ID, "--relation", "contains"])
        .output()
        .unwrap();
    assert_eq!(
        trace_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&trace_out.stderr)
    );
    let trace_stdout = String::from_utf8_lossy(&trace_out.stdout);
    assert!(
        !trace_stdout.contains('\u{1b}'),
        "trace carries no ANSI escape: {trace_stdout:?}"
    );
    assert!(
        !trace_stdout.contains('\u{9b}') && !trace_stdout.contains('\u{202e}'),
        "trace carries no C1 CSI and no bidirectional override: {trace_stdout:?}"
    );
    assert!(!trace_stdout.contains("stale"), "the answer is fresh: {trace_stdout:?}");
    // header line + "N results" line + one row (with its `at <path:span>` location suffix): the
    // embedded newline in the hostile document path forges no extra row.
    assert_eq!(trace_stdout.lines().count(), 3, "no forged row: {trace_stdout:?}");
    assert!(
        trace_stdout.contains(" at "),
        "the symbol row still names its (sanitized) location: {trace_stdout:?}"
    );
}

// _(Source-faithful content rendering: `--json` stays byte-exact)_ — the machine answer is exempt: the
// hostile name and path round-trip exactly through JSON's own escaping, never lossily substituted.
#[test]
fn json_output_preserves_the_hostile_name_and_path_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_hostile_db(dir.path());

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "get", HOSTILE_ID, "--detail", "location"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).expect("the --json answer parses");
    let result = &answer["outcome"]["results"][0];
    assert_eq!(
        result["symbol"]["name"], HOSTILE_NAME,
        "the hostile display name round-trips byte-exactly: {result}"
    );
    assert_eq!(
        result["payload"]["location"]["document_path"], HOSTILE_DOC,
        "the hostile document path round-trips byte-exactly: {result}"
    );
}

// _(Source-faithful content rendering: content is not a terminal-injection vector)_ —
// a content-bearing detail (signature/interface/body) renders its source text with its own newline
// preserved, but the terminal-control class embedded in it is made visible as a replacement character
// so verbatim source cannot command the reader's terminal. The machine (`--json`) answer stays
// byte-exact.
#[test]
fn body_content_sanitizes_terminal_controls_but_json_round_trips_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_hostile_db(dir.path());

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", HOSTILE_ID, "--detail", "body"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    // The escape byte in the body is neutralized to a replacement character, never executed.
    assert!(
        !stdout.contains('\u{1b}'),
        "the body's ANSI escape is made visible, not executed: {stdout:?}"
    );
    assert!(
        !stdout.contains('\u{9b}') && !stdout.contains('\u{202e}'),
        "the body's C1 CSI and bidirectional override are neutralized too: {stdout:?}"
    );
    assert!(
        stdout.contains('\u{FFFD}'),
        "the neutralized control renders as a replacement character: {stdout:?}"
    );
    // The source text and its own newline survive: the body still reads as its two lines.
    assert!(
        stdout.contains("line one") && stdout.contains("line two"),
        "the source text itself is preserved: {stdout:?}"
    );

    // The machine answer is exempt: the hostile body round-trips byte-exactly through JSON's escaping.
    let json = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "get", HOSTILE_ID, "--detail", "body"])
        .output()
        .unwrap();
    assert_eq!(json.status.code(), Some(0));
    let answer: serde_json::Value = serde_json::from_slice(&json.stdout).expect("the --json answer parses");
    assert_eq!(
        answer["outcome"]["results"][0]["payload"]["body"], HOSTILE_BODY,
        "the hostile body round-trips byte-exactly under --json: {answer}"
    );
}

/// A store at `dir/index.db` holding one in-workspace symbol whose body is a CRLF-terminated source
/// block carrying no injection-hazard characters, to prove content sanitization leaves `\r` intact.
fn build_crlf_db(dir: &Path) -> PathBuf {
    let db = dir.join("index.db");
    let store = GraphStore::open_or_replace(&db).unwrap();
    store
        .insert_symbol(&SymbolRow {
            canonical_id: CanonicalId::from_raw("crlf-ws::win".to_string()),
            display_name: "win".to_string(),
            kind: "function".to_string(),
            class: PersistedClass::InWorkspace,
            document_path: Some("src/win.rs".to_string()),
            span: Some((0, 4)),
            line_column: None,
            header_end: None,
            span_text: Some("line one\r\nline two\r\n".to_string()),
            signature_text: None,
            interface_text: None,
            duplicated: false,
            test_rule: None,
        })
        .unwrap();
    support::stamp_metadata(&store, "crlf-ws", dir);
    db
}

// _(Source-faithful content rendering: CRLF source survives)_ — a CRLF-terminated body renders with no
// replacement characters: `\r`, like `\n` and `\t`, is exempt from content sanitization, so a
// Windows-line-ending source file does not sprout replacement characters.
#[test]
fn crlf_body_renders_without_replacement_characters() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_crlf_db(dir.path());

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "crlf-ws::win", "--detail", "body"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains('\u{FFFD}'),
        "a CRLF source body sprouts no replacement characters: {stdout:?}"
    );
    assert!(
        stdout.contains('\r'),
        "the carriage return is preserved verbatim: {stdout:?}"
    );
}

// _(Source-faithful content rendering: `references` row human output)_ — a `references` row over the
// hostile symbol (added by `build_hostile_db` as its own reference site) renders no raw terminal
// control at the default (no-content) detail, with no forged row from the hostile document path's
// embedded newline; at a content-bearing detail the row's projected content — carrying all three
// injection classes (ANSI escape, C1 CSI, bidirectional override) — renders neutralized to
// replacement characters while the machine answer round-trips the same content byte-exactly.
#[cfg(unix)]
#[test]
fn references_rows_sanitize_hostile_fields_in_human_output() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_hostile_db(dir.path());
    write_rust_analyzer_stub(dir.path(), &support::provenance().analyzer_version);

    let out = c10r(dir.path())
        .env("PATH", prepend_to_path(dir.path()))
        .arg("--db")
        .arg(&db)
        .args(["trace", HOSTILE_ID, "--relation", "references"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains('\u{1b}') && !stdout.contains('\u{9b}') && !stdout.contains('\u{202e}'),
        "no raw terminal control reaches the references row: {stdout:?}"
    );
    assert!(!stdout.contains("stale"), "the answer is fresh: {stdout:?}");
    // header + "N results" + one row: the hostile document path's embedded newline forges no extra
    // row.
    assert_eq!(stdout.lines().count(), 3, "no forged row: {stdout:?}");

    // At signature detail, the row's projected content — the hostile symbol's own signature tier,
    // attributed as the reference site's enclosing declaration — carries all three control classes,
    // neutralized in the human render.
    let human = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["trace", HOSTILE_ID, "--relation", "references", "--detail", "signature"])
        .output()
        .unwrap();
    assert_eq!(
        human.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&human.stderr)
    );
    let human_stdout = String::from_utf8_lossy(&human.stdout);
    assert!(
        !human_stdout.contains('\u{1b}') && !human_stdout.contains('\u{9b}') && !human_stdout.contains('\u{202e}'),
        "no raw terminal control reaches the signature-detail row: {human_stdout:?}"
    );
    assert!(
        human_stdout.contains('\u{FFFD}'),
        "the neutralized controls render as replacement characters: {human_stdout:?}"
    );

    // The machine answer stays byte-exact.
    let json = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args([
            "--json",
            "trace",
            HOSTILE_ID,
            "--relation",
            "references",
            "--detail",
            "signature",
        ])
        .output()
        .unwrap();
    assert_eq!(json.status.code(), Some(0));
    let answer: serde_json::Value = serde_json::from_slice(&json.stdout).expect("the --json answer parses");
    assert_eq!(
        answer["outcome"]["results"][0]["content"], HOSTILE_BODY,
        "the hostile content round-trips byte-exactly under --json: {answer}"
    );
}

/// A hostile shortname carrying an ANSI escape and a raw newline, shared by two distinct symbols so
/// resolving it is ambiguous — the newline is the same row-forging payload a candidate line must not
/// let through.
const AMBIGUOUS_HOSTILE_NAME: &str = "dup\x1b[31m\ninjected";

/// A store at `dir/index.db` holding two in-workspace symbols that share [`AMBIGUOUS_HOSTILE_NAME`]
/// as their display name, so resolving it by shortname is ambiguous.
fn build_ambiguous_hostile_db(dir: &Path) -> PathBuf {
    let db = dir.join("index.db");
    let store = GraphStore::open_or_replace(&db).unwrap();
    for suffix in ["a", "b"] {
        store
            .insert_symbol(&SymbolRow {
                canonical_id: CanonicalId::from_raw(format!("hostile-ws::dup_{suffix}")),
                display_name: AMBIGUOUS_HOSTILE_NAME.to_string(),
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
    support::stamp_fresh_metadata(&store, "hostile-ws", dir);
    db
}

// _(Source-faithful content rendering: ambiguous candidate lines sanitize hostile names)_ — two
// symbols sharing a hostile shortname resolve ambiguously; the human candidate list carries no raw
// terminal control and the embedded newline forges no extra candidate row.
#[cfg(unix)]
#[test]
fn ambiguous_candidate_lines_sanitize_hostile_names() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_ambiguous_hostile_db(dir.path());
    write_rust_analyzer_stub(dir.path(), &support::provenance().analyzer_version);

    let out = c10r(dir.path())
        .env("PATH", prepend_to_path(dir.path()))
        .arg("--db")
        .arg(&db)
        .arg("get")
        .arg(AMBIGUOUS_HOSTILE_NAME)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains('\u{1b}'),
        "no ANSI escape reaches the candidate list: {stdout:?}"
    );
    assert!(!stdout.contains("stale"), "the answer is fresh: {stdout:?}");
    // header + "ambiguous: 2 candidates" + one line per candidate: the embedded newline in the shared
    // hostile display name forges no extra candidate row.
    assert_eq!(
        stdout.lines().count(),
        4,
        "the embedded newline forges no extra candidate row: {stdout:?}"
    );
}

/// A store at `dir/index.db` where `covered` is referenced from a test-classified case and
/// `uncovered` only from a production caller, for the `tests`-relation render scenarios.
fn build_tests_render_db(dir: &Path) -> PathBuf {
    let db = dir.join("index.db");
    let store = GraphStore::open_or_replace(&db).unwrap();
    let symbol = |name: &str, span: (usize, usize), test_rule: Option<&str>| SymbolRow {
        canonical_id: CanonicalId::from_raw(format!("tests-ws::{name}")),
        display_name: name.to_string(),
        kind: "function".to_string(),
        class: PersistedClass::InWorkspace,
        document_path: Some("m.rs".to_string()),
        span: Some(span),
        line_column: None,
        header_end: None,
        span_text: None,
        signature_text: None,
        interface_text: None,
        duplicated: false,
        test_rule: test_rule.map(str::to_string),
    };
    store.insert_symbol(&symbol("covered", (0, 10), None)).unwrap();
    store.insert_symbol(&symbol("uncovered", (20, 30), None)).unwrap();
    store
        .insert_symbol(&symbol("tcase", (40, 60), Some("test_attribute")))
        .unwrap();
    store.insert_symbol(&symbol("prod", (80, 100), None)).unwrap();
    let reference = |subject: &str, span: (usize, usize), enclosing: &str| OccurrenceRow {
        symbol_id: CanonicalId::from_raw(format!("tests-ws::{subject}")),
        document_path: "m.rs".to_string(),
        span,
        line_column: None,
        role: "reference".to_string(),
        rule: "exact".to_string(),
        enclosing_id: Some(CanonicalId::from_raw(format!("tests-ws::{enclosing}"))),
        locality: None,
    };
    store
        .insert_occurrence(&reference("covered", (45, 52), "tcase"))
        .unwrap();
    store
        .insert_occurrence(&reference("uncovered", (85, 94), "prod"))
        .unwrap();
    support::stamp_metadata(&store, "tests-ws", dir);
    db
}

// _(Scenario: Human render carries the marker)_ — the rendered `tests` answer states that the
// results are convention-classified test code, not resolved semantic fact.
#[test]
fn tests_render_states_convention_classification() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_tests_render_db(dir.path());

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["trace", "covered", "--relation", "tests"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("convention-classified test code, not resolved semantic fact"),
        "the rendering names the heuristic grade: {stdout}"
    );
    assert!(
        stdout.contains("tests-ws::tcase"),
        "the test-classified site renders: {stdout}"
    );
}

// _(Scenario: Empty human render states scoped absence)_ — the rendered empty `tests` answer
// presents the result as no convention-classified test reference found, never as proof that nothing
// tests the subject.
#[test]
fn empty_tests_render_states_scoped_absence() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_tests_render_db(dir.path());

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["trace", "uncovered", "--relation", "tests"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "a typed absence is a success, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("no convention-classified test reference found"),
        "the absence is scoped to the classification: {stdout}"
    );
    assert!(
        stdout.contains("not proof that nothing tests the subject"),
        "the absence never overclaims: {stdout}"
    );
}

// _(Scenario: An empty tests answer states what it cannot see)_ — the empty `tests` line names the
// cases the convention cannot see and makes no definite claim.
#[test]
fn empty_tests_render_names_the_unseen_cases() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_tests_render_db(dir.path());

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["trace", "uncovered", "--relation", "tests"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(
            "calls by frameworks, implicit calls such as constructors and operators, and lookups by string are not seen"
        ),
        "the empty line names the unseen cases: {stdout}"
    );
    assert!(!stdout.contains("definite"), "no definite claim: {stdout}");
}

/// A store at `dir/index.db` holding a subject and one dependent whose `display_name` and
/// `document_path` carry terminal-control bytes, connected by a `uses` edge, so a `dependents`
/// impact answer's detail row and summary project the hostile fields.
fn build_hostile_dependents_db(dir: &Path) -> PathBuf {
    let db = dir.join("index.db");
    let store = GraphStore::open_or_replace(&db).unwrap();
    store
        .insert_symbol(&SymbolRow {
            canonical_id: CanonicalId::from_raw("hostile-ws::subject".to_string()),
            display_name: "subject".to_string(),
            kind: "function".to_string(),
            class: PersistedClass::InWorkspace,
            document_path: Some("src/subject.rs".to_string()),
            span: Some((0, 1)),
            line_column: None,
            header_end: None,
            span_text: None,
            signature_text: None,
            interface_text: None,
            duplicated: false,
            test_rule: None,
        })
        .unwrap();
    store
        .insert_symbol(&SymbolRow {
            canonical_id: CanonicalId::from_raw(HOSTILE_ID.to_string()),
            display_name: HOSTILE_NAME.to_string(),
            kind: "function".to_string(),
            class: PersistedClass::InWorkspace,
            document_path: Some(HOSTILE_DOC.to_string()),
            span: Some((0, 4)),
            line_column: None,
            header_end: None,
            span_text: Some(HOSTILE_BODY.to_string()),
            signature_text: Some(HOSTILE_BODY.to_string()),
            interface_text: Some(HOSTILE_BODY.to_string()),
            duplicated: false,
            test_rule: None,
        })
        .unwrap();
    store
        .insert_edge(
            EdgeKind::Uses,
            &CanonicalId::from_raw(HOSTILE_ID.to_string()),
            &CanonicalId::from_raw("hostile-ws::subject".to_string()),
        )
        .unwrap();
    support::stamp_fresh_metadata(&store, "hostile-ws", dir);
    db
}

// _(Source-faithful content rendering: dependents rows sanitize hostile fields)_ — a dependent
// symbol's hostile display name and document path render sanitized in the human `dependents`
// rendering: the summary and the detail row carry no raw terminal control, and the hostile path's
// embedded newline forges no extra row.
#[cfg(unix)]
#[test]
fn dependents_rows_render_sanitized_in_human_output() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_hostile_dependents_db(dir.path());
    write_rust_analyzer_stub(dir.path(), &support::provenance().analyzer_version);

    let out = c10r(dir.path())
        .env("PATH", prepend_to_path(dir.path()))
        .arg("--db")
        .arg(&db)
        .args(["trace", "hostile-ws::subject", "--relation", "dependents"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains('\u{1b}') && !stdout.contains('\u{9b}') && !stdout.contains('\u{202e}'),
        "no raw terminal control reaches the dependents rendering: {stdout:?}"
    );
    assert!(!stdout.contains("stale"), "the answer is fresh: {stdout:?}");
    // header + ranked-ordering note + summary line + "1 detailed" + one row: the hostile path's
    // embedded newline forges no extra row.
    assert_eq!(stdout.lines().count(), 5, "no forged row: {stdout:?}");
}

// _(Ordering disclosure: human render states the heuristic — and only for ranked)_ — the human
// `dependents` rendering carries the structural-importance-heuristic note under the ranked
// (default) ordering and carries no heuristic presentation under `--order unranked`; the note is a
// render-only line, never a JSON field.
#[test]
fn ranked_note_renders_for_ranked_answers_only() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_hostile_dependents_db(dir.path());
    let note = "ordered by a structural importance heuristic";

    let trace = |extra: &[&str]| -> String {
        let mut cmd = c10r(dir.path());
        cmd.arg("--db").arg(&db);
        cmd.args(["trace", "hostile-ws::subject", "--relation", "dependents"]);
        cmd.args(extra);
        let out = cmd.output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    let ranked = trace(&[]);
    assert!(ranked.contains(note), "the ranked render carries the note: {ranked}");

    let unranked = trace(&["--order", "unranked"]);
    assert!(
        unranked.find(note).is_none() && unranked.to_lowercase().find("heuristic").is_none(),
        "the unranked render is not presented as heuristic: {unranked}"
    );

    let json = trace(&["--json"]);
    assert!(
        json.find(note).is_none(),
        "the note is a render line, not a machine field: {json}"
    );
}

/// Build `index` and `sources` into `dir/index.db` under a workspace named `ws`.
fn build_db(
    dir: &Path,
    ws: &str,
    index: &silent_cartographer::semantic::model::ExtractedIndex,
    sources: &[(String, String)],
) -> PathBuf {
    let db = dir.join("index.db");
    silent_cartographer::commands::build_from_index(&db, ws, dir, index, sources).unwrap();
    db
}

/// A one-document Rust index whose only symbol is a function `name` with the given occurrence.
fn function_index(
    name: &str,
    range: silent_cartographer::semantic::model::SourceRange,
    role: silent_cartographer::semantic::model::OccurrenceRole,
) -> silent_cartographer::semantic::model::ExtractedIndex {
    use silent_cartographer::identity::SegmentKind;
    use silent_cartographer::semantic::model::{SymbolClass, SymbolKind};

    let symbol = support::one_occ_symbol(
        "c",
        &[(name, SegmentKind::Term)],
        SymbolKind::Function,
        SymbolClass::InWorkspace,
        "m.rs",
        range,
        role,
    );
    support::one_doc_index("m.rs", vec![symbol])
}

/// A store holding one function, `lonely`, that nothing references, depends on, or imports.
fn build_lonely_db(dir: &Path) -> PathBuf {
    use silent_cartographer::semantic::model::{OccurrenceRole, SourceRange};

    build_db(
        dir,
        "lonely-ws",
        &function_index("lonely", SourceRange::new(0, 3, 0, 9), OccurrenceRole::Definition),
        &[("m.rs".to_string(), "fn lonely() {}\n".to_string())],
    )
}

/// The human rendering of `trace <subject> --relation <relation>` over `db`, asserting success.
fn human_trace(dir: &Path, db: &Path, subject: &str, relation: &str, extra: &[&str]) -> String {
    let out = c10r(dir)
        .arg("--db")
        .arg(db)
        .args(["--color", "never", "trace", subject, "--relation", relation])
        .args(extra)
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

/// The Python unresolved-calls fixture under scip-python, built into `dir`.
fn build_unresolved_calls_python_db(dir: &Path) -> PathBuf {
    build_db(
        dir,
        "ucalls-ws",
        &support::unresolved_calls_python_index_from("index.scip"),
        &support::unresolved_calls_python_sources(),
    )
}

/// The line of `text` starting with `prefix`, panicking when there is none.
fn line_starting<'a>(text: &'a str, prefix: &str) -> &'a str {
    text.lines()
        .find(|line| line.starts_with(prefix))
        .unwrap_or_else(|| panic!("no line starts with {prefix:?}: {text}"))
}

// _(An empty references answer states what it cannot see)_ and _(Empty relation is typed absence)_ —
// both group totals are zero, the rendering names them and the unseen cases, and the JSON outcome
// stays `empty`.
#[test]
fn an_empty_references_answer_states_what_it_cannot_see() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_lonely_db(dir.path());

    let stdout = human_trace(dir.path(), &db, "lonely", "references", &[]);
    assert!(
        stdout.contains(
            "empty: no resolved reference recorded; 0 calls named lonely have no resolved target and 0 uses are \
             unconfirmed (calls by frameworks, implicit calls such as constructors and operators, and lookups by \
             string are not seen)"
        ),
        "{stdout}"
    );
    assert!(!stdout.contains("definite"), "{stdout}");
    assert!(
        !stdout.contains("unresolved:"),
        "a zero group prints nothing more: {stdout}"
    );

    let json = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .args(["trace", "lonely", "--relation", "references"])
        .output()
        .unwrap();
    let answer: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(answer["outcome"]["outcome"], "empty");
}

// _(An empty references answer with unresolved calls gives their total)_ — `drain` has no resolved
// reference and one call that names it through an unannotated parameter.
#[test]
fn an_empty_references_answer_with_unresolved_calls_gives_their_total() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_unresolved_calls_python_db(dir.path());

    let stdout = human_trace(dir.path(), &db, "drain", "references", &[]);
    assert!(
        stdout.contains("empty: no resolved reference recorded; 1 call named drain has no resolved target"),
        "{stdout}"
    );
    assert!(!stdout.contains("definite"), "{stdout}");
}

// _(An empty dependents answer states what it cannot see)_,
// _(An empty importers answer states what it cannot see)_,
// _(Structural relations keep the definite wording)_ and
// _(An empty structural relation is a definite none)_ — through the built binary.
#[test]
fn empty_dependents_and_importers_state_what_they_cannot_see_and_contains_stays_definite() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_lonely_db(dir.path());
    let unseen =
        "(calls by frameworks, implicit calls such as constructors and operators, and lookups by string are not seen)";

    for (relation, noun) in [("dependents", "dependent"), ("importers", "importer")] {
        let stdout = human_trace(dir.path(), &db, "lonely", relation, &[]);
        assert!(
            stdout.contains(&format!("empty: no resolved {noun} recorded {unseen}")),
            "{relation}: {stdout}"
        );
        assert!(!stdout.contains("definite"), "{relation}: {stdout}");
    }

    let stdout = human_trace(dir.path(), &db, "lonely", "contains", &[]);
    assert!(
        stdout.contains("empty: the relation holds no instances (a definite empty set)"),
        "{stdout}"
    );
}

/// The empty line of an `implements` or `implementers` answer, in every language.
const IMPLEMENTATIONS_EMPTY: &str = "empty: no declared supertype or implementation recorded (implementations \
     generated by macros, such as Rust #[derive(...)], are not recorded)";

// _(An empty implements answer of a Python method states the coverage)_ — an empty `implements`
// and an empty `implementers` answer of a method state the coverage, through the built binary.
#[test]
fn empty_implements_and_implementers_state_the_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_db(
        dir.path(),
        "ovr-ws",
        &support::method_overrides_python_index_from("index.scip"),
        &support::method_overrides_python_sources(),
    );
    let subject = "ovr-ws::method-overrides::pkg::unrelated::Loner::run";

    for relation in ["implements", "implementers"] {
        let stdout = human_trace(dir.path(), &db, subject, relation, &[]);
        assert!(stdout.contains(IMPLEMENTATIONS_EMPTY), "{relation}: {stdout}");
        assert!(!stdout.contains("definite"), "{relation}: {stdout}");
    }
}

// A Python type subject with no base and no subclass states the coverage for `implements` and for
// `implementers`.
#[test]
fn empty_implements_and_implementers_of_a_type_state_the_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_method_overrides_python_db(dir.path(), "ovr-ws");
    let subject = "ovr-ws::method-overrides::pkg::unrelated::Loner";

    for relation in ["implements", "implementers"] {
        let stdout = human_trace(dir.path(), &db, subject, relation, &[]);
        assert!(stdout.contains(IMPLEMENTATIONS_EMPTY), "{relation}: {stdout}");
        assert!(!stdout.contains("definite"), "{relation}: {stdout}");
    }
}

// _(A Rust type that only derives traits states the coverage)_ — `Sole` derives `Debug` and has no
// written implementation; the JSON outcome stays `empty`.
#[test]
fn a_rust_type_that_only_derives_traits_states_the_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_db(
        dir.path(),
        "spans-ws",
        &support::declaration_spans_rust_index(),
        &support::declaration_spans_rust_sources(),
    );

    let stdout = human_trace(dir.path(), &db, "Sole", "implements", &[]);
    assert!(stdout.contains(IMPLEMENTATIONS_EMPTY), "{stdout}");
    assert!(!stdout.contains("definite"), "{stdout}");

    let json = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .args(["trace", "Sole", "--relation", "implements"])
        .output()
        .unwrap();
    let answer: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(answer["outcome"]["outcome"], "empty");
}

// _(A derived trait is absent beside a written implementation)_ — `Settings` derives `Debug` and
// implements `Describe` in an `impl` block; only `Describe` is returned, and the rendering of the
// found answer of either relation makes no definite or complete claim.
#[test]
fn a_derived_trait_is_absent_beside_a_written_implementation() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_db(
        dir.path(),
        "spans-ws",
        &support::declaration_spans_rust_index(),
        &support::declaration_spans_rust_sources(),
    );

    let json = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .args(["trace", "Settings", "--relation", "implements"])
        .output()
        .unwrap();
    let answer: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    let names: Vec<&str> = answer["outcome"]["results"]
        .as_array()
        .unwrap_or_else(|| panic!("a found answer: {answer}"))
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Describe"], "{answer}");

    // A found answer of either relation is never called definite or complete.
    for (subject, relation, related) in [
        ("Settings", "implements", "Describe"),
        ("Describe", "implementers", "Settings"),
    ] {
        let stdout = human_trace(dir.path(), &db, subject, relation, &[]);
        assert!(stdout.contains(related), "{relation}: {stdout}");
        assert!(
            !stdout.contains("definite") && !stdout.contains("complete"),
            "{relation}: {stdout}"
        );
    }
}

// _(The group renders after the results with its label)_ — `fetch` has a resolved reference and one
// unresolved call; the group follows the result rows and labels its call.
#[test]
fn the_unresolved_group_renders_after_the_results_with_its_label() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_unresolved_calls_python_db(dir.path());

    let stdout = human_trace(dir.path(), &db, "fetch", "references", &[]);
    let results_at = stdout.find("1 result").expect("a results header");
    let group_at = stdout.find("unresolved:").expect("the group");
    assert!(results_at < group_at, "{stdout}");
    assert_eq!(
        line_starting(&stdout, "unresolved:"),
        "unresolved: 1 call named fetch has no resolved target (each may or may not call this symbol)"
    );
    assert!(
        line_starting(&stdout, "  client.fetch  at tests/test_client.py:2:").contains(" in "),
        "{stdout}"
    );
    assert!(
        !stdout.contains("list all"),
        "a whole group has no list-all line: {stdout}"
    );
}

// A group the limit cut states the cut and how to list every entry, once per cut group.
#[test]
fn a_truncated_group_names_the_cut_and_how_to_list_all() {
    let dir = tempfile::tempdir().unwrap();
    let (index, sources) = support::grouped_references(1);
    let db = build_db(dir.path(), "group-ws", &index, &sources);

    let stdout = human_trace(dir.path(), &db, "target", "references", &["--limit", "2"]);
    assert_eq!(
        line_starting(&stdout, "unresolved:"),
        "unresolved: 2 of 3 calls named target have no resolved target (each may or may not call this symbol)"
    );
    assert_eq!(
        line_starting(&stdout, "unconfirmed:"),
        "unconfirmed: 2 of 3 uses may refer to this symbol but are not counted above"
    );
    assert_eq!(stdout.matches("  list all 3 with --limit 0").count(), 2, "{stdout}");
}

// _(The unconfirmed-use group renders with its reasons)_ — a duplicate-ambiguous use names the
// definitions it could mean, a mismatched use names the source text found, and the group follows the
// unresolved-call group.
#[test]
fn the_unconfirmed_group_renders_each_use_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let (index, sources) = support::duplicate_widgets(3);
    let db = build_db(dir.path(), "dup-ws", &index, &sources);
    let subject = {
        let store = GraphStore::open_or_replace(&db).unwrap();
        store.symbols_by_shortname("Widget").unwrap().remove(0).canonical_id
    };
    let stdout = human_trace(dir.path(), &db, subject.as_str(), "references", &[]);
    assert!(
        line_starting(&stdout, "  at ref.rs:").ends_with("could mean any of 3 definitions of Widget (#0, #1, #2)"),
        "{stdout}"
    );

    let dir = tempfile::tempdir().unwrap();
    let (index, sources) = support::grouped_references(0);
    let db = build_db(dir.path(), "group-ws", &index, &sources);
    let stdout = human_trace(dir.path(), &db, "target", "references", &[]);
    assert!(
        stdout.find("unresolved:").unwrap() < stdout.find("unconfirmed:").unwrap(),
        "{stdout}"
    );
    assert!(
        line_starting(&stdout, "  at m.rs:")
            .ends_with("the indexer placed a use of this symbol here, but the source text is `other`"),
        "{stdout}"
    );
}

// _(A refused use with no location is listed with typed absence)_ — human half: the rendering states
// that the use's position is unknown.
#[test]
fn a_refused_use_with_no_location_renders_its_position_as_unknown() {
    use silent_cartographer::semantic::model::{OccurrenceRole, SourceRange};

    let dir = tempfile::tempdir().unwrap();
    let db = build_db(
        dir.path(),
        "absent-ws",
        &function_index("alpha", SourceRange::new(7, 0, 7, 5), OccurrenceRole::Reference),
        &[("m.rs".to_string(), "fn f() {}\n".to_string())],
    );

    let stdout = human_trace(dir.path(), &db, "alpha", "references", &[]);
    assert!(stdout.contains("  at m.rs (position unknown)  "), "{stdout}");
}

// _(A use whose position could not be read is disclosed)_ — human half: the rendering states that the
// position could not be read and does not claim the use is "here".
#[test]
fn a_use_whose_position_could_not_be_read_renders_that_it_could_not_be_read() {
    use silent_cartographer::semantic::model::OccurrenceRole;

    for language in support::LANGUAGES {
        let dir = tempfile::tempdir().unwrap();
        let (index, sources) = support::alpha_with_unreadable_occurrences(language, &[OccurrenceRole::Reference]);
        let db = build_db(dir.path(), "unreadable-ws", &index, &sources);

        let stdout = human_trace(dir.path(), &db, "alpha", "references", &[]);
        let line = line_starting(&stdout, &format!("  at {} (position unknown)", sources[0].0));
        assert!(
            line.ends_with("its position could not be read"),
            "{language:?}: {stdout}"
        );
        assert!(!line.contains("here"), "{language:?}: {line}");
    }
}

// A shortened multi-line receiver holding a terminal-control character renders on one line, with the
// character replaced and `…` appended.
#[test]
fn a_shortened_receiver_with_a_control_character_renders_on_one_line() {
    use silent_cartographer::semantic::model::{OccurrenceRole, SourceRange};

    let dir = tempfile::tempdir().unwrap();
    let source = format!(
        "fn target() {{}}\nfn f() {{ make(\n    \"\u{1b}{}\"\n).target(); }}\n",
        "a".repeat(250)
    );
    let db = build_db(
        dir.path(),
        "ctl-ws",
        &function_index("target", SourceRange::new(0, 3, 0, 9), OccurrenceRole::Definition),
        &[("m.rs".to_string(), source)],
    );

    let stdout = human_trace(dir.path(), &db, "target", "references", &[]);
    assert!(
        !stdout.contains('\u{1b}'),
        "the control character is replaced: {stdout:?}"
    );
    let call = line_starting(&stdout, "  make(");
    assert!(call.starts_with("  make( \"\u{fffd}aaa"), "{call:?}");
    assert!(call.contains("….target  at m.rs:"), "{call:?}");
}

/// The method-overrides Python fixture under scip-python, built into `dir` under workspace `ws`.
fn build_method_overrides_python_db(dir: &Path, ws: &str) -> PathBuf {
    build_db(
        dir,
        ws,
        &support::method_overrides_python_index_from("index.scip"),
        &support::method_overrides_python_sources(),
    )
}

/// The `--json` answer of `trace <subject> --relation references` over `db`, asserting success.
fn json_references(dir: &Path, db: &Path, subject: &str, extra: &[&str]) -> serde_json::Value {
    let out = c10r(dir)
        .arg("--db")
        .arg(db)
        .arg("--json")
        .args(["trace", subject, "--relation", "references"])
        .args(extra)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

/// A store whose method `target` has no resolved reference, three unresolved calls, three unconfirmed
/// uses, two methods that override it with one resolved reference each, and one base method it
/// overrides with one resolved reference.
fn build_override_composite_db(dir: &Path) -> PathBuf {
    build_override_db(dir, &["leaf_a", "leaf_b"])
}

/// [`build_override_composite_db`] with the given methods overriding `target`.
fn build_override_db(dir: &Path, overriders: &[&str]) -> PathBuf {
    use silent_cartographer::semantic::model::SymbolKind;

    let (mut index, sources) = support::grouped_references(0);
    index.symbols[0].kind = SymbolKind::Method;
    let db = build_db(dir, "composite-ws", &index, &sources);

    let store = GraphStore::open_or_replace(&db).unwrap();
    let target = store.symbols_by_shortname("target").unwrap().remove(0).canonical_id;
    let method = |name: &str| {
        let id = CanonicalId::from_raw(format!("composite-ws::{name}"));
        store
            .insert_symbol(&SymbolRow {
                canonical_id: id.clone(),
                display_name: name.to_string(),
                kind: "method".to_string(),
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
        store
            .insert_occurrence(&OccurrenceRow {
                symbol_id: id.clone(),
                document_path: "m.rs".to_string(),
                span: (0, 1),
                line_column: None,
                role: "reference".to_string(),
                rule: "exact".to_string(),
                enclosing_id: None,
                locality: None,
            })
            .unwrap();
        id
    };
    let base = method("base");
    store.insert_edge(EdgeKind::Overrides, &target, &base).unwrap();
    for leaf in overriders {
        store.insert_edge(EdgeKind::Overrides, &method(leaf), &target).unwrap();
    }
    db
}

const OVERRIDE_UNSEEN_CASES: &str =
    "calls by frameworks, implicit calls such as constructors and operators, and lookups by string are not seen";

// _(The rendering separates the transitive count from the direct listing)_ — `A3.m` is overridden by
// `B3.m`, which `C3.m` overrides in turn: the line counts both and describes its command as listing
// only the direct overrides.
#[test]
fn the_rendering_separates_the_transitive_count_from_the_direct_listing() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_method_overrides_python_db(dir.path(), "ovr-ws");

    let stdout = human_trace(
        dir.path(),
        &db,
        "ovr-ws::method-overrides::pkg::chain::A3::m",
        "references",
        &[],
    );
    let line = line_starting(&stdout, "overridden by");
    assert!(
        line.starts_with(
            "overridden by 2 methods, counting overrides of overrides, with 2 resolved references; \
             list the direct overrides with: c10r trace --db="
        ),
        "{line}"
    );
    assert!(line.ends_with("--relation implementers"), "{line}");
    assert!(
        !stdout.lines().any(|line| line.starts_with("overrides ")),
        "a zero part prints no line: {stdout}"
    );
}

// _(A method with no override relation carries zeros)_ — human half: no override line.
#[test]
fn a_method_with_no_override_relation_renders_no_override_line() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_method_overrides_python_db(dir.path(), "ovr-ws");

    let stdout = human_trace(
        dir.path(),
        &db,
        "ovr-ws::method-overrides::pkg::unrelated::Loner::run",
        "references",
        &[],
    );
    assert!(
        !stdout
            .lines()
            .any(|line| line.starts_with("overridden by") || line.starts_with("overrides ")),
        "{stdout}"
    );
}

// _(An overriding method discloses what it overrides)_ — human half: the method has no resolved
// reference, so the empty line and the part's line both state the relation.
#[test]
fn an_overriding_method_states_what_it_overrides_in_its_empty_line_and_its_part_line() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_override_composite_db(dir.path());

    let stdout = human_trace(dir.path(), &db, "target", "references", &[]);
    assert!(
        line_starting(&stdout, "empty:").contains("; it overrides 1 method with 1 resolved reference (see below)"),
        "{stdout}"
    );
    let line = line_starting(&stdout, "overrides ");
    assert!(
        line.starts_with(
            "overrides 1 method, counting what it overrides in turn, with 1 resolved reference; \
             list the direct ones with: c10r trace --db="
        ),
        "{line}"
    );
    assert!(line.ends_with("--relation implements"), "{line}");

    let json = json_references(dir.path(), &db, "target", &[]);
    assert_eq!(json["override_relations"]["overrides"]["methods"], 1);
    assert_eq!(json["override_relations"]["overrides"]["references"], 1);
}

// An empty `references` answer with both reference groups and both override parts renders every
// count in its empty line and every group and part after it.
#[test]
fn an_empty_references_answer_renders_every_group_and_override_part() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_override_composite_db(dir.path());

    let stdout = human_trace(dir.path(), &db, "target", "references", &[]);
    assert_eq!(
        line_starting(&stdout, "empty:"),
        format!(
            "empty: no resolved reference recorded; 3 calls named target have no resolved target and 3 uses are \
             unconfirmed; it is overridden by 2 methods with 2 resolved references (see below); it overrides 1 \
             method with 1 resolved reference (see below) ({OVERRIDE_UNSEEN_CASES})"
        )
    );
    let at = |prefix: &str| {
        stdout
            .find(&format!("\n{prefix}"))
            .unwrap_or_else(|| panic!("no {prefix}: {stdout}"))
    };
    assert!(at("unresolved:") < at("unconfirmed:"), "{stdout}");
    assert!(at("unconfirmed:") < at("overridden by 2 methods"), "{stdout}");
    assert!(at("overridden by 2 methods") < at("overrides 1 method"), "{stdout}");
}

// _(The part's command runs against the same store)_ — the workspace identity holds a space, a quote,
// and a dollar sign, so the subject's identity does too; the command, run through `sh -c`, lists the
// direct overrides from the non-default store.
#[cfg(unix)]
#[test]
fn the_parts_command_runs_against_the_same_store() {
    let dir = tempfile::tempdir().unwrap();
    let store_dir = dir.path().join("elsewhere");
    std::fs::create_dir_all(&store_dir).unwrap();
    let ws = "we ird'ws $HOME";
    let db = build_method_overrides_python_db(&store_dir, ws);
    let subject = format!("{ws}::method-overrides::pkg::chain::A3::m");

    let json = json_references(dir.path(), &db, &subject, &[]);
    let command = json["override_relations"]["overridden_by"]["command"]
        .as_str()
        .expect("the first part carries a command");
    let runnable = format!(
        "'{}'{}",
        env!("CARGO_BIN_EXE_c10r"),
        command.strip_prefix("c10r").expect("the command starts with c10r")
    );

    let out = Command::new("sh")
        .args(["-c", &runnable])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}; command: {command}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains(&format!("{ws}::method-overrides::pkg::chain::B3::m")),
        "{stdout}"
    );
    assert!(
        !stdout.contains("C3::m"),
        "the listing is the direct overrides only: {stdout}"
    );
}

// _(Every page carries the same override disclosure)_ — the first and the resumed page carry equal
// disclosures, and the paging counts are the subject's own.
#[test]
fn every_page_carries_the_same_override_disclosure() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_method_overrides_python_db(dir.path(), "page-ws");
    let subject = "page-ws::method-overrides::pkg::props::SizedBase::size";

    let first = json_references(dir.path(), &db, subject, &["--limit", "2"]);
    let cursor = first["page"]["cursor"]
        .as_str()
        .expect("a continuation token")
        .to_string();
    let second = json_references(dir.path(), &db, subject, &["--limit", "2", "--cursor", &cursor]);

    assert_eq!(first["page"]["total"], 4);
    assert_eq!(second["page"]["total"], 4);
    assert_eq!(second["page"]["page_index"], 1);
    assert_eq!(first["override_relations"]["overridden_by"]["methods"], 1);
    assert_eq!(first["override_relations"], second["override_relations"]);
}

// _(Every page carries the same override disclosure)_ — the unbounded listing carries the disclosure
// the default-limit answer does.
#[test]
fn an_unbounded_listing_carries_the_same_override_disclosure() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_method_overrides_python_db(dir.path(), "page-ws");
    let subject = "page-ws::method-overrides::pkg::chain::A3::m";

    let bounded = json_references(dir.path(), &db, subject, &[]);
    let unbounded = json_references(dir.path(), &db, subject, &["--limit", "0"]);

    assert!(
        bounded["override_relations"]["overridden_by"]["methods"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(bounded["override_relations"]["overridden_by"]["command"].is_string());
    assert_eq!(bounded["override_relations"], unbounded["override_relations"]);
}

// An ambiguous subject names no single method, so the answer carries no override disclosure.
#[test]
fn an_ambiguous_subject_carries_no_override_disclosure() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_method_overrides_python_db(dir.path(), "page-ws");

    let json = json_references(dir.path(), &db, "m", &[]);

    assert_eq!(json["outcome"]["outcome"], "ambiguous", "{json}");
    assert!(json.get("override_relations").is_none(), "{json}");
}

// _(An overriding method discloses what it overrides)_ — a part with no methods adds no clause to the
// scoped empty line: a method that only overrides states that, and says nothing of being overridden.
#[test]
fn the_empty_line_names_only_the_override_parts_that_reached_methods() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_override_db(dir.path(), &[]);

    let stdout = human_trace(dir.path(), &db, "target", "references", &[]);
    let empty = line_starting(&stdout, "empty:");
    assert!(
        empty.contains("; it overrides 1 method with 1 resolved reference"),
        "{empty}"
    );
    assert!(
        !empty.contains("overridden by") && !empty.contains(" 0 methods"),
        "a part with no methods adds no clause: {empty}"
    );
}

/// Insert a bare symbol with the given identity, name, and class.
fn put_plain_symbol(store: &GraphStore, id: &str, name: &str, class: PersistedClass) {
    store
        .insert_symbol(&SymbolRow {
            canonical_id: CanonicalId::from_raw(id.to_string()),
            display_name: name.to_string(),
            kind: "function".to_string(),
            class,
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

// _(Output stream discipline: human render matches the JSON answer)_ — the first line of a `get` result
// carries the symbol's canonical identity, name, and kind, as the machine answer reports them.
#[test]
fn a_get_result_opens_with_the_identity_name_and_kind() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());
    let json = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "get", "net::open"])
        .output()
        .unwrap();
    let answer: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    let symbol = &answer["outcome"]["results"][0]["symbol"];
    let id = symbol["canonical_id"].as_str().unwrap();
    let name = symbol["name"].as_str().unwrap();
    let kind = symbol["kind"].as_str().unwrap();

    let out = c10r(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--color", "never", "get", "net::open"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout
        .lines()
        .find(|l| l.contains(id))
        .unwrap_or_else(|| panic!("no line names `{id}`: {stdout}"));
    assert!(line.contains(name) && line.contains(kind), "{line:?}");
}

// _(Output stream discipline: human render matches the JSON answer)_ — an ambiguous subject lists each
// candidate on its own row with its identity and kind, and marks an external candidate as external
// while leaving an in-workspace one unmarked.
#[test]
fn ambiguity_candidates_and_get_results_mark_external_symbols() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    {
        let store = GraphStore::open_or_replace(&db).unwrap();
        put_plain_symbol(&store, "amb-ws::local_dup", "dup", PersistedClass::InWorkspace);
        put_plain_symbol(&store, "amb-ws::outside_dup", "dup", PersistedClass::External);
        support::stamp_fresh_metadata(&store, "amb-ws", dir.path());
    }

    let get = |subject: &str| {
        let out = c10r(dir.path())
            .arg("--db")
            .arg(&db)
            .args(["--color", "never", "get", subject])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let row = |text: &str, id: &str| {
        text.lines()
            .find(|l| l.contains(id))
            .unwrap_or_else(|| panic!("no row names `{id}`: {text}"))
            .to_string()
    };
    let ambiguous = get("dup");
    let local = row(&ambiguous, "amb-ws::local_dup");
    let outside = row(&ambiguous, "amb-ws::outside_dup");
    assert!(local.contains("dup") && local.contains("function"), "{local:?}");
    assert!(outside.contains("(external)"), "{outside:?}");
    assert!(!local.contains("(external)"), "{local:?}");

    let resolved = row(&get("amb-ws::outside_dup"), "amb-ws::outside_dup");
    assert!(resolved.contains("(external)"), "{resolved:?}");
}

// _(The unconfirmed-use group renders with its reasons)_ — a duplicate-ambiguous use names each
// definition it could mean; a definition whose identity carries a `#` followed by something other than
// a duplicate index is named by its whole identity.
#[test]
fn an_unconfirmed_use_names_a_candidate_with_a_non_numeric_hash_suffix_by_its_whole_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (index, sources) = support::duplicate_widgets(3);
    let db = build_db(dir.path(), "dup-ws", &index, &sources);
    let odd_id = "dup-ws::Widget#new().";
    let subject = {
        let store = GraphStore::open_or_replace(&db).unwrap();
        let subject = store.symbols_by_shortname("Widget").unwrap().remove(0).canonical_id;
        put_plain_symbol(&store, odd_id, "Widget", PersistedClass::InWorkspace);
        let conn = rusqlite::Connection::open(&db).unwrap();
        let discrepancy: i64 = conn
            .query_row("SELECT discrepancy_id FROM discrepancy_symbols LIMIT 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        store
            .insert_discrepancy_symbols(&[(discrepancy, CanonicalId::from_raw(odd_id.to_string()))])
            .unwrap();
        subject
    };
    let stdout = human_trace(dir.path(), &db, subject.as_str(), "references", &[]);
    let line = line_starting(&stdout, "  at ref.rs:");
    assert!(line.contains(odd_id), "the whole identity is named: {line}");
    assert!(
        line.contains("#0") && line.contains("#2"),
        "duplicates keep their index tags: {line}"
    );
}
