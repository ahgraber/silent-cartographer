//! Command-surface contract tests: the exit-code taxonomy, stream discipline, the closed flag
//! vocabulary, enum-value rejection with valid alternatives, and non-interactive operation.
//!
//! These drive the built `c10r` binary through `std::process::Command` so the process-level
//! contract (exit codes, stdout/stderr separation) is observed as a caller would.

mod support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::CommandFactory;

/// Build the exemplar Rust fixture into a store at `dir/index.db` and return its path.
fn build_fixture_db(dir: &Path) -> PathBuf {
    support::build_fixture_db(dir, "op-ws")
}

/// A fresh invocation of the built binary (never the ambient `c10r` on `PATH`).
fn c10r() -> Command {
    Command::new(env!("CARGO_BIN_EXE_c10r"))
}

// _(Exit-code taxonomy: a typed-empty answer is still success)_ — a relation that resolves but stands
// in no instance exits with the success code, not a failure code.
#[test]
fn success_code_on_a_typed_empty_answer() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    // A method contains no declarations: a definite empty relation, not a failure. The machine
    // answer's outcome tag pins the emptiness; the exit code is the load-bearing check.
    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "trace", "net::Client::connect", "--relation", "contains"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).expect("the --json answer parses");
    assert_eq!(
        answer["outcome"]["outcome"], "empty",
        "the answer is a typed-empty outcome"
    );
}

// _(Symbol search by name fragment — bounded answer through the binary)_ — `find` honors `--limit`,
// disclosing truncation over the deterministic order, and a fragment matching nothing is a
// success-coded typed-absence answer, not a failure.
#[test]
fn find_honors_limit_and_reports_typed_absence() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    // "conn" matches both `connect` and `disconnect` in the fixture; capped to one result, the
    // answer discloses truncation and carries a continuation token.
    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "find", "conn", "--limit", "1"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).expect("the --json answer parses");
    assert_eq!(answer["outcome"]["outcome"], "found");
    assert_eq!(
        answer["outcome"]["results"].as_array().unwrap().len(),
        1,
        "the result set is capped to --limit"
    );
    assert_eq!(answer["page"]["total"], 2, "both matches are counted in the total");
    assert_eq!(answer["page"]["truncated"], true, "truncation is disclosed");

    // A fragment matching nothing is typed absence, still exit-code success.
    let none = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "find", "zzz_no_such_fragment"])
        .output()
        .unwrap();
    assert_eq!(none.status.code(), Some(0), "typed absence is still success");
    let none_answer: serde_json::Value = serde_json::from_slice(&none.stdout).expect("the --json answer parses");
    assert_eq!(
        none_answer["outcome"]["outcome"], "absent",
        "no match is typed absence, distinct from empty or a failure"
    );
}

// _(Exit-code taxonomy: usage error is distinct)_ — an unknown flag is a usage error, distinct from
// success and failure.
#[test]
fn usage_code_on_a_bad_flag() {
    let out = c10r()
        .arg("--db")
        .arg("/nonexistent/index.db")
        .args(["get", "x", "--not-a-flag"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(2),
        "clap reports an unknown flag as a usage error"
    );
}

// _(Rejections name valid alternatives: validation precedes side effects — precedence over
// no-index)_ — a `get` with neither a reference nor `--at` is malformed regardless of index state,
// so it is a usage error even when no index exists.
#[test]
fn usage_error_takes_precedence_over_a_missing_index() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("get")
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(2),
        "a malformed invocation is a usage error before the index is consulted: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!db.exists(), "the rejected invocation created no index");
}

// _(Scenario: An overlap that is not smaller than the chunk size is refused)_ — the pair is
// validated before anything is resolved or analyzed, so the refusal is a usage error and no build
// is performed.
#[test]
fn an_overlap_not_smaller_than_the_chunk_size_is_a_usage_error() {
    // Equal to the size and beyond it are both refused.
    for overlap in ["128", "200"] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.db");

        let out = c10r()
            .current_dir(dir.path())
            .arg("--db")
            .arg(&db)
            .args(["build", "--chunk-size", "128", "--chunk-overlap", overlap])
            .output()
            .unwrap();

        assert_eq!(
            out.status.code(),
            Some(2),
            "an overlap of {overlap} against a chunk size of 128 is a usage error: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("--chunk-overlap"),
            "the refusal names the malformed pair: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!db.exists(), "the rejected invocation performed no build");
    }
}

// _(Scenario: A chunk size leaving no room for content is refused)_ — a size that cannot admit
// content beside a passage's header is rejected as a usage error before any build begins.
#[test]
fn a_chunk_size_leaving_no_room_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["build", "--chunk-size", "7", "--chunk-overlap", "0"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(2),
        "a chunk size leaving no room for content is a usage error: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("leaves no room"), "the refusal says why: {stderr}");
    assert!(
        stderr.contains("minimum is 8"),
        "the refusal names the minimum: {stderr}"
    );
    assert!(!db.exists(), "the rejected invocation performed no build");

    // Control: the minimum itself is accepted. It passes validation and fails later, on the absent
    // indexer, with the setup-failure code rather than the usage code.
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let accepted = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("build")
        .arg(dir.path())
        .args(["--chunk-size", "8", "--chunk-overlap", "0"])
        .arg("--rust-analyzer")
        .arg(dir.path().join("no-such-rust-analyzer"))
        .output()
        .unwrap();
    assert_eq!(
        accepted.status.code(),
        Some(5),
        "a chunk size at the minimum is not a usage error: {}",
        String::from_utf8_lossy(&accepted.stderr)
    );
}

// _(Exit-code taxonomy: absent index is distinct)_ — a query against a directory with no built index
// exits with the no-index code, and creates no index as a side effect.
#[test]
fn no_index_code_on_an_unbuilt_directory() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "net::Client"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(3), "an absent index is the no-index code");
    assert!(!db.exists(), "a query did not bring an empty index into being");
}

// _(Exit-code taxonomy: a never-built store is absent)_ — a store stamped with the current schema
// version but carrying no build metadata (its tables created, never populated) is reported as an
// absent index (exit 3), not answered as an empty one.
#[test]
fn no_index_code_on_a_schema_stamped_metadata_less_store() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");

    // Opening a store at the path creates the schema and stamps the version, but writes no metadata —
    // the shape a build leaves if it never completes.
    {
        let _store = silent_cartographer::graph::store::GraphStore::open_or_replace(&db).unwrap();
    }
    assert!(db.exists(), "the stamped-but-empty store file exists");

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "net::Client"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(3),
        "a metadata-less store is the no-index code, not a success"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("incomplete") || stderr.contains("no build metadata"),
        "the diagnostic explains the store is incomplete: {stderr}"
    );
}

// _(Source-faithful content rendering: stderr diagnostics)_ — an error whose message embeds a
// user-supplied path carrying an ANSI escape (a hostile `--db` path) is sanitized before reaching the
// terminal, so no raw escape byte lands on standard error.
#[test]
fn stderr_diagnostics_sanitize_a_hostile_path() {
    let dir = tempfile::tempdir().unwrap();
    // A `--db` path embedding an ANSI escape; the file does not exist, so the query fails with a
    // no-index diagnostic that names the path.
    let hostile_db = dir.path().join("\u{1b}[31mindex.db");

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&hostile_db)
        .args(["get", "net::Client"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(3), "a missing index is the no-index code");
    assert!(
        !out.stderr.contains(&0x1b),
        "the diagnostic carries no raw ANSI escape byte: {:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Positive control: the diagnostic still names the path, with the escape made visible.
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("index.db"), "the diagnostic names the path: {stderr}");
    assert!(
        stderr.contains('\u{fffd}'),
        "the escape byte is made visible as a replacement character: {stderr}"
    );
}

// _(Exit-code taxonomy: indexer setup failure is distinct)_ — a build whose required indexer is
// absent exits with the indexer/setup-failure code.
#[test]
fn indexer_setup_code_on_a_missing_indexer() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let db = dir.path().join("index.db");
    let missing_analyzer = dir.path().join("no-such-rust-analyzer");

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("build")
        .arg(dir.path())
        .arg("--rust-analyzer")
        .arg(&missing_analyzer)
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(5),
        "a missing indexer is the indexer/setup-failure code"
    );
}

// _(A missing indexer is reported with its install step)_ — a Rust build on a `PATH` without
// `rust-analyzer` fails naming the tool, the cause, that no index was built, the install command,
// and the flag that points at another executable.
#[test]
fn a_missing_indexer_is_reported_with_its_install_step() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let empty_path = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");

    let out = c10r()
        .current_dir(dir.path())
        .env("PATH", empty_path.path())
        .arg("--db")
        .arg(&db)
        .arg("build")
        .arg(dir.path())
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(5),
        "a missing indexer is the setup-failure code"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("rust-analyzer"), "{stderr}");
    assert!(stderr.contains("No such file or directory"), "{stderr}");
    assert!(stderr.contains("no index was built"), "{stderr}");
    assert!(stderr.contains("rustup component add rust-analyzer"), "{stderr}");
    assert!(stderr.contains("--rust-analyzer"), "{stderr}");
    assert!(
        !stderr.contains(".."),
        "the composed message has no doubled period: {stderr}"
    );
    assert!(!db.exists(), "no store is created");
}

// _(Output stream discipline)_ and _(Exit-code taxonomy: success on a non-empty answer)_ — a
// successful answer exits with the success code and lands on standard output with a clean standard
// error; a failing invocation lands its diagnostic on standard error with a clean standard output.
#[test]
fn answer_on_stdout_diagnostic_on_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let ok = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "net::Client::connect", "--detail", "location"])
        .output()
        .unwrap();
    assert_eq!(
        ok.status.code(),
        Some(0),
        "a query returning results exits with the success code"
    );
    assert!(!ok.stdout.is_empty(), "the answer is on standard output");
    assert!(
        ok.stderr.is_empty(),
        "no diagnostic on a successful answer: {}",
        String::from_utf8_lossy(&ok.stderr)
    );

    let missing = dir.path().join("absent.db");
    let err = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&missing)
        .args(["get", "net::Client"])
        .output()
        .unwrap();
    assert_ne!(err.status.code(), Some(0));
    assert!(
        err.stdout.is_empty(),
        "no answer on standard output when the query fails"
    );
    assert!(!err.stderr.is_empty(), "the diagnostic is on standard error");
}

// _(Output stream discipline)_ — an indexer that prints progress on its own standard output during a
// build leaves `c10r`'s standard output holding only the machine answer, for every indexer; the
// progress still reaches the user, on standard error.
#[test]
fn indexer_output_stays_off_the_build_answer() {
    const PROGRESS: &str = "indexer progress line";
    let cases: [(&str, &str, &[&str]); 3] = [
        ("rust", "rust-analyzer", &[]),
        ("python", "scip-python", &["--python-indexer", "scip-python"]),
        ("python", "ty-scip", &["--python-indexer", "ty-scip"]),
    ];
    for (language, indexer, extra_args) in cases {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        if language == "rust" {
            std::fs::write(workspace.join("Cargo.toml"), "# fixture manifest\n").unwrap();
            std::fs::create_dir_all(workspace.join("src")).unwrap();
            std::fs::write(workspace.join("src/lib.rs"), "pub fn f() {}\n").unwrap();
        } else {
            std::fs::write(workspace.join("pyproject.toml"), "[project]\nname = \"pkg\"\n").unwrap();
            std::fs::write(workspace.join("app.py"), "x = 1\n").unwrap();
            let venv_bin = workspace.join(".venv").join("bin");
            std::fs::create_dir_all(&venv_bin).unwrap();
            support::write_indexing_stub(&venv_bin, "python", "Python 3.12.0");
            std::fs::create_dir_all(workspace.join(".venv/lib/python3.12/site-packages")).unwrap();
        }
        let bin_dir = dir.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        support::write_indexing_stub(&bin_dir, indexer, "1.0.0");
        std::fs::write(bin_dir.join("on_analyze"), format!("echo '{PROGRESS}'\n")).unwrap();
        let path = std::env::join_paths([bin_dir.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();

        let out = c10r()
            .current_dir(&workspace)
            .arg("--json")
            .arg("--db")
            .arg(dir.path().join("index.db"))
            .args(["build", ".", "--language", language])
            .args(extra_args)
            .env_remove("VIRTUAL_ENV")
            .env("PATH", &path)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{indexer}: the build succeeds: {stderr}");
        let answer: Result<serde_json::Value, _> = serde_json::from_slice(&out.stdout);
        assert!(
            answer.is_ok(),
            "{indexer}: standard output is only the machine answer: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(
            stderr.contains(PROGRESS),
            "{indexer}: the indexer's progress reaches standard error: {stderr}"
        );
    }
}

/// Collect every long-flag spelling accepted across the command tree — canonical names and every
/// alias, hidden or visible — excluding clap's auto-generated `--help` and `--version`.
///
/// Aliases are collected because clap accepts them at runtime exactly like the canonical spelling:
/// an alias that never entered this set would pass the vocabulary assertion while silently widening
/// the accepted surface.
fn collect_long_flags(cmd: &clap::Command, out: &mut BTreeSet<String>) {
    for arg in cmd.get_arguments() {
        if let Some(long) = arg.get_long()
            && long != "help"
            && long != "version"
        {
            out.insert(long.to_string());
        }
        if let Some(aliases) = arg.get_all_aliases() {
            for alias in aliases {
                out.insert(alias.to_string());
            }
        }
    }
    for sub in cmd.get_subcommands() {
        collect_long_flags(sub, out);
    }
}

// _(Closed flag vocabulary)_ — walking the built clap command tree yields exactly the recorded flag
// vocabulary, and the known banned alias spellings are undefined.
#[test]
fn clap_tree_matches_the_recorded_flag_vocabulary() {
    let cmd = silent_cartographer::cli::Cli::command();
    let mut flags = BTreeSet::new();
    collect_long_flags(&cmd, &mut flags);

    let expected: BTreeSet<String> = [
        // Global option surface, shared across commands.
        "db",
        "workspace",
        "json",
        "color",
        "position",
        // Query commands. `--limit`/`--max-lines`/`--from`/`--cursor` are per-command bounds on the
        // query commands, not globals, so a command they are meaningless for rejects them as unknown.
        "limit",
        "max-lines",
        "from",
        "cursor",
        "detail",
        "at",
        "relation",
        "depth",
        // `similar`'s relation-label exclusion.
        "exclude",
        // `similar`'s subject list for a batch invocation.
        "subjects-from",
        // `similar`'s corpus-wide mode.
        "mutual",
        // The dependents order selector on `trace` and `impact`.
        "order",
        // `impact`'s seed-mode selector.
        "staged",
        // Operational commands.
        "rust-analyzer",
        "language",
        "environment",
        // `build`'s Python indexer selector.
        "python-indexer",
        // `build`'s override for a store that already describes the workspace.
        "force",
        // `build`'s confirmation of a forced build without a question.
        "yes",
        // `build`'s chunk parameters: the bound on each embedded chunk, and the overlap between
        // adjacent chunks of one passage.
        "chunk-size",
        "chunk-overlap",
        "discrepancies",
        "all",
        "duplicates",
        // `hooks install`'s flag to delete rather than keep an existing hook, and `hooks run`'s
        // workspace-root argument (the installed hooks pass it explicitly).
        "overwrite",
        "root",
        // `skill install`'s home-directory target and its Claude Code link choice.
        "global",
        "claude",
        "no-claude",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();

    assert_eq!(flags, expected, "the flag vocabulary drifted from the recorded set");

    // `max-chars` is the retired character-based content bound, superseded by `--max-lines`; it is
    // banned so it cannot creep back alongside the line-based flag.
    for banned in ["format", "output", "top-k", "no-color", "max-chars"] {
        assert!(!flags.contains(banned), "banned alias `--{banned}` is defined");
    }
}

// _(Rejections name valid alternatives: unknown enum value enumerates the valid set)_ — an
// out-of-set `--relation` value is rejected with a message enumerating the valid relations.
#[test]
fn unknown_relation_value_enumerates_valid_relations() {
    let out = c10r()
        .arg("--db")
        .arg("/nonexistent/index.db")
        .args(["trace", "foo", "--relation", "bogus"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2), "an out-of-set enum value is a usage error");
    let stderr = String::from_utf8_lossy(&out.stderr);
    for relation in [
        "containers",
        "contains",
        "references",
        "dependents",
        "importers",
        "implementers",
    ] {
        assert!(
            stderr.contains(relation),
            "the diagnostic enumerates `{relation}`: {stderr}"
        );
    }
}

// _(Rejections name valid alternatives: validation precedes side effects)_ — an invalid argument to a
// mutating command is rejected before any state changes: no index is created.
#[test]
fn invalid_argument_to_a_mutating_command_changes_no_state() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("build")
        .arg(dir.path())
        .args(["--language", "bogus"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2), "an out-of-set enum value is a usage error");
    assert!(!db.exists(), "the rejected mutating invocation created no index");
}

// _(Bounding flags are query-command-local: an operational command rejects them before any side
// effect)_ — `--limit`/`--max-lines`/`--cursor` are defined only on the query commands, so `cache`
// rejects them as unknown arguments (usage error) before removing anything: a `cache` carrying a
// bounding flag leaves the index in place.
#[test]
fn cache_rejects_bounding_flags_and_removes_nothing() {
    for bounding in [["--cursor", "garbage"], ["--limit", "5"]] {
        let dir = tempfile::tempdir().unwrap();
        let db = build_fixture_db(dir.path());
        assert!(db.exists(), "the fixture index is in place before the rejected cache");

        let out = c10r()
            .current_dir(dir.path())
            .arg("--db")
            .arg(&db)
            .arg("cache")
            .arg("clear")
            .args(bounding)
            .output()
            .unwrap();

        assert_eq!(
            out.status.code(),
            Some(2),
            "cache rejects a query-command bounding flag as an unknown argument: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            db.exists(),
            "the rejected cache removed no index (validation precedes the side effect)"
        );
    }
}

// _(Usage precedes no-index: a malformed cursor against an absent index)_ — a malformed `--cursor`
// is a usage error decided before the store is consulted, so it exits with the usage code even when
// no index exists, and creates none.
#[test]
fn malformed_cursor_is_a_usage_error_before_the_index_is_consulted() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args([
            "trace",
            "net::Client",
            "--relation",
            "references",
            "--limit",
            "1",
            "--cursor",
            "not-a-token",
        ])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(2),
        "a malformed cursor is a usage error even against an absent index: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!db.exists(), "the rejected invocation created no index");
}

// _(Usage precedes no-index: a modal content-bound misuse against an absent index)_ — explicitly
// passing `--max-lines` when the detail is not content-bearing is a modal usage error decided before
// the store is consulted, so it exits with the usage code even when no index exists, and creates none.
#[test]
fn modal_content_bound_misuse_is_a_usage_error_before_the_index_is_consulted() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");

    // `get` defaults to the `location` detail, which carries no content, so an explicit `--max-lines`
    // is meaningless — a modal usage error ahead of the no-index outcome.
    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "net::Client", "--max-lines", "5"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(2),
        "an explicit --max-lines on a non-content detail is a usage error even against an absent index: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("--max-lines") && stderr.contains("signature"),
        "the modal error names the flag and the accepting details: {stderr}"
    );
    assert!(!db.exists(), "the rejected invocation created no index");
}

// _(A positional reference and `--at` are mutually exclusive)_ — supplying both a reference and `--at`
// is a usage error naming both, rather than silently discarding the reference.
#[test]
fn get_reference_and_at_together_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "net::Client", "--at", "src/lib.rs:10"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(2),
        "a reference together with --at is a usage error: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr).to_lowercase();
    assert!(
        stderr.contains("--at") && stderr.contains("reference"),
        "the conflict diagnostic names both the reference and --at: {stderr}"
    );
}

// _(A zero line is a usage error)_ — under the default line unit, a line or column of zero is
// refused with a usage error naming the accepted forms, decided before any index is consulted.
#[test]
fn a_zero_line_or_column_is_a_usage_error_naming_the_accepted_forms() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    for command in ["get", "similar"] {
        for position in ["src/net.rs:0", "src/net.rs:0:5", "src/net.rs:3:0"] {
            let out = c10r()
                .current_dir(dir.path())
                .arg("--db")
                .arg(&db)
                .args([command, "--at", position])
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(
                out.status.code(),
                Some(2),
                "{command} {position} is a usage error: {stderr}"
            );
            assert!(
                stderr.contains("path:line:column") && stderr.contains("path:line"),
                "the diagnostic names the accepted forms for {command} {position}: {stderr}"
            );
        }
    }
    assert!(!db.exists(), "the rejected invocations created no index");
}

// _(Rejections name valid alternatives: malformed `--at` position)_ — under `--position byte`, a
// `--at` value that is not `path:byte_offset` — missing the colon separator, or a non-numeric offset — is a usage error
// naming the expected form, decided independently of whether an index exists.
#[test]
fn malformed_at_position_is_a_usage_error_naming_the_expected_form() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");

    let no_colon = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--position", "byte", "get", "--at", "no-colon-here"])
        .output()
        .unwrap();
    assert_eq!(
        no_colon.status.code(),
        Some(2),
        "a --at value with no colon separator is a usage error: {}",
        String::from_utf8_lossy(&no_colon.stderr)
    );
    let no_colon_stderr = String::from_utf8_lossy(&no_colon.stderr);
    assert!(
        no_colon_stderr.contains("path:byte_offset")
            || no_colon_stderr.contains("path") && no_colon_stderr.contains("byte_offset"),
        "the diagnostic names the expected path:byte_offset form: {no_colon_stderr}"
    );

    let bad_offset = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--position", "byte", "get", "--at", "file.rs:notanumber"])
        .output()
        .unwrap();
    assert_eq!(
        bad_offset.status.code(),
        Some(2),
        "a --at value with a non-numeric offset is a usage error: {}",
        String::from_utf8_lossy(&bad_offset.stderr)
    );
    let bad_offset_stderr = String::from_utf8_lossy(&bad_offset.stderr).to_lowercase();
    assert!(
        bad_offset_stderr.contains("byte offset") || bad_offset_stderr.contains("byte_offset"),
        "the diagnostic names the offset that is invalid: {bad_offset_stderr}"
    );
    assert!(!db.exists(), "the rejected invocation created no index");
}

// _(Store ownership recognition: a `--db` path is a filename, never a SQLite URI)_ — SQLite reads a
// filename beginning `file:` as a URI naming a different file. The ownership guard inspects the path
// as a literal filename, so if a connection resolved it as a URI the guard would clear one file
// while the command read or wrote another — the guarantee inverted rather than merely bypassed.
// Both halves are checked here: a query answers from the literal file, and a build leaves the file a
// URI would have redirected to byte-identical.
//
// The spelling only bites for a *relative* path (an absolute one cannot begin with `file:`), so this
// runs through the binary with a controlled working directory rather than as a unit test.
#[cfg(unix)]
#[test]
fn a_db_path_spelled_like_a_uri_names_the_file_with_that_literal_name() {
    let dir = tempfile::tempdir().unwrap();

    // The file a URI-parsing open would land on: another application's database, holding its data.
    let redirect_target = dir.path().join("target.db");
    {
        let conn = rusqlite::Connection::open(&redirect_target).unwrap();
        conn.execute_batch("CREATE TABLE payroll (x); INSERT INTO payroll VALUES (1);")
            .unwrap();
        conn.pragma_update(None, "user_version", 4i64).unwrap();
    }
    let before = std::fs::read(&redirect_target).unwrap();

    // The file the caller actually named: a store c10r built, whose identity is distinguishable.
    let literal = dir.path().join("file:target.db");
    silent_cartographer::commands::build_from_index(
        &literal,
        "literal-store",
        dir.path(),
        &support::fixture_index(),
        &support::sources(),
    )
    .unwrap();

    let queried = c10r()
        .current_dir(dir.path())
        .args(["--json", "--db", "file:target.db", "status"])
        .output()
        .unwrap();
    assert_eq!(
        queried.status.code(),
        Some(0),
        "the literal store answers: {}",
        String::from_utf8_lossy(&queried.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&queried.stdout).expect("status emits JSON");
    assert_eq!(
        report["workspace"], "literal-store",
        "the answer came from the file the guard inspected, not a URI redirect: {report}"
    );
    assert_eq!(
        std::fs::read(&redirect_target).unwrap(),
        before,
        "the redirect target is untouched by the query"
    );

    // The same spelling on the write path: `cache` removes the literal store and nothing else.
    let removed = c10r()
        .current_dir(dir.path())
        .args(["--db", "file:target.db", "cache", "clear"])
        .output()
        .unwrap();
    assert_eq!(
        removed.status.code(),
        Some(0),
        "the literal store is removable: {}",
        String::from_utf8_lossy(&removed.stderr)
    );
    assert!(!literal.exists(), "the literal store was removed");
    assert_eq!(
        std::fs::read(&redirect_target).unwrap(),
        before,
        "the redirect target survives the removal byte-identical"
    );
}

// _(Exit-code taxonomy: ownership refusal is distinct)_ — a valid SQLite file at the `--db` path
// that c10r did not create is refused with the unrecognized-store code, distinct from both the
// no-index code (nothing is there) and the incompatible-store code (rebuild would fix it) — the two
// it must not be confused with, since the remedy here is the opposite: do not build here at all.
#[test]
fn unrecognized_store_is_its_own_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE t (x)").unwrap();
    drop(conn);

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["get", "net::Client"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(6),
        "a file c10r did not create is the unrecognized-store code: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

// _(Closed flag vocabulary: alias-rejection literal against the binary)_ — the banned `--format`
// alias, run against the actual built binary rather than only inferred from the closed clap-tree
// vocabulary walk, is rejected as a usage error.
#[test]
fn banned_format_alias_is_rejected_by_the_binary() {
    let out = c10r()
        .args(["--db", "/nonexistent/index.db", "--format=json", "find", "x"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(2),
        "the banned --format alias is rejected as a usage error, not silently honored: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

// _(Indexer/setup-failure class: an unresolvable Python environment)_ — a Python-manifested workspace
// with no resolvable interpreter environment (no `--environment`, no `$VIRTUAL_ENV`, no `.venv`/`venv`
// directory) is a setup failure — the same recovery class as an unavailable adapter — so it exits
// with the indexer/setup-failure code, not a generic failure.
#[test]
fn unresolvable_python_environment_is_the_indexer_setup_code() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("pyproject.toml"),
        "[project]\nname = \"x\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let db = dir.path().join("index.db");

    let out = c10r()
        .current_dir(dir.path())
        .env_remove("VIRTUAL_ENV")
        .arg("--db")
        .arg(&db)
        .arg("build")
        .arg(dir.path())
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(5),
        "an unresolvable Python environment is the indexer/setup-failure code: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no Python environment resolved"),
        "the diagnostic says no Python environment resolved: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!db.exists(), "the failed build created no index");
}

/// Stamp `user_version` on a store carrying c10r's ownership marker, so the file is c10r's own and
/// the schema-version guard (not the ownership guard) decides the refusal.
fn write_marked_store(db: &Path, user_version: i64) {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.pragma_update(
        None,
        "application_id",
        silent_cartographer::graph::store::APPLICATION_ID,
    )
    .unwrap();
    conn.pragma_update(None, "user_version", user_version).unwrap();
}

/// Run `get` against the store at `db` and return its exit code and stderr text.
fn get_stderr(dir: &Path, db: &Path) -> (Option<i32>, String) {
    let out = c10r()
        .current_dir(dir)
        .arg("--db")
        .arg(db)
        .args(["get", "net::Client"])
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

// _(Incompatible index stores are replaced or refused, never half-used: A query against a newer store
// names the upgrade)_ — the refusal names both versions, upgrading c10r and `--db`, and does not
// offer a build as the fix.
#[test]
fn a_query_against_a_newer_store_names_the_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let expected = silent_cartographer::graph::schema::SCHEMA_VERSION;
    let newer = expected + 1;
    write_marked_store(&db, newer);

    let (code, stderr) = get_stderr(dir.path(), &db);

    assert_eq!(code, Some(4), "stderr: {stderr}");
    assert!(
        stderr.contains(&format!("version {newer}")),
        "names the store's version: {stderr}"
    );
    assert!(
        stderr.contains(&format!("version {expected}")),
        "names the binary's version: {stderr}"
    );
    assert!(stderr.contains("Upgrade c10r"), "names the upgrade: {stderr}");
    assert!(stderr.contains("--db"), "names the alternative path: {stderr}");
    assert!(
        !stderr.contains("Run `c10r build`"),
        "does not offer a build as the fix: {stderr}"
    );
}

// _(Incompatible index stores are replaced or refused, never half-used)_ — an older store's refusal
// names both versions and the rebuild.
#[test]
fn a_query_against_an_older_store_names_the_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let expected = silent_cartographer::graph::schema::SCHEMA_VERSION;
    write_marked_store(&db, 1);

    let (code, stderr) = get_stderr(dir.path(), &db);

    assert_eq!(code, Some(4), "stderr: {stderr}");
    assert!(stderr.contains("version 1"), "names the store's version: {stderr}");
    assert!(
        stderr.contains(&format!("version {expected}")),
        "names the binary's version: {stderr}"
    );
    assert!(stderr.contains("`c10r build`"), "names the rebuild: {stderr}");
}

// A dependent (`open` uses `connect`) whose symbol row is gone is a damaged index; the query is refused with the forced
// build as the remedy, because a plain build reports unchanged sources current and repairs nothing.
#[test]
fn a_damaged_index_names_the_forced_build() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.pragma_update(None, "foreign_keys", false).unwrap();
    conn.execute(
        "DELETE FROM symbols WHERE canonical_id = ?1",
        ["op-ws::mycrate::net::open"],
    )
    .unwrap();
    drop(conn);

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["trace", "net::Client::connect", "--relation", "dependents"])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_ne!(
        out.status.code(),
        Some(0),
        "stderr: {stderr} stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(stderr.contains("damaged"), "says the index is damaged: {stderr}");
    assert!(
        stderr.contains("op-ws::mycrate::net::open"),
        "names the symbol the dependency edge points at: {stderr}"
    );
    assert!(
        stderr.contains("c10r build --force"),
        "names the forced build: {stderr}"
    );
    assert!(
        stderr.contains("not answered"),
        "says the query was not answered: {stderr}"
    );
}

/// Run `args` against a fixture store after `sql` has edited it, returning the failure's standard
/// error. Foreign keys are off for the edit so the store can be made inconsistent.
fn stderr_of_query_on_edited_store(sql: &str, args: &[&str]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.pragma_update(None, "foreign_keys", false).unwrap();
    conn.execute_batch(sql).unwrap();
    drop(conn);

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(args)
        .output()
        .unwrap();
    assert_ne!(out.status.code(), Some(0), "the query is refused");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

// A stored symbol class no enum accepts is reported as an index this binary cannot read: the message
// says the read failed, names the stored value, and names the forced build.
#[test]
fn an_unreadable_stored_class_names_the_value_and_the_forced_build() {
    let stderr = stderr_of_query_on_edited_store(
        "UPDATE symbols SET class = 'bogus-class'",
        &["get", "net::Client::connect", "--detail", "location"],
    );
    assert!(
        stderr.contains("could not read the index"),
        "says the read failed: {stderr}"
    );
    assert!(stderr.contains("bogus-class"), "names the stored value: {stderr}");
    assert!(
        stderr.contains("c10r build --force"),
        "names the forced build: {stderr}"
    );
}

/// The `--help` text of `args` from the built binary, with line wrapping collapsed to single spaces.
fn help_text(args: &[&str]) -> String {
    let out = c10r().args(args).arg("--help").output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// `trace --help` and `impact --help` scope an empty reference-derived answer to resolved instances
// and make no definite claim for those relations.
#[test]
fn help_scopes_an_empty_answer_to_resolved_instances() {
    let trace = help_text(&["trace"]);
    let (reference_derived, structural) = trace
        .split_once("`implementers` and `implements` leave out implementations that macros generate")
        .expect("trace help states what the implementation relations leave out");
    assert!(
        reference_derived.contains("`tests` means no resolved instance was recorded"),
        "trace help: {reference_derived}"
    );
    for word in ["definite", "complete"] {
        assert!(
            !reference_derived.contains(word),
            "trace help makes no {word} claim for the reference-derived relations: {reference_derived}"
        );
    }
    assert!(
        structural.contains("An empty answer of `containers` or `contains` is a definite none"),
        "trace help: {structural}"
    );

    let impact = help_text(&["impact"]);
    assert!(
        impact.contains("no resolved dependent was recorded"),
        "impact help: {impact}"
    );
    for word in ["definite", "complete"] {
        assert!(!impact.contains(word), "impact help makes no {word} claim: {impact}");
    }
}

/// A Rust workspace at `dir` whose `long_body` function has a body far larger than a small chunk
/// size, built through the built binary with the real `rust-analyzer` and `build_args`. `None` (after
/// a `SKIP` line) when `rust-analyzer` is not installed.
fn build_long_body_workspace(dir: &Path, db: &Path, build_args: &[&str]) -> Option<std::process::Output> {
    let present = silent_cartographer::semantic::rust_adapter::RustAdapter::new("rust-analyzer").is_ok();
    if !support::tool_present_or_skip(present, "rust-analyzer not installed") {
        return None;
    }
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"chunkcrate\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let statements: String = (0..60)
        .map(|i| format!("    total += {i} * 7 + compute_step_{i}(total);\n"))
        .collect();
    let helpers: String = (0..60)
        .map(|i| format!("fn compute_step_{i}(x: u64) -> u64 {{ x + {i} }}\n"))
        .collect();
    std::fs::write(
        dir.join("src/lib.rs"),
        format!("pub fn long_body() -> u64 {{\n    let mut total = 0u64;\n{statements}    total\n}}\n{helpers}"),
    )
    .unwrap();
    let root = std::fs::canonicalize(dir).unwrap();
    Some(
        c10r()
            .current_dir(dir)
            .arg("--db")
            .arg(db)
            .arg("build")
            .arg(&root)
            .args(build_args)
            .output()
            .unwrap(),
    )
}

// _(Scenario: Supplied values take effect)_ — a build run with an explicit chunk size and overlap
// completes, and the store reports those values, not the defaults, as the parameters in effect.
#[test]
fn supplied_chunk_parameters_are_recorded_by_the_build() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    // A stub analyzer stands in for the real one: the recorded parameters do not depend on what is
    // indexed.
    let stub = support::write_indexing_stub(dir.path(), "rust-analyzer-stub", "9.9.9");
    let build = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("build")
        .arg(dir.path())
        .arg("--rust-analyzer")
        .arg(&stub)
        .args(["--language", "rust", "--chunk-size", "96", "--chunk-overlap", "12"])
        .output()
        .unwrap();
    assert_eq!(
        build.status.code(),
        Some(0),
        "the build completes: {}",
        String::from_utf8_lossy(&build.stderr)
    );

    let status = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "status"])
        .output()
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap_or_else(|e| {
        panic!(
            "status emits JSON ({e}): {}{}",
            String::from_utf8_lossy(&status.stdout),
            String::from_utf8_lossy(&status.stderr)
        )
    });
    let semantic = &parsed["semantic_index"];
    assert_eq!(semantic["chunk_size"].as_u64(), Some(96), "recorded size: {parsed}");
    assert_eq!(
        semantic["chunk_overlap"].as_u64(),
        Some(12),
        "recorded overlap: {parsed}"
    );
}

// _(Scenario: No chunk exceeds the supplied size)_ — a symbol whose content far exceeds the supplied
// chunk size is embedded as several chunks, none over the size, header included. The store keeps the
// vectors but not the chunk texts, so the chunks are re-derived from the persisted tiers under the
// supplied parameters, as `persisted_chunk_vectors_match_the_header_carrying_chunks` does below the
// CLI; each re-derived chunk's token count is measured with the embedding tokenizer, and each must
// embed to the vector the build persisted, which ties the measured text to what the build embedded.
#[test]
fn no_chunk_the_build_embeds_exceeds_the_supplied_size() {
    use silent_cartographer::graph::chunk::{ChunkParams, PassageHeader, split_passage};
    use silent_cartographer::graph::corpus::{CorpusSource, assemble};
    use silent_cartographer::graph::embed::{count_tokens, embed, vector_bytes};
    use silent_cartographer::graph::range::ByteSpan;
    use silent_cartographer::graph::store::{GraphStore, PersistedClass};
    use silent_cartographer::graph::syntax::{Language, SyntaxTree};

    const SIZE: usize = 64;
    const OVERLAP: usize = 8;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let (size_arg, overlap_arg) = (SIZE.to_string(), OVERLAP.to_string());
    let Some(build) = build_long_body_workspace(
        dir.path(),
        &db,
        &["--chunk-size", &size_arg, "--chunk-overlap", &overlap_arg],
    ) else {
        return;
    };
    assert_eq!(
        build.status.code(),
        Some(0),
        "the build completes: {}",
        String::from_utf8_lossy(&build.stderr)
    );

    let store = GraphStore::open(&db).unwrap();
    let row = store
        .symbols_by_shortname("long_body")
        .unwrap()
        .into_iter()
        .find(|row| row.class == PersistedClass::InWorkspace)
        .expect("the long function is persisted");
    let id = row.canonical_id.clone();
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
    let text = std::fs::read_to_string(dir.path().join("src/lib.rs")).unwrap();
    let tree = SyntaxTree::parse(&text, Language::Rust).unwrap();
    let (_, span) = passage
        .content_location
        .clone()
        .expect("a leaf's content has a location");
    let header = PassageHeader {
        identity: &passage.header_identity,
        documentation: passage.documentation.as_deref(),
    };
    let params = ChunkParams {
        chunk_size: SIZE,
        overlap: OVERLAP,
    };
    let chunks = split_passage(&header, &passage.content, Some((&tree, span)), &params);

    let stored = store.chunk_vectors_of(&id).unwrap();
    assert!(chunks.len() > 1, "the long body splits into several chunks");
    assert_eq!(stored.len(), chunks.len(), "one persisted vector per chunk");
    for (chunk, stored_bytes) in chunks.iter().zip(&stored) {
        let tokens = count_tokens(&chunk.text);
        assert!(
            tokens <= SIZE,
            "a chunk of {tokens} tokens exceeds the supplied size {SIZE}: {}",
            chunk.text
        );
        assert_eq!(
            *stored_bytes,
            vector_bytes(&embed(&chunk.text)),
            "the persisted vector is the embedding of the measured chunk"
        );
    }
}

// _(Exit-code taxonomy: ownership refusal is distinct)_ — a `build` aimed at a `--db` path holding a
// SQLite file c10r did not create is refused with the unrecognized-store code, and the foreign file
// is left byte-for-byte unchanged.
#[test]
fn build_refuses_a_foreign_store_and_leaves_it_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1)")
        .unwrap();
    drop(conn);
    let before = std::fs::read(&db).unwrap();
    // The build resolves the analyzer before it opens the store; a stub keeps the test independent of a real one.
    let stub_dir = tempfile::tempdir().unwrap();
    let stub = support::write_indexing_stub(stub_dir.path(), "rust-analyzer", "1.85.0");

    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"foreigncrate\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/lib.rs"), "pub fn f() {}\n").unwrap();

    let out = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .arg("build")
        .arg(dir.path())
        .arg("--rust-analyzer")
        .arg(&stub)
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(6),
        "build over a file c10r did not create is the unrecognized-store code: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read(&db).unwrap(), before, "the foreign file is unchanged");
}

// _(Output stream discipline: Answer and diagnostics are separated)_ — a build under `--json` that
// takes a store over from another workspace emits both an answer and a diagnostic: the standard
// output is the JSON answer alone, free of the warning text, and the warning lands on standard error.
#[test]
fn a_json_build_keeps_its_handoff_warning_off_standard_output() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(
        elsewhere.path().join("Cargo.toml"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let stub = support::write_indexing_stub(elsewhere.path(), "rust-analyzer-stub", "9.9.9");

    let out = c10r()
        .current_dir(elsewhere.path())
        .arg("--db")
        .arg(&db)
        .args(["--workspace", "op-ws", "--json", "build"])
        .arg(elsewhere.path())
        .arg("--rust-analyzer")
        .arg(&stub)
        .args(["--language", "rust"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(0),
        "the build completes: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    serde_json::from_slice::<serde_json::Value>(&out.stdout)
        .unwrap_or_else(|e| panic!("standard output is the JSON answer alone ({e}): {stdout}"));
    assert!(
        !stdout.contains("warning:"),
        "the warning is not on standard output: {stdout}"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("warning:"),
        "the warning is on standard error: {stderr}"
    );
}

// _(A query command's content bound at the command layer)_ — `search` refuses an explicit
// `--max-lines` at a detail that carries no content, naming the flag and the details that accept it,
// and accepts the same flag at a content-bearing detail.
#[test]
fn search_refuses_an_explicit_max_lines_at_location_detail() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let refused = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["search", "connect", "--detail", "location", "--max-lines", "5"])
        .output()
        .unwrap();
    assert_eq!(
        refused.status.code(),
        Some(2),
        "an explicit --max-lines at location detail is a usage error: {}",
        String::from_utf8_lossy(&refused.stderr)
    );
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains("--max-lines") && stderr.contains("signature") && stderr.contains("body"),
        "the refusal names the flag and the accepting details: {stderr}"
    );

    let accepted = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["search", "connect", "--detail", "body", "--max-lines", "5"])
        .output()
        .unwrap();
    assert_eq!(
        accepted.status.code(),
        Some(0),
        "the same flag at a content-bearing detail is accepted: {}",
        String::from_utf8_lossy(&accepted.stderr)
    );
}

// _(A query command's bounds at the command layer)_ — `search --limit 0` is unbounded and a non-zero
// `--limit` bounds the page and discloses truncation; `--max-lines 0` is unbounded content and a
// non-zero `--max-lines` bounds each row's content.
#[test]
fn search_limit_and_max_lines_zero_mean_unbounded() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());
    let search = |args: &[&str]| -> serde_json::Value {
        let out = c10r()
            .current_dir(dir.path())
            .arg("--db")
            .arg(&db)
            .args(["--json", "search", "net open connect client"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("the --json answer parses")
    };

    let bounded = search(&["--limit", "1"]);
    assert_eq!(bounded["outcome"]["results"].as_array().unwrap().len(), 1);
    assert_eq!(bounded["page"]["truncated"], true, "a non-zero limit bounds the page");
    let unbounded = search(&["--limit", "0"]);
    assert!(
        unbounded["outcome"]["results"].as_array().unwrap().len() > 1,
        "a zero limit returns every row: {unbounded}"
    );
    assert_ne!(unbounded["page"]["truncated"], true, "a zero limit does not truncate");

    // `open` is the fixture's multi-line function (five lines).
    let content_lines = |answer: &serde_json::Value| -> usize {
        answer["outcome"]["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["symbol"]["name"] == "open")
            .expect("the multi-line function is a result")["content"]
            .as_str()
            .unwrap()
            .lines()
            .count()
    };
    let one_line = search(&["--limit", "0", "--detail", "body", "--max-lines", "1"]);
    let all_lines = search(&["--limit", "0", "--detail", "body", "--max-lines", "0"]);
    assert_eq!(content_lines(&one_line), 1, "a non-zero --max-lines bounds the content");
    assert_eq!(
        content_lines(&all_lines),
        5,
        "--max-lines 0 leaves the content unbounded"
    );
}

// _(Mutual nearest pairs: A mutual pair is listed once)_ — `similar --mutual` takes no subject and
// answers with pairs, not with the one-subject answer: `similar` without a subject is a usage error,
// while `--mutual` lists the two sibling methods as one pair.
#[test]
fn similar_mutual_runs_the_mutual_answer() {
    let dir = tempfile::tempdir().unwrap();
    let db = build_fixture_db(dir.path());

    let plain = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "similar"])
        .output()
        .unwrap();
    assert_eq!(
        plain.status.code(),
        Some(2),
        "the one-subject answer needs a subject: {}",
        String::from_utf8_lossy(&plain.stderr)
    );

    let mutual = c10r()
        .current_dir(dir.path())
        .arg("--db")
        .arg(&db)
        .args(["--json", "similar", "--mutual"])
        .output()
        .unwrap();
    assert_eq!(
        mutual.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&mutual.stderr)
    );
    let answer: serde_json::Value = serde_json::from_slice(&mutual.stdout).expect("the --json answer parses");
    let pairs = answer["outcome"]["results"].as_array().expect("the answer lists pairs");
    let names: Vec<(&str, &str)> = pairs
        .iter()
        .map(|pair| {
            (
                pair["lower"]["symbol"]["name"].as_str().unwrap_or_default(),
                pair["upper"]["symbol"]["name"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert!(
        names.contains(&("connect", "disconnect")) || names.contains(&("disconnect", "connect")),
        "the sibling methods are listed as one pair: {names:?}"
    );
}
