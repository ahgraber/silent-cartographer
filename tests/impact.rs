//! Process-level tests for `impact`: seeding from a git diff (working tree, staged, and revision
//! range modes, plus rename/delete resolution at the pre-change path), the exit taxonomy for the git
//! boundary, the freshness/recovery grading of the answer, and the shared output contract (JSON/human
//! parity, result-set bounding, and the uncapped diff capture).
//!
//! These drive the built `c10r` binary through `std::process::Command`, exactly as
//! `tests/output_bounding.rs` and `tests/surface_manifest.rs` do (`Command::new(env!("CARGO_BIN_EXE_c10r"))`,
//! never the ambient `c10r` on `PATH`). A live `rust-analyzer` is not available in this environment,
//! so every index here is built the way the existing tests build one: `build_from_index` over a
//! hand-built `ExtractedIndex`, with source text written to disk so the diff's byte offsets and the
//! index's persisted spans agree.
//!
//! Every git invocation *this file* makes to set up a throwaway repository is isolated from the
//! developer's own git config (`GIT_CONFIG_GLOBAL`/`GIT_CONFIG_SYSTEM`/`GIT_CONFIG_NOSYSTEM`, plus an
//! explicit `-c user.*`/`commit.gpgsign=false` on every commit). The `c10r` invocations under test
//! deliberately do NOT stub git config: they exercise the real git boundary as a caller's own
//! environment would present it, and none of the operations `run_impact` performs (`rev-parse`,
//! `diff`, `show`, `ls-files`) needs a committer identity or a signature.

mod support;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use silent_cartographer::commands::{build_from_index, collect_rust_sources, resolve_workspace};
use silent_cartographer::graph::range::PositionIndex;
use silent_cartographer::graph::syntax::Language;
use silent_cartographer::identity::{Descriptor, DescriptorSegment, SegmentKind};
use silent_cartographer::semantic::model::{
    ExtractedIndex, ExtractedOccurrence, ExtractedSymbol, OccurrenceRole, PositionEncoding, SourceDocument,
    SourceRange, SymbolClass, SymbolKind,
};

// A throwaway git repository, isolated from the developer's own git config.

/// A throwaway git repository for one test, with a root commit so `HEAD` always resolves.
struct TestRepo {
    dir: tempfile::TempDir,
}

impl TestRepo {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = TestRepo { dir };
        repo.git(&["init", "-q"]);
        repo.git(&[
            "-c",
            "user.email=impact-test@example.com",
            "-c",
            "user.name=Impact Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-q",
            "-m",
            "root",
        ]);
        repo
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Run `git <args>` in this repository, isolated from the developer's own config.
    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(self.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?} failed in {:?}", self.path());
    }

    /// Write `rel` (workspace-relative, `/`-separated) with `content`, creating parent directories.
    fn write(&self, rel: &str, content: &str) {
        let path = self.path().join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }

    fn commit_all(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&[
            "-c",
            "user.email=impact-test@example.com",
            "-c",
            "user.name=Impact Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            message,
        ]);
    }

    fn head(&self) -> String {
        let output = Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(self.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git runs");
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    /// A fresh invocation of the built binary, run in this repository. Deliberately does not stub
    /// git config: the invocation exercises the real git boundary `run_impact` drives, none of whose
    /// operations (`rev-parse`, `diff`, `show`, `ls-files`) needs a committer identity.
    fn c10r(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_c10r"));
        cmd.current_dir(self.path());
        cmd
    }
}

/// The workspace identity `build_from_index`/`run_impact` must agree on: the same derivation
/// `resolve_workspace(None, root)` performs (the canonicalized root's directory name).
fn workspace_id(repo: &TestRepo) -> String {
    resolve_workspace(None, repo.path()).unwrap().as_str().to_string()
}

// The index fixture: the shared `net.rs` fixture plus a second, independent module.

/// A second, independent module (`other/extra.rs`), alongside the shared `net.rs` fixture, so a
/// path-narrowing test has a second directory whose edit would otherwise also seed something.
fn extra_source() -> &'static str {
    "mod extra {\n    pub fn helper() {}\n}\n"
}

/// The shared `net.rs` fixture's index, extended with `extra::helper`.
fn extended_fixture_index() -> ExtractedIndex {
    let mut index = support::fixture_index();
    index.documents.push(SourceDocument {
        path: "other/extra.rs".to_string(),
        encoding: PositionEncoding::Utf8,
    });
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "mycrate",
            vec![DescriptorSegment::new("extra", SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "other/extra.rs".to_string(),
            range: SourceRange::new(0, 4, 0, 9),
            role: OccurrenceRole::Definition,
        }],
    });
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "mycrate",
            vec![
                DescriptorSegment::new("extra", SegmentKind::Module),
                DescriptorSegment::new("helper", SegmentKind::Method),
            ],
        )),
        kind: SymbolKind::Function,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "other/extra.rs".to_string(),
            range: SourceRange::new(1, 11, 1, 17),
            role: OccurrenceRole::Definition,
        }],
    });
    index
}

/// The sources matching [`extended_fixture_index`].
fn base_sources() -> Vec<(String, String)> {
    vec![
        (support::DOC.to_string(), support::SOURCE.to_string()),
        ("other/extra.rs".to_string(), extra_source().to_string()),
    ]
}

/// A repository with the fixture sources committed and an index built to match them exactly:
/// `(repo, db path, workspace identity)`.
fn setup_repo_with_index() -> (TestRepo, PathBuf, String) {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    repo.commit_all("add fixture sources");

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &base_sources()).unwrap();
    (repo, db, ws)
}

/// Replace 1-based `line` of `source` with `new_line`.
fn edit_line(source: &str, line: usize, new_line: &str) -> String {
    let mut lines: Vec<&str> = source.lines().collect();
    lines[line - 1] = new_line;
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Run `impact --json <args>` against `db` in `repo`.
fn run_impact(repo: &TestRepo, db: &Path, args: &[&str]) -> std::process::Output {
    repo.c10r()
        .arg("--db")
        .arg(db)
        .arg("--json")
        .arg("impact")
        .args(args)
        .output()
        .unwrap()
}

/// Run `impact <args>` without `--json`, returning the human projection on standard output. Styling
/// is disabled so an assertion reads the text rather than the escape sequences wrapping it.
fn run_impact_human(repo: &TestRepo, db: &Path, args: &[&str]) -> String {
    let out = repo
        .c10r()
        .arg("--db")
        .arg(db)
        .args(["--color", "never", "impact"])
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

/// Run `impact --json <args>` and parse the answer, asserting success.
fn run_impact_json(repo: &TestRepo, db: &Path, args: &[&str]) -> serde_json::Value {
    let out = run_impact(repo, db, args);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("the --json answer parses")
}

/// The sole report of a found `impact` answer.
fn report(answer: &serde_json::Value) -> &serde_json::Value {
    &answer["outcome"]["results"][0]
}

/// The `name` of every seed in a report, in serialized order.
fn seed_names(report: &serde_json::Value) -> Vec<String> {
    report["seeds"]
        .as_array()
        .expect("a seeds array")
        .iter()
        .map(|s| s["symbol"]["name"].as_str().unwrap().to_string())
        .collect()
}

/// The `name` of every detailed dependent in a report, in serialized order.
fn dependent_names(report: &serde_json::Value) -> Vec<String> {
    report["dependents"]["detail"]
        .as_array()
        .expect("a dependents detail array")
        .iter()
        .map(|d| d["symbol"]["name"].as_str().unwrap().to_string())
        .collect()
}

// _(Working-tree default mode)_ — editing an indexed symbol in the working tree returns that
// symbol's dependents in the default mode. `Client` is referenced from `open` (a `uses` edge, from
// both its return type and its constructor call), so `open` appears.
#[test]
fn working_tree_default_mode_returns_dependents() {
    let (repo, db, _ws) = setup_repo_with_index();
    let edited = edit_line(support::SOURCE, 2, "    pub struct Client; // touched");
    repo.write(support::DOC, &edited);

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    assert_eq!(report["seed_mode"], "working_tree");
    assert_eq!(seed_names(report), vec!["Client".to_string()]);
    assert_eq!(dependent_names(report), vec!["open".to_string()]);
}

// _(Signature-only edit)_ — editing `connect`'s own declaration line seeds `connect`, whose
// dependents are exactly its callers (`open`). This scenario also has nothing else touched, so it
// doubles as the "index matches the diff-reverted set" exactness check: the answer is graded exact.
#[test]
fn signature_only_edit_returns_callers() {
    let (repo, db, _ws) = setup_repo_with_index();
    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["connect".to_string()]);
    assert_eq!(dependent_names(report), vec!["open".to_string()]);
    assert_eq!(
        report["exactness"], "exact",
        "the reverted source set matches what the index was built from: {report}"
    );
}

// _(Staged mode)_ — with `connect`'s edit staged and a separate, unstaged edit to `disconnect` in
// the same file, `--staged` seeds only the staged change.
#[test]
fn staged_mode_seeds_only_the_staged_edit() {
    let (repo, db, _ws) = setup_repo_with_index();

    let connect_edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &connect_edited);
    repo.git(&["add", support::DOC]);

    let both_edited = edit_line(&connect_edited, 5, "        pub fn disconnect(&self, extra: bool) {}");
    repo.write(support::DOC, &both_edited);

    let answer = run_impact_json(&repo, &db, &["--staged"]);
    let report = report(&answer);
    assert_eq!(report["seed_mode"], "staged");
    assert_eq!(
        seed_names(report),
        vec!["connect".to_string()],
        "the unstaged disconnect edit is invisible to --staged: {report}"
    );
}

// _(Revision range)_ — a two-dot revision range seeds the symbol changed across it.
#[test]
fn revision_range_seeds_the_symbol_changed_across_the_range() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    repo.commit_all("commit1: fixture sources");
    let sha1 = repo.head();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);
    repo.commit_all("commit2: edit connect");

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &base_sources()).unwrap();

    let range = format!("{sha1}..HEAD");
    let answer = run_impact_json(&repo, &db, &[&range]);
    let report = report(&answer);
    assert_eq!(report["seed_mode"], "range");
    assert_eq!(report["base_revision"], sha1);
    assert_eq!(seed_names(report), vec!["connect".to_string()]);
    assert_eq!(dependent_names(report), vec!["open".to_string()]);
}

// _(Path narrowing)_ — trailing `--` path narrowing restricts the seed to the named directory: with
// both `net.rs` (under `src/`) and `extra.rs` (under `other/`) edited, narrowing to `src` seeds only
// `connect`.
#[test]
fn path_narrowing_restricts_the_seed_to_the_named_directory() {
    let (repo, db, _ws) = setup_repo_with_index();
    let net_edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &net_edited);
    repo.write("other/extra.rs", "mod extra {\n    pub fn helper(extra: bool) {}\n}\n");

    let answer = run_impact_json(&repo, &db, &["--", "src"]);
    let report = report(&answer);
    assert_eq!(
        seed_names(report),
        vec!["connect".to_string()],
        "narrowing to src/ excludes the other/extra.rs edit: {report}"
    );
}

// _(Rename plus edit)_ — with an index matching the pre-change state, a change that renames a file
// and edits a symbol inside it resolves that symbol at its pre-change path and returns its
// dependents.
#[test]
fn rename_plus_edit_resolves_at_the_pre_change_path() {
    let (repo, db, _ws) = setup_repo_with_index();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    std::fs::remove_file(repo.path().join(support::DOC)).unwrap();
    repo.write("src/net_renamed.rs", &edited);
    // Stage the rename: git only performs rename detection between paths visible to the diff it is
    // computing, and an untracked new path is invisible to a plain `git diff` regardless of mode.
    // Staging it is still observed by the working-tree default mode, since `git diff HEAD` reports
    // the total change (staged and unstaged together) against `HEAD`.
    repo.git(&["add", "-A"]);

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["connect".to_string()]);
    assert_eq!(dependent_names(report), vec!["open".to_string()]);
}

// _(Deleted symbol)_ — with an index matching the pre-change state, deleting the indexed file still
// resolves every declaration it held from the pre-change side and reports their dependents. The
// inline module `net` is one of them: it fills the file, and it is still not the file's own module.
#[test]
fn deleted_symbol_resolves_from_the_pre_change_side() {
    let (repo, db, _ws) = setup_repo_with_index();
    std::fs::remove_file(repo.path().join(support::DOC)).unwrap();

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    let mut seeds = seed_names(report);
    seeds.sort();
    assert_eq!(
        seeds,
        vec![
            "Client".to_string(),
            "connect".to_string(),
            "disconnect".to_string(),
            "net".to_string(),
            "open".to_string(),
        ],
        "the whole deleted file's declarations resolve from the pre-change side: {report}"
    );
    assert!(
        dependent_names(report).contains(&"open".to_string()),
        "connect's and Client's dependent (open) is reported: {report}"
    );
}

// _(Deleted symbol)_ — removing one declaration from a file that survives still resolves that
// declaration from the pre-change side and reports its dependents: `open` calls `connect`.
#[test]
fn a_declaration_removed_from_a_surviving_file_resolves_to_its_dependents() {
    let (repo, db, _ws) = setup_repo_with_index();
    let mut lines: Vec<&str> = support::SOURCE.lines().collect();
    assert!(lines[3].contains("fn connect"), "the fixture's line 4 declares connect");
    lines.remove(3);
    let mut edited = lines.join("\n");
    edited.push('\n');
    repo.write(support::DOC, &edited);

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["connect".to_string()], "{report}");
    assert_eq!(dependent_names(report), vec!["open".to_string()], "{report}");
}

// _(Absent git)_ — with no `git` reachable on `PATH`, `impact` exits with the indexer/setup-failure
// code and names the missing tool.
#[test]
fn absent_git_exits_setup_failure() {
    let repo = TestRepo::new();
    let empty_path = tempfile::tempdir().unwrap();

    let out = repo
        .c10r()
        .env("PATH", empty_path.path())
        .arg("--db")
        .arg(repo.path().join(".c10r/index.db"))
        .arg("impact")
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(5), "absent git is a setup failure");
    let stderr = String::from_utf8_lossy(&out.stderr);
    // The distinctive part of the absent-git diagnostic, not the bare word `git`: the
    // not-a-worktree message names `git` too, so matching on that alone would pass even if an
    // unspawnable executable were reclassified as "this directory is not a worktree".
    assert!(
        stderr.contains("git could not be run"),
        "the diagnostic names the missing tool as unrunnable, not the directory as a non-worktree: {stderr}"
    );
}

// _(Not a git worktree)_ — a directory outside any git repository exits with the same setup-failure
// code.
#[test]
fn non_worktree_directory_exits_setup_failure() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_c10r"))
        .current_dir(dir.path())
        .arg("--db")
        .arg(dir.path().join(".c10r/index.db"))
        .arg("impact")
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(5), "not a worktree is a setup failure");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("worktree"),
        "the diagnostic names the problem: {stderr}"
    );
    let absolute = dir.path().canonicalize().unwrap();
    assert!(
        stderr.contains(&absolute.display().to_string()),
        "the diagnostic names the directory by its absolute path, not `.`: {stderr}"
    );
}

/// Write an executable shell script named `git` into `dir` that sleeps far past the bounded
/// deadline, standing in for a wedged `git` on `PATH`.
#[cfg(unix)]
fn write_hanging_git_stub(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join("git");
    std::fs::write(&path, "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\nexec sleep 300\n").unwrap();
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).unwrap();
}

// _(Hanging git)_ — a `git` that never answers still exits with the setup-failure code within a
// bounded window, never an indefinite hang.
#[cfg(unix)]
#[test]
fn hanging_git_exits_setup_failure_within_a_bounded_window() {
    let repo = TestRepo::new();
    let bin_dir = tempfile::tempdir().unwrap();
    write_hanging_git_stub(bin_dir.path());

    let start = Instant::now();
    let out = repo
        .c10r()
        .env("PATH", bin_dir.path())
        .arg("--db")
        .arg(repo.path().join(".c10r/index.db"))
        .arg("impact")
        .output()
        .unwrap();
    let elapsed = start.elapsed();

    assert!(
        elapsed < Duration::from_secs(60),
        "the git boundary is bounded, not waited on indefinitely: {elapsed:?}"
    );
    assert_eq!(out.status.code(), Some(5), "a hanging git is a setup failure");
    // The exit code alone does not separate a wedged `git` from the other two setup failures, both
    // of which exit 5 as well: a regression that reported a stub which never answers as "not a git
    // worktree" would keep this test green without the diagnostic assertion.
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("did not answer within 10 s"),
        "the diagnostic reports a timeout, not a misclassified worktree failure: {stderr}"
    );
}

// _(Bad revspec)_ — a malformed revision spec exits with the usage code, decided before the store
// (here, absent) is ever opened: a nonexistent `--db` would surface as the no-index code if the
// store were opened first.
#[test]
fn bad_revspec_exits_usage_before_any_traversal() {
    let repo = TestRepo::new();
    let out = run_impact(
        &repo,
        &repo.path().join(".c10r/index.db"),
        &["not-a-real-revision-at-all"],
    );
    assert_eq!(
        out.status.code(),
        Some(2),
        "a bad revspec is a usage error, decided before the absent index would otherwise fire: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The fixture source with a comment line added after the closing brace of `mod net`, where the
/// only declaration that contains it is the file's own module.
fn source_with_a_comment_outside_every_declaration() -> String {
    let mut lines: Vec<&str> = support::SOURCE.lines().collect();
    assert_eq!(
        lines.last(),
        Some(&"}"),
        "the fixture ends with the closing brace of `mod net`"
    );
    lines.push("// just a comment");
    let mut edited = lines.join("\n");
    edited.push('\n');
    edited
}

// _(Comment-only change)_ — a change that adds a comment line outside every declaration exits 0 and
// reports the typed-empty answer, not the file module's whole dependent set.
#[test]
fn comment_only_change_exits_success_with_typed_empty_answer() {
    let (repo, db, _ws) = setup_repo_with_index();
    repo.write(support::DOC, &source_with_a_comment_outside_every_declaration());

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    assert_eq!(report["seed_outcome"], "no_indexed_symbol_touched");
    assert!(seed_names(report).is_empty(), "{report}");
    assert!(
        dependent_names(report).is_empty(),
        "a definite none carries no dependents: {report}"
    );
    assert!(
        report["unmappable"].is_null(),
        "a region in a held document with no declaration is not unmappable: {report}"
    );
    assert_eq!(
        answer["ordering"], "ranked",
        "a typed-empty answer discloses the ordering in effect: {answer}"
    );
}

// _(An impact answer that touches no indexed symbol stays definite)_ — a comment-only diff renders the
// definite none line and does not claim to have looked for dependents.
#[test]
fn a_comment_only_diff_renders_the_definite_none_line() {
    let (repo, db, _ws) = setup_repo_with_index();
    repo.write(support::DOC, &source_with_a_comment_outside_every_declaration());

    let text = run_impact_human(&repo, &db, &[]);
    assert!(
        text.contains("none: the change touches nothing the graph tracks (a definite none)"),
        "{text}"
    );
    assert!(!text.contains("no resolved dependent recorded"), "{text}");
}

// _(An insertion seeds the innermost declaration that contains it)_ — a line added between the
// declarations inside `mod net` belongs to that module. `net` fills the file, and it is still a
// declaration with a header, unlike the file's own module, so it is the seed.
#[test]
fn a_line_inserted_inside_an_inline_module_seeds_that_module() {
    let (repo, db, _ws) = setup_repo_with_index();
    let mut lines: Vec<&str> = support::SOURCE.lines().collect();
    assert!(lines[5].trim() == "}", "the fixture's line 6 closes the `impl` block");
    lines.insert(6, "    // just a comment");
    let mut edited = lines.join("\n");
    edited.push('\n');
    repo.write(support::DOC, &edited);

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["net".to_string()], "{report}");
    assert!(
        report["unmappable"].is_null(),
        "an insertion that parses is resolved, not unmappable: {report}"
    );
}

// _(An impact answer with no dependents states what it cannot see)_ — `disconnect` has no caller, so
// the rendering lists it as a seed and then scopes the empty dependents; the answer carries neither
// reference group.
#[test]
fn an_impact_answer_with_no_dependents_states_what_it_cannot_see() {
    let (repo, db, _ws) = setup_repo_with_index();
    let edited = edit_line(support::SOURCE, 5, "        pub fn disconnect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);

    let text = run_impact_human(&repo, &db, &[]);
    let seeds_at = text.find("1 seeds").expect("a seed list");
    let seed_at = text.find("disconnect").expect("the seed");
    let scoped_at = text
        .find(
            "no resolved dependent recorded (calls by frameworks, implicit calls such as constructors and operators, \
             and lookups by string are not seen)",
        )
        .unwrap_or_else(|| panic!("no scoped line: {text}"));
    assert!(seeds_at < seed_at && seed_at < scoped_at, "{text}");
    assert!(!text.contains("definite"), "{text}");

    let answer = run_impact_json(&repo, &db, &[]);
    assert!(answer.get("unresolved_calls").is_none(), "{answer}");
    assert!(answer.get("unconfirmed_uses").is_none(), "{answer}");
}

// _(A change touching no indexed symbol is typed absence — files the graph does not track)_ — a
// change confined to files source discovery would never collect (a README, a JSON fixture) reaches
// the definite-none answer, and those files are not disclosed as regions the index cannot resolve:
// the graph never had an opinion about them, so calling them unresolved would dress a non-question
// as a resolution gap.
#[test]
fn change_to_untracked_file_kinds_is_typed_absence_not_unresolvable() {
    let (repo, db, _ws) = setup_repo_with_index();
    repo.write("README.md", "# project\n");
    repo.write("fixtures/data.json", "{}\n");
    repo.commit_all("add non-source files");

    repo.write("README.md", "# project\n\nnow with prose.\n");
    repo.write("fixtures/data.json", "{\"key\": 1}\n");

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    assert_eq!(
        report["seed_outcome"], "no_indexed_symbol_touched",
        "a change to files the graph does not track is a definite none: {report}"
    );
    assert!(
        report["unmappable"].is_null(),
        "a non-source file is not a region the index failed to resolve: {report}"
    );
}

// _(Unrelated drift without untracked sources)_ — with `connect`'s edit staged and a separate,
// unrelated file (`extra.rs`) edited but not staged, `--staged` seeds only `connect` while the
// answer is graded approximate (the unrelated drift is real, even though it is not part of the seeded
// diff) — and, since nothing here is untracked, the recovery recipe carries no untracked-copy step.
#[test]
fn unrelated_drift_since_the_build_is_approximate_without_an_untracked_copy_step() {
    let (repo, db, ws) = setup_repo_with_index();

    let connect_edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &connect_edited);
    repo.git(&["add", support::DOC]);
    repo.write("other/extra.rs", "mod extra {\n    pub fn helper(extra: bool) {}\n}\n");

    let answer = run_impact_json(&repo, &db, &["--staged"]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["connect".to_string()]);
    assert_eq!(
        report["exactness"], "approximate",
        "the unstaged, unrelated extra.rs edit is real drift the diff never reverts: {report}"
    );
    let recovery = &report["recovery"];
    assert!(!recovery.is_null(), "an approximate answer carries a recipe: {report}");
    assert_eq!(recovery["workspace"], ws);
    let steps = recovery["steps"].as_array().unwrap();
    assert!(
        !steps.iter().any(|s| s.as_str().unwrap().starts_with("for f in")),
        "no untracked sources exist, so the recipe carries no copy step: {steps:?}"
    );
}

// _(The critical regression: an untracked source, unedited since the build, stays exact)_ — a
// discovered-but-untracked source present at build time, with no edits since apart from the change
// under assessment, still grades the answer exact. A base-git-tree definition of the pre-change side
// would instead see this file as permanently absent from the tree and grade every answer
// approximate forever.
#[test]
fn untracked_source_present_at_build_unedited_stays_exact() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    repo.commit_all("add tracked fixture sources");
    // Never `git add`ed: present when the index is built, but untracked.
    let scratch_content = "pub fn scratch() {}\n";
    repo.write("src/scratch.rs", scratch_content);

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    let mut sources = base_sources();
    sources.push(("src/scratch.rs".to_string(), scratch_content.to_string()));
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &sources).unwrap();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["connect".to_string()]);
    assert_eq!(
        report["exactness"], "exact",
        "the untracked, unedited source contributes identically to both hashes: {report}"
    );
}

// _(Untracked source edited after the build)_ — the same untracked source, edited after the build,
// grades the answer approximate; the recovery recipe carries the substituted base revision and
// `--workspace` identity, builds into a throwaway index rather than the queried one, and includes
// the untracked-copy step because an untracked discovered source exists.
#[test]
fn untracked_source_edited_after_the_build_is_approximate_with_the_copy_step() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    repo.commit_all("add tracked fixture sources");
    let scratch_content = "pub fn scratch() {}\n";
    repo.write("src/scratch.rs", scratch_content);

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    let mut sources = base_sources();
    sources.push(("src/scratch.rs".to_string(), scratch_content.to_string()));
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &sources).unwrap();

    // Edit connect (the seed) and the untracked scratch file (drift the untracked-source hash).
    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);
    repo.write("src/scratch.rs", "pub fn scratch_edited() {}\n");

    let head = repo.head();
    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["connect".to_string()]);
    assert_eq!(
        report["exactness"], "approximate",
        "the untracked source drifted since the build: {report}"
    );

    let recovery = &report["recovery"];
    assert_eq!(recovery["base_revision"], head);
    assert_ne!(
        recovery["db"],
        db.display().to_string(),
        "the recipe must never name the queried index: {recovery}"
    );
    assert_eq!(recovery["workspace"], ws);
    let steps: Vec<&str> = recovery["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect();
    assert!(
        steps.iter().any(|s| s.starts_with("for f in")),
        "an untracked discovered source exists, so the recipe includes the copy step: {steps:?}"
    );
    assert!(
        !steps
            .iter()
            .any(|s| s.starts_with("c10r build") && s.contains(&db.display().to_string())),
        "the build step must not name the queried index: {steps:?}"
    );
}

// _(Staged mode cannot reconstruct a further unstaged edit to the same file)_ — substituting the
// staged file's base content also discards its own further unstaged edit, landing on exactly the
// base state, which an index built at the base then matches by hash alone. Reconstructibility gates
// the exact claim independently of the hash comparison, so this grades approximate — agreeing with
// the grade the same kind of drift in a file the change never touched already produces (see
// `unrelated_drift_since_the_build_is_approximate_without_an_untracked_copy_step` above, where the
// drift lands in `extra.rs` instead of the staged file itself).
#[test]
fn staged_edit_with_a_further_unstaged_edit_to_the_same_file_is_approximate() {
    let (repo, db, _ws) = setup_repo_with_index();

    let connect_edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &connect_edited);
    repo.git(&["add", support::DOC]);

    // A further, unstaged edit to the SAME file the staged diff already touches.
    let both_edited = edit_line(&connect_edited, 5, "        pub fn disconnect(&self, extra: bool) {}");
    repo.write(support::DOC, &both_edited);

    let answer = run_impact_json(&repo, &db, &["--staged"]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["connect".to_string()]);
    assert_eq!(
        report["exactness"], "approximate",
        "the base-content substitution silently discards the unstaged edit too, so a hash match \
         alone must not be trusted here: {report}"
    );
}

// _(A range whose head is not the checkout cannot be reconstructed)_ — reverting `A..B`'s diff from
// a checkout that is not `B` yields a hybrid no index can ever match, so the range grades
// approximate even when the reverted hash happens to agree with the index. The extra commit below
// touches only a file source discovery never collects, so the discovered `.rs` tree at HEAD stays
// byte-for-byte identical to `B`'s — isolating that the reconstructibility gate, not a hash
// mismatch, drives the grade here.
#[test]
fn range_whose_head_is_not_the_checkout_is_approximate_even_when_the_hash_matches() {
    let (repo, db, _ws) = setup_repo_with_index();
    let sha1 = repo.head();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);
    repo.commit_all("commit2: edit connect");
    let sha2 = repo.head();

    // Advance past B with a change to a file source discovery never collects, so the discovered
    // `.rs` sources at HEAD stay identical to B's tree.
    repo.write("README.md", "# advanced past B\n");
    repo.commit_all("commit3: advance past B, touching only a non-source file");

    let range = format!("{sha1}..{sha2}");
    let answer = run_impact_json(&repo, &db, &[&range]);
    let report = report(&answer);
    assert_eq!(report["seed_mode"], "range");
    assert_eq!(report["base_revision"], sha1);
    assert_eq!(
        report["exactness"], "approximate",
        "HEAD is commit3, not the range's head (commit2), so the pre-change side cannot be \
         reconstructed even though the reverted hash matches the index: {report}"
    );
}

// _(Unmappable regions disclosed on an approximate answer)_ — a change to a tracked file the index
// never indexed produces a disclosed unmappable region, alongside a real seed and an approximate
// grade — the region is disclosed, not dropped, even though the answer is already approximate for an
// unrelated reason.
#[test]
fn unmappable_regions_are_disclosed_on_an_approximate_answer() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    // Tracked, but never referenced by the index at all.
    repo.write("src/untouched.rs", "pub fn untouched() {}\n");
    repo.commit_all("add fixture plus an unindexed tracked file");
    // Untracked at build time, to drive the approximate grade.
    let scratch_content = "pub fn scratch() {}\n";
    repo.write("src/scratch.rs", scratch_content);

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    let mut sources = base_sources();
    sources.push(("src/untouched.rs".to_string(), "pub fn untouched() {}\n".to_string()));
    sources.push(("src/scratch.rs".to_string(), scratch_content.to_string()));
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &sources).unwrap();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);
    repo.write("src/untouched.rs", "pub fn untouched_edited() {}\n");
    repo.write("src/scratch.rs", "pub fn scratch_edited() {}\n");

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["connect".to_string()]);
    assert_eq!(report["exactness"], "approximate");
    let unmappable = report["unmappable"].as_array().expect("unmappable regions disclosed");
    assert!(
        unmappable.iter().any(|u| u["document_path"] == "src/untouched.rs"),
        "the region in the unindexed tracked file is disclosed: {report}"
    );
}

// _(A file whose pre-change content cannot be obtained is unmappable in whole)_ — the index holds a
// document for `net.rs`, but the committed blob is not valid UTF-8, so its pre-change side cannot be
// read. The whole file is disclosed as unmappable rather than its regions being dropped as overlapping
// no declaration.
#[test]
fn a_file_with_unreadable_pre_change_content_is_unmappable_in_whole() {
    let repo = TestRepo::new();
    // The invalid bytes sit far below the edited line and are unchanged by the edit, so the diff text
    // stays valid UTF-8 while the committed blob does not.
    let tail = [&[b'\n'; 20][..], b"// \xff\xfe not utf-8\n"].concat();
    let with_tail = |source: &str| [source.as_bytes(), &tail[..]].concat();
    let doc = repo.path().join(support::DOC);
    std::fs::create_dir_all(doc.parent().unwrap()).unwrap();
    std::fs::write(&doc, with_tail(support::SOURCE)).unwrap();
    repo.write("other/extra.rs", extra_source());
    repo.commit_all("commit a source that is not valid UTF-8");

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &base_sources()).unwrap();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    std::fs::write(&doc, with_tail(&edited)).unwrap();

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    let unmappable = report["unmappable"].as_array().expect("unmappable regions disclosed");
    assert!(
        unmappable.iter().any(|u| u["document_path"] == support::DOC),
        "the whole file is disclosed as unmappable: {report}"
    );
    for region in unmappable.iter().filter(|u| u["document_path"] == support::DOC) {
        assert!(
            region["start_line"].is_null() && region["start_column"].is_null(),
            "an unreadable pre-change file carries no line and column: {region}"
        );
    }
    assert!(seed_names(report).is_empty(), "no region of it is located: {report}");
}

// A change whose regions match no symbol because their files are not in the index is not reported as
// "nothing changed here": the answer says no region could be matched, that the dependents are
// unknown, and to build and repeat.
#[test]
fn a_change_only_in_unindexed_files_says_dependents_are_unknown_and_names_the_build() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    repo.write("src/untouched.rs", "pub fn untouched() {}\n");
    repo.commit_all("add fixture plus an unindexed tracked file");

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &base_sources()).unwrap();
    repo.write("src/untouched.rs", "pub fn untouched_edited() {}\n");

    let text = run_impact_human(&repo, &db, &[]);
    assert!(
        text.contains("no changed region could be matched"),
        "says what failed: {text}"
    );
    assert!(
        text.contains("dependents of the change are unknown"),
        "says what it means: {text}"
    );
    assert!(text.contains("c10r build"), "names the next step: {text}");
}

// A diff holding bytes that are not UTF-8 cannot be read: the command exits with the failure code
// and names the diff and the cause.
#[test]
fn a_diff_with_non_utf8_bytes_fails_naming_the_diff_and_the_cause() {
    let (repo, db, _ws) = setup_repo_with_index();
    let mut edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self) {} // ").into_bytes();
    edited.extend_from_slice(b"\xff\xfe\n");
    std::fs::write(repo.path().join(support::DOC), edited).unwrap();

    let out = run_impact(&repo, &db, &[]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr: {stderr}");
    assert!(stderr.contains("diff"), "names the diff: {stderr}");
    assert!(stderr.contains("not UTF-8"), "names the cause: {stderr}");
}

// Line and column in answers.

/// Every JSON location under `value`, an object naming a document and byte offsets, in document order.
fn byte_locations(value: &serde_json::Value) -> Vec<&serde_json::Value> {
    let mut found = Vec::new();
    let mut pending = vec![value];
    while let Some(next) = pending.pop() {
        match next {
            serde_json::Value::Object(map) => {
                if map.contains_key("span_start") && map.contains_key("document_path") {
                    found.push(next);
                }
                pending.extend(map.values());
            }
            serde_json::Value::Array(items) => pending.extend(items.iter().rev()),
            _ => {}
        }
    }
    found
}
/// Assert that `location`'s line and column fields denote the same positions as its byte offsets in
/// the text of its document, found in `sources`.
/// byte offsets.
fn assert_line_column_matches_bytes(location: &serde_json::Value, sources: &[(String, String)]) {
    let document = location["document_path"].as_str().expect("document path");
    let source = &sources
        .iter()
        .find(|(path, _)| path == document)
        .expect("a known document")
        .1;
    if let Some(name) = location.get("name") {
        let mut named = name.clone();
        named["document_path"] = document.into();
        assert_line_column_matches_bytes(&named, sources);
    }
    let start = location["span_start"].as_u64().expect("byte start") as usize;
    let end = location["span_end"].as_u64().expect("byte end") as usize;
    let expected = PositionIndex::new(source)
        .span(start, end)
        .expect("offsets inside the source");
    assert_eq!(
        [
            location["start_line"].as_u64(),
            location["start_column"].as_u64(),
            location["end_line"].as_u64(),
            location["end_column"].as_u64(),
        ],
        [
            Some(u64::from(expected.start.line)),
            Some(u64::from(expected.start.column)),
            Some(u64::from(expected.end.line)),
            Some(u64::from(expected.end.column)),
        ],
        "line and column disagree with bytes {start}..{end}: {location}"
    );
}

/// A repository indexed in one language, with what the machine-answer tests need of it.
struct LocatedRepo {
    repo: TestRepo,
    db: PathBuf,
    /// The indexed sources, `(path, text)`.
    sources: Vec<(String, String)>,
    /// The document holding the method and the type.
    doc: &'static str,
    /// A reference that resolves to the method, and one to the type that declares it.
    method: &'static str,
    class: &'static str,
    /// The document with the method's declaration line changed.
    edited_source: String,
    /// The document text with two comment lines inserted above everything.
    shifted_source: String,
    /// The 1-based line of the method's declaration in the indexed text.
    method_line: u32,
}

/// The 0-based `SourceRange` of the `nth` occurrence of `needle` in `source`.
fn range_of(source: &str, needle: &str, nth: usize) -> SourceRange {
    let (line, col) = support::line_col(source, source.match_indices(needle).nth(nth).unwrap().0);
    SourceRange::new(line, col, line, col + needle.len() as u32)
}

const PYTHON_NET_SOURCE: &str = "class Client:\n    def connect(self):\n        return 1\n\n\ndef open_client():\n    c = Client()\n    return c.connect()\n";

/// A Python repository with a class, its method, and a function that uses both.
fn python_located_repo() -> LocatedRepo {
    let doc = "src/net.py";
    let source = PYTHON_NET_SOURCE;
    let symbol =
        |segments: &[(&str, SegmentKind)], kind, occurrences: Vec<(SourceRange, OccurrenceRole)>| ExtractedSymbol {
            descriptor: Some(Descriptor::new(
                "mycrate",
                segments.iter().map(|(n, k)| DescriptorSegment::new(*n, *k)).collect(),
            )),
            kind,
            class: SymbolClass::InWorkspace,
            occurrences: occurrences
                .into_iter()
                .map(|(range, role)| ExtractedOccurrence {
                    document_path: doc.to_string(),
                    range,
                    role,
                })
                .collect(),
        };
    let net = ("net", SegmentKind::Module);
    let index = ExtractedIndex {
        provenance: support::backend_provenance(Language::Python),
        documents: vec![SourceDocument {
            path: doc.to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: vec![
            symbol(
                &[net, ("Client", SegmentKind::Type)],
                SymbolKind::Type,
                vec![
                    (range_of(source, "Client", 0), OccurrenceRole::Definition),
                    (range_of(source, "Client", 1), OccurrenceRole::Reference),
                ],
            ),
            symbol(
                &[net, ("Client", SegmentKind::Type), ("connect", SegmentKind::Method)],
                SymbolKind::Method,
                vec![
                    (range_of(source, "connect", 0), OccurrenceRole::Definition),
                    (range_of(source, "connect", 1), OccurrenceRole::Reference),
                ],
            ),
            symbol(
                &[net, ("open_client", SegmentKind::Method)],
                SymbolKind::Function,
                vec![(range_of(source, "open_client", 0), OccurrenceRole::Definition)],
            ),
        ],
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };

    let repo = TestRepo::new();
    repo.write(doc, source);
    repo.commit_all("add python fixture source");
    let db = repo.path().join(".c10r/index.db");
    let sources = vec![(doc.to_string(), source.to_string())];
    build_from_index(&db, &workspace_id(&repo), repo.path(), &index, &sources).unwrap();
    LocatedRepo {
        repo,
        db,
        sources,
        doc,
        method: "connect",
        class: "Client",
        edited_source: edit_line(source, 2, "    def connect(self, extra):"),
        shifted_source: format!("# one\n# two\n{source}"),
        method_line: 2,
    }
}

/// The Rust counterpart of [`python_located_repo`], over the shared `net.rs` fixture.
fn rust_located_repo() -> LocatedRepo {
    let (repo, db, _ws) = setup_repo_with_index();
    LocatedRepo {
        repo,
        db,
        sources: base_sources(),
        doc: support::DOC,
        method: "net::Client::connect",
        class: "net::Client",
        edited_source: edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}"),
        shifted_source: format!("// one\n// two\n{}", support::SOURCE),
        method_line: 4,
    }
}

/// A [`LocatedRepo`] for each supported language.
fn located_repos() -> Vec<(Language, LocatedRepo)> {
    support::LANGUAGES
        .into_iter()
        .map(|language| match language {
            Language::Rust => (language, rust_located_repo()),
            Language::Python => (language, python_located_repo()),
        })
        .collect()
}

/// Run `c10r --json <args>` against `db` in `repo`, asserting success.
fn run_json(repo: &TestRepo, db: &Path, args: &[&str]) -> serde_json::Value {
    let out = repo
        .c10r()
        .arg("--db")
        .arg(db)
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{args:?} stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("the --json answer parses")
}

// `find` reports a location whose line and column denote the same position as its byte offsets.
#[test]
fn find_location_line_and_column_match_its_byte_offsets() {
    for (language, located) in located_repos() {
        let answer = run_json(&located.repo, &located.db, &["find", "connect"]);
        let locations = byte_locations(&answer);
        assert!(
            !locations.is_empty(),
            "{language:?}: find returns a located symbol: {answer}"
        );
        for location in locations {
            assert_line_column_matches_bytes(location, &located.sources);
        }
    }
}

/// A source in `language` with a type, a member of it, a supertype it declares, and a module-scope
/// reference to the supertype, as an index with the occurrences that give each `trace` relation a row:
/// `(source, index)` over the document `doc`.
fn relation_fixture(language: Language, doc: &str) -> (&'static str, ExtractedIndex) {
    use silent_cartographer::semantic::model::ExtractedOccurrence as Occ;
    use support::Decl;
    // The references to add: the declaration's position in `decls`, the name, and which occurrence
    // of the name in the source.
    type Reference = (usize, &'static str, usize);
    let (source, decls, references): (&'static str, Vec<Decl<'static>>, Vec<Reference>) = match language {
        Language::Rust => (
            "use crate::Shape;\npub trait Shape {}\npub struct Square;\nimpl Shape for Square {}\nimpl Square {\n    pub fn area(&self) {}\n}\n",
            vec![
                Decl {
                    segments: &[("Shape", SegmentKind::Type)],
                    kind: SymbolKind::Type,
                    within: "trait Shape",
                },
                Decl {
                    segments: &[("Square", SegmentKind::Type)],
                    kind: SymbolKind::Type,
                    within: "struct Square",
                },
                Decl {
                    segments: &[("Square", SegmentKind::Type), ("area", SegmentKind::Method)],
                    kind: SymbolKind::Method,
                    within: "area(",
                },
            ],
            // The `use` line, the supertype in the impl header, the type in both impl headers.
            vec![(0, "Shape", 0), (0, "Shape", 2), (1, "Square", 1), (1, "Square", 2)],
        ),
        Language::Python => (
            "from . import Shape\n\n\nclass Shape:\n    pass\n\n\nclass Square(Shape):\n    def area(self):\n        return 1\n",
            vec![
                Decl {
                    segments: &[("Shape", SegmentKind::Type)],
                    kind: SymbolKind::Type,
                    within: "class Shape",
                },
                Decl {
                    segments: &[("Square", SegmentKind::Type)],
                    kind: SymbolKind::Type,
                    within: "class Square",
                },
                Decl {
                    segments: &[("Square", SegmentKind::Type), ("area", SegmentKind::Method)],
                    kind: SymbolKind::Method,
                    within: "area(",
                },
            ],
            // The import line and the base class in the class header.
            vec![(0, "Shape", 0), (0, "Shape", 2)],
        ),
    };
    let mut index = support::declared_index(language, doc, source, &decls);
    // `declared_index` lists the symbols in declaration order.
    for (declaration, name, nth) in references {
        index.symbols[declaration].occurrences.push(Occ {
            document_path: doc.to_string(),
            range: range_of(source, name, nth),
            role: OccurrenceRole::Reference,
        });
    }
    (source, index)
}

// The rows of the `contains`, `containers`, `importers`, and `implementers` relations carry line and
// column that denote the same positions as their byte offsets.
#[test]
fn relation_rows_carry_line_and_column_matching_their_byte_offsets() {
    for language in support::LANGUAGES {
        let doc = match language {
            Language::Rust => "src/shapes.rs",
            Language::Python => "shapes.py",
        };
        let (source, index) = relation_fixture(language, doc);
        let repo = TestRepo::new();
        repo.write(doc, source);
        repo.commit_all("add relation fixture source");
        let db = repo.path().join(".c10r/index.db");
        let sources = vec![(doc.to_string(), source.to_string())];
        build_from_index(&db, &workspace_id(&repo), repo.path(), &index, &sources).unwrap();

        for (relation, subject) in [
            ("contains", "Square"),
            ("containers", "area"),
            ("importers", "Shape"),
            ("implementers", "Shape"),
        ] {
            let answer = run_json(&repo, &db, &["trace", subject, "--relation", relation]);
            let rows = answer["outcome"]["results"].as_array().unwrap_or_else(|| {
                panic!("{language:?}: {relation} yields rows: {answer}");
            });
            assert!(!rows.is_empty(), "{language:?}: {relation} yields rows: {answer}");
            for row in rows {
                assert_line_column_matches_bytes(&row["location"], &sources);
            }
        }
    }
}

// Every answer that reports a location carries the four line and column fields.
#[test]
fn get_trace_search_similar_and_impact_carry_line_and_column() {
    for (language, located) in located_repos() {
        let LocatedRepo {
            repo,
            db,
            sources,
            doc,
            method,
            class,
            edited_source,
            ..
        } = located;
        let get = run_json(&repo, &db, &["get", method, "--detail", "location"]);
        let trace = run_json(&repo, &db, &["trace", class, "--relation", "references"]);
        let search = run_json(&repo, &db, &["search", "connect a client"]);
        let similar = run_json(&repo, &db, &["similar", method]);
        repo.write(doc, &edited_source);
        let impact = run_json(&repo, &db, &["impact"]);
        assert_every_impact_location_is_complete(&impact["outcome"]["results"][0], &sources);

        for (command, answer) in [
            ("get", get),
            ("trace", trace),
            ("search", search),
            ("similar", similar),
            ("impact", impact),
        ] {
            let locations = byte_locations(&answer);
            assert!(
                !locations.is_empty(),
                "{language:?}: {command} reports a location: {answer}"
            );
            for location in locations {
                assert_line_column_matches_bytes(location, &sources);
            }
        }
    }
}

/// Assert that every seed, every detailed dependent, and every unmappable region of an `impact`
/// report carries a location whose line and column match its byte offsets, and that the report has
/// at least one dependent.
fn assert_every_impact_location_is_complete(report: &serde_json::Value, sources: &[(String, String)]) {
    let seeds = report["seeds"].as_array().expect("a seeds array");
    let dependents = report["dependents"]["detail"]
        .as_array()
        .expect("a dependents detail array");
    assert!(
        !seeds.is_empty() && !dependents.is_empty(),
        "seeds and dependents present: {report}"
    );
    for row in seeds.iter().chain(dependents) {
        let location = &row["location"];
        assert!(location.is_object(), "every row carries a location: {row}");
        assert_line_column_matches_bytes(location, sources);
    }
    for region in report["unmappable"].as_array().into_iter().flatten() {
        assert_line_column_matches_bytes(region, sources);
    }
}

/// Run `c10r --color never <args>` against `db` in `repo`, asserting success, and return the human
/// text.
fn run_human(repo: &TestRepo, db: &Path, args: &[&str]) -> String {
    let out = repo
        .c10r()
        .arg("--db")
        .arg(db)
        .args(["--color", "never"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{args:?} stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("the human render is UTF-8")
}

/// The `path:line:column` and `path:start-end` renderings of every location in a machine answer.
fn location_renderings(answer: &serde_json::Value) -> Vec<(String, String)> {
    byte_locations(answer)
        .into_iter()
        .map(|l| {
            let path = l["document_path"].as_str().unwrap();
            // The line unit names the start of a symbol's name when the location carries it.
            let start = l.get("name").unwrap_or(l);
            (
                format!("{path}:{}:{}", start["start_line"], start["start_column"]),
                format!("{path}:{}-{}", l["span_start"], l["span_end"]),
            )
        })
        .collect()
}

// A location renders as `path:line:column` by default in every command that reports one, and
// `--position byte` renders the byte span instead.
#[test]
fn locations_render_as_line_and_column_by_default_and_as_bytes_on_request() {
    for (language, located) in located_repos() {
        let LocatedRepo {
            repo,
            db,
            doc,
            method,
            class,
            edited_source,
            ..
        } = located;
        let queries: [(&str, Vec<&str>); 4] = [
            ("find", vec!["find", "connect"]),
            ("trace", vec!["trace", class, "--relation", "references"]),
            ("search", vec!["search", "connect a client"]),
            ("similar", vec!["similar", method]),
        ];
        let check_both_units = |command: &str, args: &[&str]| {
            let renderings = location_renderings(&run_json(&repo, &db, args));
            let human = run_human(&repo, &db, args);
            assert!(
                renderings.iter().any(|(by_line, _)| human.contains(by_line)),
                "{language:?}: {command} renders a line and column: {renderings:?} in {human}"
            );
            assert!(
                renderings.iter().all(|(_, by_byte)| !human.contains(by_byte)),
                "{language:?}: {command} renders no byte span by default: {human}"
            );
            let byte_args: Vec<&str> = ["--position", "byte"].into_iter().chain(args.iter().copied()).collect();
            let by_byte = run_human(&repo, &db, &byte_args);
            assert!(
                renderings
                    .iter()
                    .any(|(_, by_byte_form)| by_byte.contains(by_byte_form)),
                "{language:?}: {command} renders a byte span on request: {renderings:?} in {by_byte}"
            );
        };
        for (command, args) in &queries {
            check_both_units(command, args);
        }

        repo.write(doc, &edited_source);
        check_both_units("impact", &["impact"]);
    }
}

// The position unit shapes only the human render: the machine answer of every location-reporting
// command is the same under both units.
#[test]
fn the_machine_answer_is_the_same_under_both_position_units() {
    for (language, located) in located_repos() {
        let LocatedRepo {
            repo,
            db,
            doc,
            method,
            class,
            edited_source,
            ..
        } = located;
        let queries: [(&str, Vec<&str>); 6] = [
            ("get", vec!["get", method, "--detail", "location"]),
            ("trace", vec!["trace", class, "--relation", "references"]),
            ("find", vec!["find", "connect"]),
            ("search", vec!["search", "connect a client"]),
            ("similar", vec!["similar", method]),
            ("impact", vec!["impact"]),
        ];
        repo.write(doc, &edited_source);
        for (command, args) in &queries {
            let by_line = run_json(&repo, &db, &[&["--position", "line"], args.as_slice()].concat());
            let by_byte = run_json(&repo, &db, &[&["--position", "byte"], args.as_slice()].concat());
            assert!(
                !byte_locations(&by_line).is_empty(),
                "{language:?}: {command} reports a location: {by_line}"
            );
            assert_eq!(by_line, by_byte, "{language:?}: {command}");
        }
    }
}

// `similar --at path:line`, parsed from the command line, takes the method declared on that line as
// the subject: the answer is the one `similar` gives for the method by name.
#[test]
fn similar_at_a_path_and_line_takes_the_method_on_that_line() {
    for (language, located) in located_repos() {
        let at = format!("{}:{}", located.doc, located.method_line);
        let by_line = run_json(&located.repo, &located.db, &["similar", "--at", &at]);
        let by_name = run_json(&located.repo, &located.db, &["similar", located.method]);
        assert!(
            !byte_locations(&by_name).is_empty(),
            "{language:?}: the method has neighbors: {by_name}"
        );
        assert_eq!(by_line["outcome"], by_name["outcome"], "{language:?}");
    }
}

// After lines are inserted above an indexed definition, the answer is stale and reports the line
// the definition had when it was indexed.
#[test]
fn a_stale_answer_reports_the_indexed_line() {
    for (language, located) in located_repos() {
        located.repo.write(located.doc, &located.shifted_source);

        let answer = run_json(
            &located.repo,
            &located.db,
            &["get", located.method, "--detail", "location"],
        );
        assert_eq!(answer["stale"], true, "{language:?}: {answer}");
        let locations = byte_locations(&answer);
        assert_eq!(locations.len(), 1, "{language:?}: {answer}");
        // The method's line in the indexed text, two lines above where it now sits in the file.
        assert_eq!(
            locations[0]["start_line"], located.method_line,
            "{language:?}: {answer}"
        );
    }
}

// A changed region in a file the index does not hold reports its line and column in the pre-change
// text.
#[test]
fn an_unmappable_region_reports_its_line_and_column_in_the_pre_change_text() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    let unindexed = "pub fn first() {}\npub fn second() {}\n";
    repo.write("src/unindexed.rs", unindexed);
    repo.commit_all("add fixture plus an unindexed tracked file");

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    let mut sources = base_sources();
    sources.push(("src/unindexed.rs".to_string(), unindexed.to_string()));
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &sources).unwrap();
    repo.write("src/unindexed.rs", "pub fn first() {}\npub fn second_edited() {}\n");

    let answer = run_impact_json(&repo, &db, &[]);
    let region = report(&answer)["unmappable"]
        .as_array()
        .expect("unmappable regions disclosed")
        .iter()
        .find(|u| u["document_path"] == "src/unindexed.rs")
        .expect("the unindexed file's region is disclosed");
    assert_line_column_matches_bytes(region, &sources);
    assert_eq!(region["start_line"], 2, "{region}");
    assert_eq!(region["start_column"], 1, "{region}");
}

// The same scenario over a Python repository.
#[test]
fn a_python_unmappable_region_reports_its_line_and_column_in_the_pre_change_text() {
    let located = python_located_repo();
    let unindexed = "def first():\n    pass\n\n\ndef second():\n    pass\n";
    located.repo.write("src/unindexed.py", unindexed);
    located.repo.commit_all("add an unindexed tracked python file");
    let mut sources = located.sources.clone();
    sources.push(("src/unindexed.py".to_string(), unindexed.to_string()));
    located
        .repo
        .write("src/unindexed.py", &unindexed.replace("second", "second_edited"));

    let answer = run_impact_json(&located.repo, &located.db, &[]);
    let region = report(&answer)["unmappable"]
        .as_array()
        .expect("unmappable regions disclosed")
        .iter()
        .find(|u| u["document_path"] == "src/unindexed.py")
        .expect("the unindexed file's region is disclosed");
    assert_line_column_matches_bytes(region, &sources);
    assert_eq!(region["start_line"], 5, "{region}");
    assert_eq!(region["start_column"], 1, "{region}");
}

// _(JSON/human parity)_ — `--json` and the human render present the same seeds and the same
// dependents, in the same order.
#[test]
fn json_and_human_render_present_the_same_seeds_and_dependents_in_the_same_order() {
    let (repo, db, _ws) = setup_repo_with_index();
    std::fs::remove_file(repo.path().join(support::DOC)).unwrap();

    let json_answer = run_impact_json(&repo, &db, &[]);
    let report = report(&json_answer);
    let json_seeds = seed_names(report);
    let json_deps = dependent_names(report);

    let human = repo.c10r().arg("--db").arg(&db).arg("impact").output().unwrap();
    assert_eq!(human.status.code(), Some(0));
    let text = String::from_utf8_lossy(&human.stdout);

    // Every seed and every dependent name appears in the human text, in the same relative order as
    // the JSON answer.
    let mut cursor = 0usize;
    for name in json_seeds.iter().chain(json_deps.iter()) {
        let pos = text[cursor..]
            .find(name.as_str())
            .unwrap_or_else(|| panic!("{name} appears in the human render after position {cursor}: {text}"));
        cursor += pos + name.len();
    }
}

// _(Result-set bounding)_ — an over-limit impact answer is capped, discloses truncation, and its
// cursor resumes exactly. Read the cursor from one answer and pass it straight back through
// `--cursor`, treating it as opaque throughout.
#[test]
fn over_limit_answer_is_capped_and_the_cursor_resumes_exactly() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());

    let caller_count = 30usize;
    let (callers_source, caller_symbols, connect_refs) = build_callers(caller_count);
    repo.write("src/callers.rs", &callers_source);
    repo.commit_all("add fixture sources plus many callers");

    let mut index = extended_fixture_index();
    index.documents.push(SourceDocument {
        path: "src/callers.rs".to_string(),
        encoding: PositionEncoding::Utf8,
    });
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "mycrate",
            vec![DescriptorSegment::new("callers", SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "src/callers.rs".to_string(),
            range: SourceRange::new(0, 4, 0, 11),
            role: OccurrenceRole::Definition,
        }],
    });
    index.symbols.extend(caller_symbols);
    for sym in index.symbols.iter_mut() {
        if sym.terminal_name() == Some("connect") {
            sym.occurrences.extend(connect_refs);
            break;
        }
    }

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    let mut sources = base_sources();
    sources.push(("src/callers.rs".to_string(), callers_source));
    build_from_index(&db, &ws, repo.path(), &index, &sources).unwrap();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);

    // 31 total dependents (open, plus 30 generated callers); the default limit of 25 caps the first
    // page.
    let first = run_impact_json(&repo, &db, &[]);
    let report_first = report(&first);
    let first_detail = dependent_names(report_first);
    assert_eq!(first_detail.len(), 25, "{report_first}");
    assert_eq!(first["page"]["truncated"], true);
    assert_eq!(first["page"]["total"], 31);
    let cursor = first["page"]["cursor"]
        .as_str()
        .expect("a cursor on a truncated page")
        .to_string();

    assert_eq!(report_first["exactness"], "exact", "{report_first}");

    let second = run_impact_json(&repo, &db, &["--cursor", &cursor]);
    let second_detail = dependent_names(report(&second));
    assert_eq!(second_detail.len(), 6, "the remaining six resume: {second}");
    assert!(
        first_detail.iter().all(|n| !second_detail.contains(n)),
        "the second page does not overlap the first: {first_detail:?} / {second_detail:?}"
    );
    assert_eq!(
        report(&second)["exactness"],
        "exact",
        "the freshness label accompanies every page, not just the first: {second}"
    );
}

/// Build `count` caller functions (`caller00`, `caller01`, …) inside `mod callers { ... }`, each
/// calling `connect()`, together with their persisted symbols and their reference occurrences onto
/// `connect`. Returns `(source_text, caller_symbols, connect_reference_occurrences)`.
fn build_callers(count: usize) -> (String, Vec<ExtractedSymbol>, Vec<ExtractedOccurrence>) {
    assert!(count < 100, "the fixed two-digit width assumes count < 100");
    let mut source = String::from("mod callers {\n");
    let mut symbols = Vec::with_capacity(count);
    let mut references = Vec::with_capacity(count);
    for i in 0..count {
        let name = format!("caller{i:02}");
        source.push_str(&format!("    pub fn {name}() {{ connect(); }}\n"));
        let line = (i + 1) as u32;
        let name_start = "    pub fn ".len() as u32;
        let name_end = name_start + name.len() as u32;
        let connect_start = name_end + "() { ".len() as u32;
        let connect_end = connect_start + "connect".len() as u32;
        symbols.push(ExtractedSymbol {
            descriptor: Some(Descriptor::new(
                "mycrate",
                vec![
                    DescriptorSegment::new("callers", SegmentKind::Module),
                    DescriptorSegment::new(&name, SegmentKind::Method),
                ],
            )),
            kind: SymbolKind::Function,
            class: SymbolClass::InWorkspace,
            occurrences: vec![ExtractedOccurrence {
                document_path: "src/callers.rs".to_string(),
                range: SourceRange::new(line, name_start, line, name_end),
                role: OccurrenceRole::Definition,
            }],
        });
        references.push(ExtractedOccurrence {
            document_path: "src/callers.rs".to_string(),
            range: SourceRange::new(line, connect_start, line, connect_end),
            role: OccurrenceRole::Reference,
        });
    }
    source.push_str("}\n");
    (source, symbols, references)
}

// _(Uncapped diff capture)_ — a diff larger than 64 KiB seeds every touched symbol, including one
// whose hunk falls well past that point in the patch: a capture-capped diff would silently drop it.
#[test]
fn diff_larger_than_64kib_seeds_every_touched_symbol() {
    let repo = TestRepo::new();

    // A tiny symbol at the top, a single huge placeholder line in the middle (short in the committed
    // version, ~70 KiB in the edited working-tree version — comfortably past the 64 KiB capture cap
    // on its own), and a tiny symbol at the bottom, so the bottom symbol's hunk sits well past the
    // cap in the emitted patch.
    let committed = "mod giant {\n    pub fn sym_first() {}\n    // filler: short\n    pub fn sym_last() {}\n}\n";
    repo.write("src/giant.rs", committed);
    repo.commit_all("add the giant fixture");

    let mut index = ExtractedIndex {
        provenance: support::provenance(),
        documents: vec![SourceDocument {
            path: "src/giant.rs".to_string(),
            encoding: PositionEncoding::Utf8,
        }],
        symbols: Vec::new(),
        duplicate_groups: Vec::new(),
        targets: Default::default(),
        environment: None,
        local_occurrence_ranges: Default::default(),
        definition_enclosing_ranges: Default::default(),
        unreadable_occurrences: Default::default(),
    };
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "mycrate",
            vec![DescriptorSegment::new("giant", SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "src/giant.rs".to_string(),
            range: SourceRange::new(0, 4, 0, 9),
            role: OccurrenceRole::Definition,
        }],
    });
    for (name, line) in [("sym_first", 1u32), ("sym_last", 3u32)] {
        let name_start = "    pub fn ".len() as u32;
        let name_end = name_start + name.len() as u32;
        index.symbols.push(ExtractedSymbol {
            descriptor: Some(Descriptor::new(
                "mycrate",
                vec![
                    DescriptorSegment::new("giant", SegmentKind::Module),
                    DescriptorSegment::new(name, SegmentKind::Method),
                ],
            )),
            kind: SymbolKind::Function,
            class: SymbolClass::InWorkspace,
            occurrences: vec![ExtractedOccurrence {
                document_path: "src/giant.rs".to_string(),
                range: SourceRange::new(line, name_start, line, name_end),
                role: OccurrenceRole::Definition,
            }],
        });
    }

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    build_from_index(
        &db,
        &ws,
        repo.path(),
        &index,
        &[("src/giant.rs".to_string(), committed.to_string())],
    )
    .unwrap();

    let filler = format!("    // filler: {}", "x".repeat(70_000));
    let edited = format!(
        "mod giant {{\n    pub fn sym_first() {{}} // touched\n{filler}\n    pub fn sym_last() {{}} // touched\n}}\n"
    );
    assert!(
        edited.len() > 64 * 1024,
        "the edited file exceeds 64 KiB: {} bytes",
        edited.len()
    );
    repo.write("src/giant.rs", &edited);

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    let seeds = seed_names(report);
    assert!(
        seeds.contains(&"sym_first".to_string()),
        "the symbol before the giant hunk is seeded: {report}"
    );
    assert!(
        seeds.contains(&"sym_last".to_string()),
        "the symbol after the giant hunk (past the 64 KiB mark) is still seeded — a capped capture \
         would silently drop it: {report}"
    );
}

// _(Path narrowing reaches a renamed file by its post-change path)_ — narrowing is applied to the
// parsed change set, not handed to `git diff` as a pathspec. A pathspec is applied before rename
// detection, so narrowing to a renamed file's post-change directory would leave git nothing to pair
// the new path against and it would degrade to an addition with no pre-change side, silently seeding
// nothing for exactly the file the caller asked about.
#[test]
fn narrowing_to_a_renamed_files_post_change_path_still_seeds_it() {
    let (repo, db, _ws) = setup_repo_with_index();

    // Edit one line and move the file into a new directory. The fixture is many lines long, so the
    // single-line edit leaves it far above git's default 50% rename-similarity threshold; a one-line
    // file edited on its only line would be reported as a delete plus an add instead.
    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    std::fs::remove_file(repo.path().join(support::DOC)).unwrap();
    repo.write("moved/net.rs", &edited);
    repo.git(&["add", "-A"]);

    // Guard the premise: this test is only meaningful if git really did detect a rename.
    let patch = Command::new("git")
        .args(["diff", "--find-renames", "--no-prefix", "HEAD"])
        .current_dir(repo.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    let patch = String::from_utf8_lossy(&patch.stdout);
    assert!(
        patch.contains("rename from"),
        "the fixture must produce a detected rename, not a delete plus an add: {patch}"
    );

    // Narrowed to the POST-change directory, which the pre-change path is not under.
    let answer = run_impact_json(&repo, &db, &["--", "moved"]);
    let narrowed = report(&answer);
    assert_eq!(
        seed_names(narrowed),
        vec!["connect".to_string()],
        "the renamed file's edit seeds from its pre-change side: {narrowed}"
    );
    assert_eq!(dependent_names(narrowed), vec!["open".to_string()]);

    // And by its pre-change directory, which must keep working.
    let by_pre_path = run_impact_json(&repo, &db, &["--", "src"]);
    assert_eq!(seed_names(report(&by_pre_path)), vec!["connect".to_string()]);
}

/// A repository whose fixture sources gain `count` extra callers of `connect`, indexed to match:
/// an edit to `connect` then yields enough dependents to truncate the default-bounded page, which
/// is what the continuation-token tests need a cursor from.
fn repo_with_many_connect_callers(count: usize) -> (TestRepo, PathBuf) {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());

    let (callers_source, caller_symbols, connect_refs) = build_callers(count);
    repo.write("src/callers.rs", &callers_source);
    repo.commit_all("add fixture sources plus many callers");

    let mut index = extended_fixture_index();
    index.documents.push(SourceDocument {
        path: "src/callers.rs".to_string(),
        encoding: PositionEncoding::Utf8,
    });
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "mycrate",
            vec![DescriptorSegment::new("callers", SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "src/callers.rs".to_string(),
            range: SourceRange::new(0, 4, 0, 11),
            role: OccurrenceRole::Definition,
        }],
    });
    index.symbols.extend(caller_symbols);
    for sym in index.symbols.iter_mut() {
        if sym.terminal_name() == Some("connect") {
            sym.occurrences.extend(connect_refs);
            break;
        }
    }

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    let mut sources = base_sources();
    sources.push(("src/callers.rs".to_string(), callers_source));
    build_from_index(&db, &ws, repo.path(), &index, &sources).unwrap();
    (repo, db)
}

// _(Mismatched continuation token refused)_ — an impact answer is a function of the index *and* the
// diff, and the diff is not a flag. A token minted against one change must not resume against a
// different one: the working tree can move between two pages, which would silently drop or duplicate
// rows under a stable-looking token.
#[test]
fn a_cursor_is_refused_after_the_seeding_change_moves() {
    let (repo, db) = repo_with_many_connect_callers(30);

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);

    let first = run_impact_json(&repo, &db, &[]);
    let cursor = first["page"]["cursor"]
        .as_str()
        .expect("a cursor on a truncated page")
        .to_string();

    // Move the seeding change: same flags, same base revision, different diff.
    let edited_again = edit_line(&edited, 5, "        pub fn disconnect(&self, more: bool) {}");
    repo.write(support::DOC, &edited_again);

    let out = run_impact(&repo, &db, &["--cursor", &cursor]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "a token issued against a different change is refused, not resumed: {}",
        String::from_utf8_lossy(&out.stdout)
    );
}

// _(Dependents order selector: a continuation token binds its ordering — impact)_ — `impact`
// populates the token identity at its own site, apart from `trace`'s, so the binding is pinned
// here through the real command: a cursor minted under the ranked default is refused when
// presented with `--order unranked`, while the same cursor under the same ordering resumes.
#[test]
fn an_impact_cursor_issued_under_ranked_is_refused_under_unranked() {
    let (repo, db) = repo_with_many_connect_callers(30);

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);

    let first = run_impact_json(&repo, &db, &[]);
    let cursor = first["page"]["cursor"]
        .as_str()
        .expect("a cursor on a truncated page")
        .to_string();

    let out = run_impact(&repo, &db, &["--order", "unranked", "--cursor", &cursor]);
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

    // The same token under the same ordering resumes — the refusal above is the ordering switch,
    // not the token itself.
    let resumed = run_impact_json(&repo, &db, &["--cursor", &cursor]);
    assert_eq!(
        resumed["page"]["page_index"], 1,
        "the unswitched cursor resumes the second page: {resumed}"
    );
}

// _(Range answers disclose which snapshot their dependents reflect)_ — there is one index, so a
// range-seeded answer resolves its seeds against the range's pre-change side while drawing its
// dependents from whatever the index holds now. The machine answer names that snapshot on every
// answer; the human render says so only for a range, where the straddle is the surprising part.
#[test]
fn a_range_answer_discloses_the_dependents_snapshot() {
    let (repo, db, _ws) = setup_repo_with_index();
    let base = repo.head();
    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);
    repo.commit_all("edit connect");
    let head = repo.head();

    let range = format!("{base}..{head}");
    let answer = run_impact_json(&repo, &db, &[&range]);
    let report = report(&answer);
    assert_eq!(report["seed_mode"], "range");
    assert_eq!(
        report["dependents_snapshot"], "current_index",
        "the machine answer names the snapshot the dependents came from: {report}"
    );

    let human = run_impact_human(&repo, &db, &[&range]);
    assert!(
        human.contains("current index"),
        "a range answer's render discloses the snapshot: {human}"
    );

    // The working-tree mode's base revision already is the snapshot its dependents reflect, so the
    // line would be noise there.
    let plain = run_impact_human(&repo, &db, &[]);
    assert!(
        !plain.contains("current index"),
        "a working-tree answer carries no snapshot disclosure: {plain}"
    );
}

// _(Following the recovery recipe never touches the queried index)_ — the recipe's own steps are
// executed for real, exactly as a caller pasting the block would run them, and the queried index's
// bytes are compared before and after.
//
// The `c10r build`/`c10r impact` steps are skipped: this test suite's own convention (see the file
// header) is that a live `rust-analyzer` is not exercised by these process tests — every index here
// is built via `build_from_index` over a hand-built `ExtractedIndex` instead, and the throwaway
// worktree's stub `.rs` files carry no `Cargo.toml` a real `rust-analyzer` run could resolve against.
// Every other step — both `git worktree add`s, the untracked-copy loop, `git worktree remove`, and
// the final `rm -f` — runs for real, which is exactly the machinery Fix B/D/E's contract is about:
// none of it may read or write the path the answer was queried from.
#[test]
fn following_the_recipe_leaves_the_queried_index_byte_for_byte_unchanged() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    repo.commit_all("add tracked fixture sources");
    let scratch_content = "pub fn scratch() {}\n";
    repo.write("src/scratch.rs", scratch_content);

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    let mut sources = base_sources();
    sources.push(("src/scratch.rs".to_string(), scratch_content.to_string()));
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &sources).unwrap();

    // Edit connect (the seed) and the untracked scratch file (drift the untracked-source hash), so
    // the answer is approximate and its recipe carries the untracked-copy step.
    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);
    repo.write("src/scratch.rs", "pub fn scratch_edited() {}\n");

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    assert_eq!(report["exactness"], "approximate", "{report}");
    let steps: Vec<String> = report["recovery"]["steps"]
        .as_array()
        .expect("recovery steps")
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .filter(|s| !s.starts_with("c10r build") && !s.contains("c10r impact"))
        .collect();

    let before = std::fs::read(&db).unwrap();

    // `set -e` so a failing step aborts the script immediately: without it, `sh`'s exit status is
    // just the last command's, and a comment-only or `rm -f` final line would report success even if
    // an earlier `git worktree add` failed.
    let script = format!("set -e\n{}", steps.join("\n"));
    let status = Command::new("sh")
        .arg("-c")
        .arg(&script)
        .current_dir(repo.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .expect("sh runs");
    assert!(status.success(), "the recipe's non-c10r steps failed to run:\n{script}");

    // Read rather than unwrap blindly: the defect this pins removed the queried index outright, so
    // the absence must read as "the recipe destroyed it" rather than as a bare I/O panic.
    let after = std::fs::read(&db).unwrap_or_else(|e| {
        panic!(
            "the recipe removed the index it was queried from ({}): {e}",
            db.display()
        )
    });
    assert_eq!(
        before, after,
        "the recipe must never write the index it was queried from"
    );
}

// Following the recovery recipe to convergence.
//
// The delta requires that following an approximate answer's recipe *yields an exact answer for the
// seed mode it was emitted for*. That is a claim about the recipe as a whole, so the tests below run
// it as a whole: every emitted step executes for real through `sh`, except the single `c10r build`
// line, which cannot run here (no live `rust-analyzer` — see the file header). The substitute is
// driven entirely by the recipe's own text: the root, `--db`, and `--workspace` the substitute uses
// are parsed out of the emitted build step and its own variable assignments, so a recipe that names
// the wrong tree, the wrong index, or the wrong workspace identity builds the wrong index and the
// re-run reports approximate.

/// Split a shell command line into its words, respecting single quotes, double quotes, and
/// backslash escapes. Quotes are kept in the returned words; [`expand_word`] removes them.
fn split_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if !in_single => {
                current.push(c);
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                }
                started = true;
            }
            '\'' if !in_double => {
                in_single = !in_single;
                current.push(c);
                started = true;
            }
            '"' if !in_single => {
                in_double = !in_double;
                current.push(c);
                started = true;
            }
            c if c.is_whitespace() && !in_single && !in_double => {
                if started {
                    words.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(current);
    }
    words
}

/// Expand one shell word to the literal string `sh` would pass as an argument: strip quoting, honor
/// backslash escapes, and substitute `$NAME` / `${NAME}` / `${NAME:-default}` from `vars`.
///
/// # Panics
///
/// Panics when the word expands a variable `vars` does not carry and that has no default — a recipe
/// referring to a variable it never set would otherwise silently expand to nothing.
fn expand_word(word: &str, vars: &BTreeMap<String, String>) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    while i < chars.len() {
        match chars[i] {
            '\\' if !in_single => {
                i += 1;
                if i < chars.len() {
                    out.push(chars[i]);
                    i += 1;
                }
            }
            '\'' if !in_double => {
                in_single = !in_single;
                i += 1;
            }
            '"' if !in_single => {
                in_double = !in_double;
                i += 1;
            }
            '$' if !in_single => {
                i += 1;
                let (name, default) = if chars.get(i) == Some(&'{') {
                    i += 1;
                    let mut body = String::new();
                    while i < chars.len() && chars[i] != '}' {
                        body.push(chars[i]);
                        i += 1;
                    }
                    i += 1; // past the closing brace
                    match body.split_once(":-") {
                        Some((name, default)) => (name.to_string(), Some(default.to_string())),
                        None => (body, None),
                    }
                } else {
                    let mut name = String::new();
                    while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                        name.push(chars[i]);
                        i += 1;
                    }
                    (name, None)
                };
                let value = vars
                    .get(&name)
                    .cloned()
                    .or(default)
                    .unwrap_or_else(|| panic!("the recipe expands ${name}, which no earlier step sets"));
                out.push_str(&value);
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Whether `step` is a plain shell variable assignment (`NAME=value`).
fn is_assignment(step: &str) -> bool {
    match step.split_once('=') {
        Some((name, _)) => {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        }
        None => false,
    }
}

/// The shell variables the recipe's own assignment steps define, resolved in order against `tmpdir`
/// as `TMPDIR` — the same value the executed steps run with, so the paths this test resolves and the
/// paths the recipe creates are the same paths.
fn recipe_vars(steps: &[String], tmpdir: &Path) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    vars.insert("TMPDIR".to_string(), tmpdir.display().to_string());
    for step in steps {
        if !is_assignment(step) {
            continue;
        }
        let (name, rhs) = step.split_once('=').expect("is_assignment checked the shape");
        let value = expand_word(rhs, &vars);
        vars.insert(name.to_string(), value);
    }
    vars
}

/// The root, index path, and workspace identity the recipe's `c10r build` step names, with every
/// shell word unquoted and expanded.
struct BuildStep {
    root: PathBuf,
    db: PathBuf,
    workspace: String,
}

fn parse_build_step(step: &str, vars: &BTreeMap<String, String>) -> BuildStep {
    let words: Vec<String> = split_words(step).iter().map(|w| expand_word(w, vars)).collect();
    assert!(words.len() >= 3, "the build step has a positional root: {step}");
    assert_eq!(words[0], "c10r", "{step}");
    assert_eq!(words[1], "build", "{step}");
    assert!(
        !words[2].starts_with('-'),
        "the build step's third word is its positional root: {step}"
    );
    let mut db = None;
    let mut workspace = None;
    let mut i = 3;
    while i < words.len() {
        let value = words
            .get(i + 1)
            .unwrap_or_else(|| panic!("{} carries a value in the build step: {step}", words[i]));
        match words[i].as_str() {
            "--db" => db = Some(value.clone()),
            "--workspace" => workspace = Some(value.clone()),
            other => panic!("unexpected flag {other} in the recipe's build step: {step}"),
        }
        i += 2;
    }
    BuildStep {
        root: PathBuf::from(&words[2]),
        db: PathBuf::from(db.expect("the build step names --db")),
        workspace: workspace.expect("the build step names --workspace"),
    }
}

/// Put the binary under test on a `PATH` under `dir` as plain `c10r`, so the recipe's own
/// `c10r impact` line runs verbatim against it rather than against whatever `c10r` the developer
/// happens to have installed. Returns the `PATH` value to run the recipe's steps with.
fn path_with_c10r(dir: &Path) -> OsString {
    let exe = Path::new(env!("CARGO_BIN_EXE_c10r"));
    let linked = dir.join("c10r");
    if std::fs::hard_link(exe, &linked).is_err() {
        std::fs::copy(exe, &linked).expect("the binary under test can be placed on the recipe's PATH");
    }
    let mut path = dir.as_os_str().to_os_string();
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    path
}

/// Run `lines` as one `sh` script under `set -e`, in `dir`, with the recipe's `TMPDIR` and the
/// binary under test on `PATH`.
fn run_recipe_steps(lines: &[String], dir: &Path, tmpdir: &Path, path: &OsString) -> std::process::Output {
    let script = format!("set -e\n{}", lines.join("\n"));
    let out = Command::new("sh")
        .arg("-c")
        .arg(&script)
        .current_dir(dir)
        .env("TMPDIR", tmpdir)
        .env("PATH", path)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("sh runs");
    assert!(
        out.status.success(),
        "a recipe step failed:\n{script}\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

/// Follow `report`'s recovery recipe end to end and return the answer its own re-run step produces.
///
/// Only the `c10r build` line is substituted, and the substitution reads its root, index path, and
/// workspace identity out of that very line: `build_from_index` stands in for the analyzer, over the
/// sources actually discovered on disk at the root the recipe named. Every other step — the worktree
/// materializations, the untracked-copy loop, the re-run, and the cleanup — is executed by `sh`
/// exactly as emitted, from the directory the recipe's own text dictates.
fn follow_recipe(
    report: &serde_json::Value,
    workspace_dir: &Path,
    tmpdir: &Path,
    index: &ExtractedIndex,
) -> serde_json::Value {
    let steps: Vec<String> = report["recovery"]["steps"]
        .as_array()
        .expect("an approximate answer carries recovery steps")
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect();

    let vars = recipe_vars(&steps, tmpdir);
    let build_at = steps
        .iter()
        .position(|s| s.starts_with("c10r build"))
        .expect("the recipe builds a throwaway index");
    let rerun_at = steps
        .iter()
        .position(|s| s.contains("c10r impact"))
        .expect("the recipe re-runs the assessment");
    assert!(build_at < rerun_at, "the recipe builds before it re-queries: {steps:?}");

    let assignments: Vec<String> = steps.iter().filter(|s| is_assignment(s)).cloned().collect();
    let bin_dir = tempfile::tempdir().unwrap();
    let path = path_with_c10r(bin_dir.path());

    // Everything up to the build step: the variable assignments, the worktree materializations, and
    // the untracked-copy loop when one was emitted.
    run_recipe_steps(&steps[..build_at], workspace_dir, tmpdir, &path);

    // The one substituted step, driven by the emitted build step's own words.
    let build = parse_build_step(&steps[build_at], &vars);
    let sources = collect_rust_sources(&build.root)
        .unwrap_or_else(|e| panic!("the recipe's build root {} is readable: {e}", build.root.display()));
    assert!(
        !sources.is_empty(),
        "the recipe's build root {} holds the workspace's sources",
        build.root.display()
    );
    build_from_index(&build.db, &build.workspace, &build.root, index, &sources).unwrap();

    // The re-run, verbatim apart from `--json`: the answer has to be machine-readable to be asserted
    // on, and `--json` is a global flag, so it goes in front of the subcommand without disturbing
    // the step's own arguments or its surrounding subshell.
    let rerun = steps[rerun_at].replace("c10r impact", "c10r --json impact");
    let mut rerun_script = assignments.clone();
    rerun_script.push(rerun);
    let out = run_recipe_steps(&rerun_script, workspace_dir, tmpdir, &path);
    let answer: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("the recipe's re-run emits a parseable --json answer");

    // The cleanup steps, also for real: the recipe promises to leave nothing behind.
    let mut cleanup = assignments;
    cleanup.extend(steps[rerun_at + 1..].iter().cloned());
    run_recipe_steps(&cleanup, workspace_dir, tmpdir, &path);

    answer
}

// _(Following the recipe converges — working-tree mode)_ — an approximate working-tree answer's
// recipe, run end to end, produces an exact answer. This is the executable evidence for "following
// it SHALL yield an exact answer for the seed mode it was emitted for": the recipe's throwaway index
// is built at the base revision *with the untracked source copied in*, which is exactly what makes
// the re-run's reverted hash match — drop the copy step and the re-run stays approximate forever.
#[test]
fn following_the_recipe_converges_to_an_exact_working_tree_answer() {
    let tmpdir = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    repo.commit_all("add tracked fixture sources");
    let scratch_content = "pub fn scratch() {}\n";
    repo.write("src/scratch.rs", scratch_content);

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    let mut sources = base_sources();
    sources.push(("src/scratch.rs".to_string(), scratch_content.to_string()));
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &sources).unwrap();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);
    repo.write("src/scratch.rs", "pub fn scratch_edited() {}\n");

    let answer = run_impact_json(&repo, &db, &[]);
    let first = report(&answer);
    assert_eq!(first["exactness"], "approximate", "{first}");

    let rerun = follow_recipe(first, repo.path(), tmpdir.path(), &extended_fixture_index());
    let converged = report(&rerun);
    assert_eq!(converged["seed_mode"], "working_tree", "{rerun}");
    assert_eq!(
        converged["exactness"], "exact",
        "following the recipe yields the exact answer it promises: {rerun}"
    );
}

// _(Following the recipe converges — revision-range mode)_ — the same end-to-end run for a range,
// whose recipe additionally materializes the range's head and re-queries from it. Reverting an
// `A..B` diff reconstructs `A` only from a tree at `B`, so a recipe that re-ran from the original
// workspace would recompute the same unreconstructable hybrid and never converge.
//
// The checkout is deliberately advanced past the range's head, which is what makes the head-side
// worktree load-bearing: with the workspace sitting at `B` the re-run would converge from there too,
// and the test would pass even for a recipe that never materialized the head at all.
#[test]
fn following_the_recipe_converges_to_an_exact_range_answer() {
    let tmpdir = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    repo.commit_all("commit1: fixture sources");
    let sha1 = repo.head();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);
    repo.commit_all("commit2: edit connect");
    let sha2 = repo.head();

    // Advance past the range's head with a change to a file source discovery never collects, so the
    // checkout is no longer the range's head while the discovered `.rs` tree still is.
    repo.write("README.md", "# advanced past the range head\n");
    repo.commit_all("commit3: advance past the range head, touching only a non-source file");
    assert_ne!(repo.head(), sha2, "the checkout has moved past the range's head");

    // Built over the range's HEAD-side tree, so the index does not match the range's pre-change side
    // and the answer is approximate for a reason the recipe can actually repair.
    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    let head_sources = vec![
        (support::DOC.to_string(), edited.clone()),
        ("other/extra.rs".to_string(), extra_source().to_string()),
    ];
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &head_sources).unwrap();

    let range = format!("{sha1}..{sha2}");
    let answer = run_impact_json(&repo, &db, &[&range]);
    let first = report(&answer);
    assert_eq!(first["seed_mode"], "range");
    assert_eq!(first["exactness"], "approximate", "{first}");

    let rerun = follow_recipe(first, repo.path(), tmpdir.path(), &extended_fixture_index());
    let converged = report(&rerun);
    assert_eq!(converged["seed_mode"], "range", "{rerun}");
    assert_eq!(
        converged["exactness"], "exact",
        "the range recipe converges from a worktree at the range's head: {rerun}"
    );
}

// _(A range recipe converges for a workspace below the repository root)_ — the re-run step must
// `cd` to the workspace's own directory inside the head worktree, not to the worktree's root.
// Landing on the repository root makes the re-run's discovered set the whole repository rather than
// the workspace subtree, so its pre-change hash can never match an index built over that subtree and
// the procedure never converges — permanently approximate for every workspace that is not the
// repository root.
#[test]
fn a_range_recipe_converges_for_a_workspace_below_the_repository_root() {
    let tmpdir = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    repo.write("sub/src/net.rs", support::SOURCE);
    repo.write("sub/other/extra.rs", extra_source());
    repo.commit_all("commit1: fixture sources under sub/");
    let sha1 = repo.head();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write("sub/src/net.rs", &edited);
    repo.commit_all("commit2: edit connect");
    let sha2 = repo.head();

    // Advance past the range's head, so the re-run genuinely has to happen in the head-side worktree
    // — and therefore in that worktree's `sub/` directory rather than at its root.
    repo.write("README.md", "# advanced past the range head\n");
    repo.commit_all("commit3: advance past the range head, touching only a non-source file");

    let workspace_dir = repo.path().join("sub");
    let db = workspace_dir.join(".c10r/index.db");
    let ws = resolve_workspace(None, &workspace_dir).unwrap().as_str().to_string();
    let head_sources = vec![
        (support::DOC.to_string(), edited.clone()),
        ("other/extra.rs".to_string(), extra_source().to_string()),
    ];
    build_from_index(&db, &ws, &workspace_dir, &extended_fixture_index(), &head_sources).unwrap();

    let range = format!("{sha1}..{sha2}");
    let out = Command::new(env!("CARGO_BIN_EXE_c10r"))
        .current_dir(&workspace_dir)
        .arg("--db")
        .arg(&db)
        .arg("--json")
        .arg("impact")
        .arg(&range)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).expect("the --json answer parses");
    let first = report(&answer);
    assert_eq!(first["seed_mode"], "range");
    assert_eq!(first["exactness"], "approximate", "{first}");

    // The emitted step itself, before running anything: the re-run's directory carries the
    // workspace's repository-relative prefix.
    let steps: Vec<String> = first["recovery"]["steps"]
        .as_array()
        .expect("recovery steps")
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect();
    let rerun = steps
        .iter()
        .find(|s| s.starts_with("( cd "))
        .expect("a range recipe re-runs in a subshell cd'd to the head worktree");
    assert!(
        rerun.contains("/sub/"),
        "the re-run's directory carries the workspace prefix, not the worktree root: {rerun}"
    );

    let rerun_answer = follow_recipe(first, &workspace_dir, tmpdir.path(), &extended_fixture_index());
    let converged = report(&rerun_answer);
    assert_eq!(converged["seed_mode"], "range", "{rerun_answer}");
    assert_eq!(
        converged["exactness"], "exact",
        "a workspace below the repository root converges too: {rerun_answer}"
    );
}

// _(A bare single-revision spec names no range head)_ — `git diff <rev>` spans that revision to the
// worktree exactly as the working-tree mode spans `HEAD` to the worktree, so nothing sits outside
// the selected diff and the pre-change side is reconstructible. HEAD here is deliberately *not*
// `<rev>`: treating a bare spec as a range would compare its head against the checkout, find them
// different, and grade this approximate.
#[test]
fn a_bare_single_revision_spec_is_reconstructible() {
    let (repo, db, _ws) = setup_repo_with_index();
    let base = repo.head();

    // Advance HEAD past the base with a change to a file source discovery never collects, so the
    // discovered `.rs` tree is untouched and only the checkout's identity has moved.
    repo.write("README.md", "# advanced past the base\n");
    repo.commit_all("commit2: advance past the base, touching only a non-source file");
    assert_ne!(repo.head(), base, "HEAD has moved past the spec's revision");

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);

    let answer = run_impact_json(&repo, &db, &[&base]);
    let report = report(&answer);
    assert_eq!(report["seed_mode"], "range");
    assert_eq!(report["base_revision"], base);
    assert_eq!(seed_names(report), vec!["connect".to_string()]);
    assert_eq!(
        report["exactness"], "exact",
        "a bare spec names no range head, so nothing sits outside the diff it selects: {report}"
    );
    assert!(
        report["recovery"].is_null(),
        "an exact answer carries no recipe: {report}"
    );
}

// _(A range at the checkout with an uncommitted edit to a discovered source)_ — the range's head
// *is* what is checked out, so the head check passes; what disqualifies the answer is the
// uncommitted edit. The edit deliberately lands in the file the range's own diff already touches, so
// the wholesale base-content substitution discards it too and the reverted hash still matches the
// index — leaving the uncommitted-source check as the only thing that can catch it. The clean run
// first pins that the very same range grades exact without the edit, so the grade change traces to
// the edit alone.
#[test]
fn a_range_at_the_checkout_with_an_uncommitted_source_edit_is_approximate() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    repo.commit_all("commit1: fixture sources");
    let sha1 = repo.head();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);
    repo.commit_all("commit2: edit connect");
    let sha2 = repo.head();

    // Built at the range's pre-change side, so the reverted hash matches.
    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &base_sources()).unwrap();

    let range = format!("{sha1}..{sha2}");
    let clean = run_impact_json(&repo, &db, &[&range]);
    assert_eq!(
        report(&clean)["exactness"],
        "exact",
        "with the checkout clean at the range's head, the range reconstructs: {clean}"
    );

    // An uncommitted edit to a discovered source — in the very file the range's diff touches, so the
    // reverted content, and therefore the hash, is unchanged.
    let both_edited = edit_line(&edited, 5, "        pub fn disconnect(&self, extra: bool) {}");
    repo.write(support::DOC, &both_edited);

    let dirty = run_impact_json(&repo, &db, &[&range]);
    let dirty_report = report(&dirty);
    assert_eq!(seed_names(dirty_report), vec!["connect".to_string()]);
    assert_eq!(
        dirty_report["exactness"], "approximate",
        "an uncommitted edit to a discovered source is lost by the substitution, so the hash match \
         alone must not be trusted: {dirty_report}"
    );
    assert!(
        !dirty_report["recovery"].is_null(),
        "an approximate answer carries a recipe: {dirty_report}"
    );
}

/// Extend `index` with the generated `src/callers.rs` module: `count` functions calling `connect`,
/// their persisted symbols, and their reference occurrences onto `connect`. Returns the source text
/// to write to disk.
fn add_callers_module(index: &mut ExtractedIndex, count: usize) -> String {
    let (source, symbols, references) = build_callers(count);
    index.documents.push(SourceDocument {
        path: "src/callers.rs".to_string(),
        encoding: PositionEncoding::Utf8,
    });
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "mycrate",
            vec![DescriptorSegment::new("callers", SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "src/callers.rs".to_string(),
            range: SourceRange::new(0, 4, 0, 11),
            role: OccurrenceRole::Definition,
        }],
    });
    index.symbols.extend(symbols);
    for sym in index.symbols.iter_mut() {
        if sym.terminal_name() == Some("connect") {
            sym.occurrences.extend(references);
            break;
        }
    }
    source
}

// _(Two ranges sharing a base do not share a continuation token)_ — `A..B` and `A..C` present the
// same flags and resolve to the same base revision, so nothing but the patch itself distinguishes
// them. A token bound only to the flags plus the resolved revision would resume `A..B`'s page
// against `A..C`'s results, silently serving rows from a change the caller never asked about.
#[test]
fn a_cursor_is_refused_across_two_ranges_sharing_a_base() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());

    let mut index = extended_fixture_index();
    let callers_source = add_callers_module(&mut index, 30);
    repo.write("src/callers.rs", &callers_source);
    repo.commit_all("commit1: fixture sources plus many callers");
    let sha_a = repo.head();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);
    repo.commit_all("commit2: edit connect");
    let sha_b = repo.head();

    let edited_again = edit_line(&edited, 5, "        pub fn disconnect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited_again);
    repo.commit_all("commit3: edit disconnect");
    let sha_c = repo.head();

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    let mut sources = base_sources();
    sources.push(("src/callers.rs".to_string(), callers_source));
    build_from_index(&db, &ws, repo.path(), &index, &sources).unwrap();

    let range_ab = format!("{sha_a}..{sha_b}");
    let range_ac = format!("{sha_a}..{sha_c}");

    let first = run_impact_json(&repo, &db, &[&range_ab]);
    assert_eq!(report(&first)["base_revision"], sha_a);
    let cursor = first["page"]["cursor"]
        .as_str()
        .expect("a cursor on a truncated page")
        .to_string();

    // Guard the premise: the other range really does resolve to the same base revision, so the two
    // are told apart by nothing but the patch digest.
    let other = run_impact_json(&repo, &db, &[&range_ac]);
    assert_eq!(
        report(&other)["base_revision"],
        sha_a,
        "the two ranges share a base revision: {other}"
    );

    let out = run_impact(&repo, &db, &[&range_ac, "--cursor", &cursor]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "a token issued for A..B is refused against A..C, not resumed: {}",
        String::from_utf8_lossy(&out.stdout)
    );
}

// _(The impact set carries no forward reach)_ — the requirement makes the impact set exactly the
// reverse-reachability closure of the seeds. The seed here deliberately *uses* two other symbols
// (`Client` and `connect`) while being used by one (`use_open`): a regression that also unioned the
// forward, callee-direction reach would report the two callees alongside the one real dependent.
#[test]
fn the_impact_set_carries_no_callee_direction_reach() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    let user_source = "mod user {\n    pub fn use_open() { open(); }\n}\n";
    repo.write("src/user.rs", user_source);
    repo.commit_all("add fixture sources plus a caller of open");

    let mut index = extended_fixture_index();
    index.documents.push(SourceDocument {
        path: "src/user.rs".to_string(),
        encoding: PositionEncoding::Utf8,
    });
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "mycrate",
            vec![DescriptorSegment::new("user", SegmentKind::Module)],
        )),
        kind: SymbolKind::Module,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "src/user.rs".to_string(),
            range: SourceRange::new(0, 4, 0, 8),
            role: OccurrenceRole::Definition,
        }],
    });
    index.symbols.push(ExtractedSymbol {
        descriptor: Some(Descriptor::new(
            "mycrate",
            vec![
                DescriptorSegment::new("user", SegmentKind::Module),
                DescriptorSegment::new("use_open", SegmentKind::Method),
            ],
        )),
        kind: SymbolKind::Function,
        class: SymbolClass::InWorkspace,
        // `    pub fn use_open() { open(); }` — the name occupies columns 11..19 of line 1.
        occurrences: vec![ExtractedOccurrence {
            document_path: "src/user.rs".to_string(),
            range: SourceRange::new(1, 11, 1, 19),
            role: OccurrenceRole::Definition,
        }],
    });
    // The `open()` call inside `use_open`, at columns 24..28 of the same line: a reference onto
    // `open`, which is what makes `use_open` depend on it.
    for sym in index.symbols.iter_mut() {
        if sym.terminal_name() == Some("open") {
            sym.occurrences.push(ExtractedOccurrence {
                document_path: "src/user.rs".to_string(),
                range: SourceRange::new(1, 24, 1, 28),
                role: OccurrenceRole::Reference,
            });
            break;
        }
    }

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    let mut sources = base_sources();
    sources.push(("src/user.rs".to_string(), user_source.to_string()));
    build_from_index(&db, &ws, repo.path(), &index, &sources).unwrap();

    // Guard the premise: the seed really does have outgoing dependency edges, so a forward-reach
    // regression would have something to find. Seeding `Client` and `connect` each reports `open` as
    // a dependent, which is exactly the `open → Client` and `open → connect` uses edges — the edges a
    // forward walk from `open` would traverse in the other direction.
    for (line, replacement) in [
        (2usize, "    pub struct Client; // touched"),
        (4, "        pub fn connect(&self, extra: bool) {}"),
    ] {
        repo.write(support::DOC, &edit_line(support::SOURCE, line, replacement));
        let premise = run_impact_json(&repo, &db, &[]);
        assert!(
            dependent_names(report(&premise)).contains(&"open".to_string()),
            "the seed has an outgoing edge onto this symbol: {premise}"
        );
    }

    // `open`'s own declaration line: `open` uses `Client` (its return type) and `connect` (inside
    // its closure), and is used by `use_open`.
    let edited = edit_line(support::SOURCE, 7, "    pub fn open() -> Client { // touched");
    repo.write(support::DOC, &edited);

    let answer = run_impact_json(&repo, &db, &[]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["open".to_string()]);
    let dependents = dependent_names(report);
    assert_eq!(
        dependents,
        vec!["use_open".to_string()],
        "the impact set is the reverse-reachability closure and nothing else: {report}"
    );
    for callee in ["Client", "connect"] {
        assert!(
            !dependents.contains(&callee.to_string()),
            "{callee} is what the seed uses, not what uses the seed: {report}"
        );
    }
}

// _(Every page repeats the answer's disclosures)_ — bounding splits the dependent rows across pages,
// but the exactness label, the recovery recipe, and the disclosed unmappable regions are properties
// of the whole answer. A caller who only ever reads the second page must still see that the answer
// is approximate, how to make it exact, and which changed regions this index could not resolve.
#[test]
fn every_page_of_a_capped_answer_repeats_its_disclosures() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    // Tracked, but never referenced by the index at all, so editing it discloses an unmappable region.
    repo.write("src/untouched.rs", "pub fn untouched() {}\n");

    let mut index = extended_fixture_index();
    let callers_source = add_callers_module(&mut index, 30);
    repo.write("src/callers.rs", &callers_source);
    repo.commit_all("add fixture sources, many callers, and an unindexed tracked file");

    // Untracked at build time, to drive the approximate grade and the untracked-copy step.
    let scratch_content = "pub fn scratch() {}\n";
    repo.write("src/scratch.rs", scratch_content);

    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);
    let mut sources = base_sources();
    sources.push(("src/callers.rs".to_string(), callers_source));
    sources.push(("src/untouched.rs".to_string(), "pub fn untouched() {}\n".to_string()));
    sources.push(("src/scratch.rs".to_string(), scratch_content.to_string()));
    build_from_index(&db, &ws, repo.path(), &index, &sources).unwrap();

    let edited = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    repo.write(support::DOC, &edited);
    repo.write("src/untouched.rs", "pub fn untouched_edited() {}\n");
    repo.write("src/scratch.rs", "pub fn scratch_edited() {}\n");
    let head = repo.head();

    let first = run_impact_json(&repo, &db, &[]);
    assert_eq!(first["page"]["truncated"], true, "{first}");
    assert_eq!(dependent_names(report(&first)).len(), 25, "{first}");
    let cursor = first["page"]["cursor"]
        .as_str()
        .expect("a cursor on a truncated page")
        .to_string();

    let second = run_impact_json(&repo, &db, &["--cursor", &cursor]);
    assert_eq!(
        dependent_names(report(&second)).len(),
        6,
        "the remaining six resume: {second}"
    );

    for (label, answer) in [("first", &first), ("second", &second)] {
        let report = report(answer);
        assert_eq!(
            report["exactness"], "approximate",
            "the {label} page carries the freshness label: {report}"
        );
        let recovery = &report["recovery"];
        assert!(
            !recovery.is_null(),
            "the {label} page carries the recovery recipe: {report}"
        );
        assert_eq!(recovery["base_revision"], head, "the {label} page: {recovery}");
        assert_eq!(recovery["workspace"], ws, "the {label} page: {recovery}");
        assert!(
            recovery["steps"]
                .as_array()
                .expect("recovery steps")
                .iter()
                .any(|s| s.as_str().unwrap().starts_with("c10r build")),
            "the {label} page's recipe is complete, not a stub: {recovery}"
        );
        let unmappable = report["unmappable"]
            .as_array()
            .unwrap_or_else(|| panic!("the {label} page discloses unmappable regions: {report}"));
        assert!(
            unmappable.iter().any(|u| u["document_path"] == "src/untouched.rs"),
            "the {label} page discloses the region in the unindexed tracked file: {report}"
        );
    }
}

// _(Stores record and disclose their workspace: an impact answer discloses too)_ — `impact` assembles
// its own answer, so the workspace disclosure has to reach it as well: an assessment read from a
// store recorded for another workspace carries the mismatch marker, and one read from the workspace
// its store describes carries none.
#[test]
fn an_impact_answer_discloses_a_workspace_mismatch() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    repo.commit_all("add fixture sources");
    let db = repo.path().join(".c10r/index.db");
    let ws = workspace_id(&repo);

    // The index records a workspace that is not the one the assessment is run from.
    let elsewhere = tempfile::tempdir().unwrap();
    build_from_index(&db, &ws, elsewhere.path(), &extended_fixture_index(), &base_sources()).unwrap();

    repo.write(
        support::DOC,
        &edit_line(support::SOURCE, 4, "        pub fn connect(&self, x: u8) {}"),
    );
    let out = run_impact(&repo, &db, &[]);
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).expect("impact emits JSON");
    assert_eq!(
        report["workspace_relation"]["state"], "mismatched",
        "the impact answer discloses the mismatch: {report}"
    );

    // Rebuilt for this workspace, the same assessment carries no marker.
    build_from_index(&db, &ws, repo.path(), &extended_fixture_index(), &base_sources()).unwrap();
    let out = run_impact(&repo, &db, &[]);
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).expect("impact emits JSON");
    assert!(
        report.get("workspace_relation").is_none(),
        "a matched workspace carries no marker: {report}"
    );
}

// _(Ordering disclosure: impact answers carry it too)_ — the impact answer envelope discloses the
// ordering in effect through the same single structural field a `dependents` trace carries:
// `ranked` by default, `unranked` on request — a separate wiring site from `trace`, checked
// separately.
#[test]
fn impact_answers_disclose_the_ordering_in_effect() {
    let (repo, db, _ws) = setup_repo_with_index();
    repo.write(
        support::DOC,
        &edit_line(support::SOURCE, 4, "        pub fn connect(&self, x: u8) {}"),
    );

    let ranked = run_impact_json(&repo, &db, &[]);
    assert_eq!(ranked["ordering"], "ranked", "the default is disclosed: {ranked}");

    let unranked = run_impact_json(&repo, &db, &["--order", "unranked"]);
    assert_eq!(unranked["ordering"], "unranked", "the request is disclosed: {unranked}");
}

// _(Dependent via override)_ — a diff that changes a trait method's declaration seeds that method;
// the impls that override it and the callers of those impls reach it, so both appear in the answer.
#[test]
fn a_changed_base_method_lists_its_overrides_and_their_callers() {
    let repo = TestRepo::new();
    let sources = support::method_overrides_rust_sources();
    for (path, text) in &sources {
        repo.write(path, text);
    }
    repo.commit_all("add override fixture");
    let db = repo.path().join(".c10r/index.db");
    build_from_index(
        &db,
        &workspace_id(&repo),
        repo.path(),
        &support::method_overrides_rust_index(),
        &sources,
    )
    .unwrap();

    let traits = &sources.iter().find(|(path, _)| path == "src/traits.rs").unwrap().1;
    repo.write("src/traits.rs", &edit_line(traits, 3, "    fn req(&self) -> u64;"));

    let answer = run_impact_json(&repo, &db, &["--depth", "2"]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["req".to_string()]);
    let rows: Vec<(String, u64, String)> = report["dependents"]["detail"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["symbol"]["canonical_id"].as_str().unwrap().to_string(),
                d["distance"].as_u64().unwrap(),
                d["kind"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    for implementer in ["Gadget", "Widget"] {
        assert!(
            rows.iter().any(|(id, distance, kind)| {
                id.ends_with(&format!("impls::impl::{implementer}::Req::req")) && *distance == 1 && kind == "overrides"
            }),
            "the {implementer} override is a distance-one `overrides` dependent: {rows:?}"
        );
    }
    assert!(
        rows.iter()
            .any(|(id, distance, _)| id.ends_with("callers::call_all") && *distance == 2),
        "a caller of an override is a distance-two dependent: {rows:?}"
    );
}

// _(A change touching no indexed symbol is typed absence)_ over a Python repository — a comment
// inserted between declarations touches no declaration, so the answer is a definite none and the
// changed region is not disclosed as unmappable.
#[test]
fn a_python_comment_only_change_is_typed_absence() {
    let located = python_located_repo();
    let mut lines: Vec<&str> = PYTHON_NET_SOURCE.lines().collect();
    lines.insert(4, "# just a comment");
    let mut edited = lines.join("\n");
    edited.push('\n');
    located.repo.write(located.doc, &edited);

    let answer = run_impact_json(&located.repo, &located.db, &[]);
    let report = report(&answer);
    assert_eq!(report["seed_outcome"], "no_indexed_symbol_touched", "{report}");
    assert!(seed_names(report).is_empty(), "{report}");
    assert!(dependent_names(report).is_empty(), "{report}");
    assert!(report["unmappable"].is_null(), "{report}");
}

// _(Staged mode)_ over a Python repository — with `connect`'s edit staged and a separate, unstaged
// edit to `open_client` in the same file, `--staged` seeds only the staged change.
#[test]
fn python_staged_mode_seeds_only_the_staged_edit() {
    let located = python_located_repo();
    located.repo.write(located.doc, &located.edited_source);
    located.repo.git(&["add", located.doc]);
    located.repo.write(
        located.doc,
        &edit_line(&located.edited_source, 6, "def open_client(extra):"),
    );

    let answer = run_impact_json(&located.repo, &located.db, &["--staged"]);
    let report = report(&answer);
    assert_eq!(report["seed_mode"], "staged");
    assert_eq!(
        seed_names(report),
        vec!["connect".to_string()],
        "the unstaged open_client edit is invisible to --staged: {report}"
    );
}

// _(Rename plus edit)_ over a Python repository — a renamed and edited file resolves its symbol at
// the pre-change path and returns that symbol's dependents.
#[test]
fn python_rename_plus_edit_resolves_at_the_pre_change_path() {
    let located = python_located_repo();
    std::fs::remove_file(located.repo.path().join(located.doc)).unwrap();
    located.repo.write("src/net_renamed.py", &located.edited_source);
    located.repo.git(&["add", "-A"]);

    let answer = run_impact_json(&located.repo, &located.db, &[]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["connect".to_string()], "{report}");
    assert_eq!(dependent_names(report), vec!["open_client".to_string()], "{report}");
}

// _(Dependent via override)_ over Python — a diff that changes a base method's declaration seeds it,
// and the subclass method that overrides it is a distance-one `overrides` dependent.
#[test]
fn a_changed_python_base_method_lists_its_override() {
    for file in ["index.scip", "ty-scip.scip"] {
        let repo = TestRepo::new();
        let sources = support::method_overrides_python_sources();
        for (path, text) in &sources {
            repo.write(path, text);
        }
        repo.commit_all("add python override fixture");
        let db = repo.path().join(".c10r/index.db");
        build_from_index(
            &db,
            &workspace_id(&repo),
            repo.path(),
            &support::method_overrides_python_index_from(file),
            &sources,
        )
        .unwrap();

        let plain = &sources.iter().find(|(path, _)| path == "pkg/plain.py").unwrap().1;
        repo.write("pkg/plain.py", &edit_line(plain, 3, "        return \"edited\""));

        let answer = run_impact_json(&repo, &db, &[]);
        let report = report(&answer);
        assert_eq!(seed_names(report), vec!["speak".to_string()], "{file}: {report}");
        let rows = report["dependents"]["detail"].as_array().unwrap();
        assert!(
            rows.iter().any(|d| {
                d["symbol"]["canonical_id"].as_str().unwrap().contains("PlainChild")
                    && d["distance"] == 1
                    && d["kind"] == "overrides"
            }),
            "{file}: the override is a distance-one `overrides` dependent: {report}"
        );
        assert!(
            dependent_names(report).contains(&"use_plain".to_string()),
            "{file}: the caller of the base method is a dependent: {report}"
        );
    }
}

// _(Signature-only edit)_ over Python — adding a parameter on a method's declaration line seeds the
// method, so the method's callers are its dependents.
#[test]
fn a_python_signature_edit_seeds_the_method_and_returns_its_callers() {
    for file in ["index.scip", "ty-scip.scip"] {
        let repo = TestRepo::new();
        let sources = support::method_overrides_python_sources();
        for (path, text) in &sources {
            repo.write(path, text);
        }
        repo.commit_all("add python override fixture");
        let db = repo.path().join(".c10r/index.db");
        build_from_index(
            &db,
            &workspace_id(&repo),
            repo.path(),
            &support::method_overrides_python_index_from(file),
            &sources,
        )
        .unwrap();

        let plain = &sources.iter().find(|(path, _)| path == "pkg/plain.py").unwrap().1;
        repo.write("pkg/plain.py", &edit_line(plain, 2, "    def speak(self, loud):"));

        let answer = run_impact_json(&repo, &db, &[]);
        let report = report(&answer);
        assert_eq!(
            seed_names(report),
            vec!["speak".to_string()],
            "{file}: the edited method is the only seed: {report}"
        );
        assert_eq!(
            dependent_distance(report, "use_plain"),
            Some(1),
            "{file}: the method's caller is a distance-one dependent: {report}"
        );
    }
}

// _(Impact unions the dependents of every touched symbol)_, _(Impact carries the horizon
// disclosure)_, and _(Impact answers order each layer by importance)_ — through the command. Editing
// `Client` and `connect` together reaches `open` from both seeds, and it is reported once. `user1`
// calls both `z_hub` and `connect`, so its shortest distance is one, not two. At depth one the users
// of `z_hub` lie beyond the bound and are disclosed as such. `a_leaf` and `z_hub` are at the same
// distance, but only `z_hub` is used by others: the ranked layer puts it first, the unranked layer
// keeps identity order.
#[test]
fn the_impact_union_dedupes_discloses_the_horizon_and_orders_each_layer() {
    let repo = TestRepo::new();
    repo.write(support::DOC, support::SOURCE);
    repo.write("other/extra.rs", extra_source());
    let layers = "mod layers {\n    pub fn a_leaf() { connect(); }\n    pub fn z_hub() { connect(); }\n    \
                  pub fn user1() { z_hub(); connect(); }\n    pub fn user2() { z_hub(); }\n    \
                  pub fn user3() { z_hub(); }\n}\n";
    repo.write("src/layers.rs", layers);
    repo.commit_all("add fixture sources plus layered callers");

    let mut index = extended_fixture_index();
    index.documents.push(SourceDocument {
        path: "src/layers.rs".to_string(),
        encoding: PositionEncoding::Utf8,
    });
    let symbol = |segments: Vec<DescriptorSegment>, kind, name: &str| ExtractedSymbol {
        descriptor: Some(Descriptor::new("mycrate", segments)),
        kind,
        class: SymbolClass::InWorkspace,
        occurrences: vec![ExtractedOccurrence {
            document_path: "src/layers.rs".to_string(),
            range: range_of(layers, name, 0),
            role: OccurrenceRole::Definition,
        }],
    };
    index.symbols.push(symbol(
        vec![DescriptorSegment::new("layers", SegmentKind::Module)],
        SymbolKind::Module,
        "layers",
    ));
    for name in ["a_leaf", "z_hub", "user1", "user2", "user3"] {
        index.symbols.push(symbol(
            vec![
                DescriptorSegment::new("layers", SegmentKind::Module),
                DescriptorSegment::new(name, SegmentKind::Method),
            ],
            SymbolKind::Function,
            name,
        ));
    }
    // `connect()` is called from `a_leaf`, `z_hub`, and `user1`; `z_hub()` from the three users
    // (its first occurrence is its own declaration).
    for (terminal, first_reference, count) in [("connect", 0, 3), ("z_hub", 1, 3)] {
        let sym = index
            .symbols
            .iter_mut()
            .find(|s| s.terminal_name() == Some(terminal))
            .unwrap();
        for nth in first_reference..first_reference + count {
            sym.occurrences.push(ExtractedOccurrence {
                document_path: "src/layers.rs".to_string(),
                range: range_of(layers, terminal, nth),
                role: OccurrenceRole::Reference,
            });
        }
    }

    let db = repo.path().join(".c10r/index.db");
    let mut sources = base_sources();
    sources.push(("src/layers.rs".to_string(), layers.to_string()));
    build_from_index(&db, &workspace_id(&repo), repo.path(), &index, &sources).unwrap();

    let edited = edit_line(
        &edit_line(support::SOURCE, 2, "    pub struct Client; // touched"),
        4,
        "        pub fn connect(&self, extra: bool) {}",
    );
    repo.write(support::DOC, &edited);

    let depth_two = run_impact_json(&repo, &db, &["--depth", "2"]);
    let depth_two = report(&depth_two);
    let rows: Vec<(String, u64)> = depth_two["dependents"]["detail"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["symbol"]["name"].as_str().unwrap().to_string(),
                d["distance"].as_u64().unwrap(),
            )
        })
        .collect();
    for (name, distance) in [("open", 1), ("user1", 1), ("user2", 2), ("user3", 2)] {
        let matching: Vec<_> = rows.iter().filter(|(n, _)| n == name).collect();
        assert_eq!(
            matching,
            vec![&(name.to_string(), distance)],
            "{name} appears once, at its shortest distance: {rows:?}"
        );
    }

    let ranked = run_impact_json(&repo, &db, &["--depth", "1"]);
    let ranked = report(&ranked);
    assert_eq!(ranked["dependents"]["disclosure"], "beyond_bound", "{ranked}");
    assert!(
        !ranked["dependents"]["beyond_bound"].as_array().unwrap().is_empty(),
        "the users beyond the depth bound are aggregated: {ranked}"
    );
    let position = |names: &[String], name: &str| names.iter().position(|n| n == name).unwrap();
    let ranked_names = dependent_names(ranked);
    assert!(
        position(&ranked_names, "z_hub") < position(&ranked_names, "a_leaf"),
        "the ranked layer is most-important-first: {ranked_names:?}"
    );

    let unranked = run_impact_json(&repo, &db, &["--depth", "1", "--order", "unranked"]);
    let unranked_names = dependent_names(report(&unranked));
    assert!(
        position(&unranked_names, "a_leaf") < position(&unranked_names, "z_hub"),
        "the unranked layer keeps identity order: {unranked_names:?}"
    );
}

// _(Unresolved calls stay out of every relation)_ — `drain` is called only through an unresolved
// call, so editing it yields no dependent. Editing `fetch`, which has a resolved caller, is the
// control that the fixture's callers are otherwise found.
#[test]
fn an_unresolved_call_is_not_an_impact_dependent() {
    for file in ["index.scip", "ty-scip.scip"] {
        let repo = TestRepo::new();
        let sources = support::unresolved_calls_python_sources();
        for (path, text) in &sources {
            repo.write(path, text);
        }
        repo.commit_all("add unresolved-calls fixture");
        let db = repo.path().join(".c10r/index.db");
        build_from_index(
            &db,
            &workspace_id(&repo),
            repo.path(),
            &support::unresolved_calls_python_index_from(file),
            &sources,
        )
        .unwrap();
        let client = &sources.iter().find(|(path, _)| path == "pkg/client.py").unwrap().1;

        repo.write("pkg/client.py", &edit_line(client, 3, "        return 10"));
        let control = run_impact_json(&repo, &db, &[]);
        assert_eq!(seed_names(report(&control)), vec!["fetch".to_string()], "{file}");
        assert!(
            dependent_names(report(&control)).contains(&"use_annotated".to_string()),
            "{file}: a resolved caller is a dependent: {control}"
        );

        repo.write("pkg/client.py", &edit_line(client, 6, "        return 20"));
        let answer = run_impact_json(&repo, &db, &[]);
        assert_eq!(seed_names(report(&answer)), vec!["drain".to_string()], "{file}");
        assert!(
            dependent_names(report(&answer)).is_empty(),
            "{file}: an unresolved call is not a dependent: {answer}"
        );
    }
}

// _(Impact freshness)_ — a staged rename whose renamed file also carries a further unstaged edit is
// approximate: only the post-change side of the rename is unstaged, and reverting the staged diff
// would discard that edit too. The control, the same rename without the further edit, is exact.
#[test]
fn a_staged_rename_with_unstaged_edits_to_one_side_is_approximate() {
    let (repo, db, _ws) = setup_repo_with_index();
    let renamed = edit_line(support::SOURCE, 4, "        pub fn connect(&self, extra: bool) {}");
    std::fs::remove_file(repo.path().join(support::DOC)).unwrap();
    repo.write("src/net_renamed.rs", &renamed);
    repo.git(&["add", "-A"]);

    let control = run_impact_json(&repo, &db, &["--staged"]);
    assert_eq!(report(&control)["exactness"], "exact", "{control}");

    repo.write(
        "src/net_renamed.rs",
        &edit_line(&renamed, 5, "        pub fn disconnect(&self, extra: bool) {}"),
    );
    let answer = run_impact_json(&repo, &db, &["--staged"]);
    let report = report(&answer);
    assert_eq!(seed_names(report), vec!["connect".to_string()], "{report}");
    assert_eq!(report["exactness"], "approximate", "{report}");
}

// Header and member seeding over the declaration-spans fixtures.

const PYTHON_INDEXES: [&str; 2] = ["index.scip", "ty-scip.scip"];

/// A repository holding the sources of a declaration-spans fixture, committed, with the fixture's
/// committed index built over them.
struct SpansRepo {
    repo: TestRepo,
    db: PathBuf,
    sources: Vec<(String, String)>,
}

impl SpansRepo {
    fn build(index: &ExtractedIndex, sources: Vec<(String, String)>) -> Self {
        let repo = TestRepo::new();
        for (path, text) in &sources {
            repo.write(path, text);
        }
        repo.commit_all("add fixture sources");
        let db = repo.path().join(".c10r/index.db");
        build_from_index(&db, &workspace_id(&repo), repo.path(), index, &sources).unwrap();
        SpansRepo { repo, db, sources }
    }

    fn rust() -> Self {
        Self::build(
            &support::declaration_spans_rust_index(),
            support::declaration_spans_rust_sources(),
        )
    }

    fn python(index_file: &str) -> Self {
        Self::build(
            &support::declaration_spans_python_index_from(index_file),
            support::declaration_spans_python_sources(),
        )
    }

    fn source(&self, path: &str) -> &str {
        &self.sources.iter().find(|(p, _)| p == path).unwrap().1
    }

    /// Replace 1-based `line` of `path` in the working tree.
    fn replace_line(&self, path: &str, line: usize, new_line: &str) {
        self.repo.write(path, &edit_line(self.source(path), line, new_line));
    }

    /// Remove the 1-based lines `first..=last` of `path` from the working tree.
    fn remove_lines(&self, path: &str, first: usize, last: usize) {
        let kept: Vec<&str> = self
            .source(path)
            .lines()
            .enumerate()
            .filter(|(i, _)| !(first..=last).contains(&(i + 1)))
            .map(|(_, line)| line)
            .collect();
        self.repo.write(path, &(kept.join("\n") + "\n"));
    }

    /// Insert whole lines into `path` in the working tree: each `(after, text)` places `text` after the
    /// 1-based line `after` of the committed source (`0` for the top of the file). Every position
    /// counts lines of the committed source, whatever the other insertions add.
    fn insert_after(&self, path: &str, insertions: &[(usize, &str)]) {
        let mut lines: Vec<&str> = self.source(path).lines().collect();
        let mut ordered = insertions.to_vec();
        ordered.sort_by_key(|(after, _)| std::cmp::Reverse(*after));
        for (after, text) in ordered {
            lines.splice(after..after, text.lines());
        }
        self.repo.write(path, &(lines.join("\n") + "\n"));
    }

    fn impact(&self) -> serde_json::Value {
        run_impact_json(&self.repo, &self.db, &[])
    }
}

/// The identity of every seed in a report, without the workspace and package segments, sorted.
fn seed_paths(report: &serde_json::Value) -> Vec<String> {
    let mut paths: Vec<String> = report["seeds"]
        .as_array()
        .expect("a seeds array")
        .iter()
        .map(|s| {
            let id = s["symbol"]["canonical_id"].as_str().unwrap();
            id.splitn(3, "::").nth(2).unwrap_or(id).to_string()
        })
        .collect();
    paths.sort();
    paths
}

/// The distance of the detailed dependent named `name`, if the report has one.
fn dependent_distance(report: &serde_json::Value, name: &str) -> Option<u64> {
    report["dependents"]["detail"]
        .as_array()?
        .iter()
        .find(|d| d["symbol"]["name"] == name)
        .map(|d| d["distance"].as_u64().unwrap())
}

fn paths(expected: &[&str]) -> Vec<String> {
    expected.iter().map(|p| p.to_string()).collect()
}

/// The identity of the function nested inside `SessionInterface::build`, which the two Python
/// indexers scope differently.
fn nested_finish(index_file: &str) -> &'static str {
    match index_file {
        "ty-scip.scip" => "SessionInterface::build::finish",
        _ => "SessionInterface::finish",
    }
}

// _(A signature line edit seeds the function, not its parameters)_ over Python, for each shape a
// header edit takes: a changed default value, a decorated method's `def` line, a nested function's
// `def` line, and one parameter line of a multi-line parameter list.
#[test]
fn a_python_header_edit_seeds_the_function_alone() {
    for file in PYTHON_INDEXES {
        let cases = [
            (
                "a changed default",
                16,
                "    def open(self, request, timeout=5):",
                "SessionInterface::open",
            ),
            (
                "a decorated def line",
                33,
                "    def build(request, extra):",
                "SessionInterface::build",
            ),
            (
                "a nested def line",
                34,
                "        def finish(value, more):",
                nested_finish(file),
            ),
            (
                "a multi-line parameter",
                22,
                "        value=1,",
                "SessionInterface::configure",
            ),
        ];
        for (case, line, edited, seed) in cases {
            let spans = SpansRepo::python(file);
            spans.replace_line("pkg/session.py", line, edited);
            let answer = spans.impact();
            assert_eq!(
                seed_paths(report(&answer)),
                vec![format!("pkg::session::{seed}")],
                "{file}, {case}: {answer}"
            );
        }
    }
}

// _(A one-line Rust type edit seeds the type and its members)_ — a one-line struct and a one-line enum.
#[test]
fn a_one_line_rust_type_edit_seeds_the_type_and_its_members() {
    let cases = [
        (
            29,
            "pub struct P { pub x: u32, pub y: u32, pub z: u32 }",
            ["model::P", "model::P::x", "model::P::y"],
        ),
        (
            45,
            "pub enum Flag { On, Off, Maybe }",
            ["model::Flag", "model::Flag::Off", "model::Flag::On"],
        ),
    ];
    for (line, edited, expected) in cases {
        let spans = SpansRepo::rust();
        spans.replace_line("src/model.rs", line, edited);
        let answer = spans.impact();
        assert_eq!(seed_paths(report(&answer)), paths(&expected), "{answer}");
    }
}

// _(A one-line struct-like variant edit seeds the variant and its field)_ — the enum is not a seed.
#[test]
fn a_one_line_struct_like_variant_edit_seeds_the_variant_and_its_field() {
    let spans = SpansRepo::rust();
    spans.replace_line("src/model.rs", 37, "    Suffix { suffix: Vec<u8> },");
    let answer = spans.impact();
    assert_eq!(
        seed_paths(report(&answer)),
        paths(&["model::Matcher::Suffix", "model::Matcher::Suffix::suffix"]),
        "{answer}"
    );
}

// _(A change to a field of a multi-line struct-like variant seeds the field)_.
#[test]
fn a_field_change_inside_a_multi_line_variant_seeds_the_field_alone() {
    let spans = SpansRepo::rust();
    spans.replace_line("src/model.rs", 41, "        flags: u16,");
    let answer = spans.impact();
    assert_eq!(
        seed_paths(report(&answer)),
        paths(&["model::Matcher::Detailed::flags"]),
        "{answer}"
    );
}

// _(A deleted type seeds the type and its members)_ — a struct with fields on their own lines and a
// trait.
#[test]
fn a_deleted_rust_type_seeds_the_type_and_its_members() {
    let cases = [
        (
            16,
            27,
            paths(&[
                "model::Settings",
                "model::Settings::basename",
                "model::Settings::depth",
                "model::Settings::hidden",
                "model::Settings::items",
                "model::Settings::lookup",
            ]),
        ),
        (47, 49, paths(&["model::Describe", "model::Describe::describe"])),
    ];
    for (first, last, expected) in cases {
        let spans = SpansRepo::rust();
        spans.remove_lines("src/model.rs", first, last);
        let answer = spans.impact();
        assert_eq!(seed_paths(report(&answer)), expected, "{answer}");
    }
}

// _(A deleted type seeds the type and its members)_ over Python — a class with class-level variables
// and methods that take parameters seeds the class, its variables, its methods and the nested
// function, and no parameter.
#[test]
fn a_deleted_python_class_seeds_the_class_and_its_members_but_no_parameter() {
    for file in PYTHON_INDEXES {
        let spans = SpansRepo::python(file);
        spans.remove_lines("pkg/session.py", 4, 37);
        let answer = spans.impact();
        let mut expected: Vec<String> = [
            "SessionInterface",
            "SessionInterface::__init__",
            "SessionInterface::argv",
            "SessionInterface::build",
            "SessionInterface::configure",
            nested_finish(file),
            "SessionInterface::headers",
            "SessionInterface::label",
            "SessionInterface::null_session_class",
            "SessionInterface::open",
            "SessionInterface::request_class",
            "SessionInterface::retries",
        ]
        .iter()
        .map(|p| format!("pkg::session::{p}"))
        .collect();
        expected.sort();
        assert_eq!(seed_paths(report(&answer)), expected, "{file}: {answer}");
    }
}

// _(A declaration that is the only content of its file is a seed)_ — a Rust file holding only an
// attributed struct: an edit to its attribute or its header seeds the struct, and an edit inside its
// body seeds the field; the file's module is never a seed, and the user in another file is a
// distance-one dependent.
#[test]
fn the_only_declaration_of_a_rust_file_is_a_seed() {
    let cases = [
        ("an attribute edit", 1, "#[derive(Debug, Clone)]", "sole::Sole", "make"),
        ("a header edit", 2, "pub struct Sole<T = u8> {", "sole::Sole", "make"),
        ("a body edit", 3, "    pub value: u16,", "sole::Sole::value", "make"),
    ];
    for (case, line, edited, seed, user) in cases {
        let spans = SpansRepo::rust();
        spans.replace_line("src/sole.rs", line, edited);
        let answer = spans.impact();
        let report = report(&answer);
        assert_eq!(seed_paths(report), paths(&[seed]), "{case}: {answer}");
        assert_eq!(dependent_distance(report, user), Some(1), "{case}: {answer}");
    }
}

// _(A declaration that is the only content of its file is a seed)_ — a Python file holding only a
// function, for a header edit and for a body edit.
#[test]
fn the_only_declaration_of_a_python_file_is_a_seed() {
    let cases = [
        ("a header edit", 1, "def sole(value, extra):"),
        ("a body edit", 2, "    return value + 1"),
    ];
    for file in PYTHON_INDEXES {
        for (case, line, edited) in cases {
            let spans = SpansRepo::python(file);
            spans.replace_line("pkg/sole.py", line, edited);
            let answer = spans.impact();
            let report = report(&answer);
            assert_eq!(
                seed_paths(report),
                paths(&["pkg::sole::sole"]),
                "{file}, {case}: {answer}"
            );
            assert_eq!(
                dependent_distance(report, "use_sole"),
                Some(1),
                "{file}, {case}: {answer}"
            );
        }
    }
}

// _(A change to a Rust field's type seeds the field)_ — a type spanning two lines, changed on the
// second; the struct is not a seed.
#[test]
fn a_change_to_a_rust_fields_type_seeds_the_field_not_the_struct() {
    let spans = SpansRepo::rust();
    spans.replace_line("src/model.rs", 24, "        &'static str,");
    let answer = spans.impact();
    assert_eq!(
        seed_paths(report(&answer)),
        paths(&["model::Settings::lookup"]),
        "{answer}"
    );
}

// _(A change to a Rust field's type seeds the field)_ — the field carries an attribute on the line
// above; a change on the field's own line is outside the attribute, so the struct is not a seed.
#[test]
fn a_change_below_a_fields_attribute_seeds_the_field_not_the_struct() {
    let spans = SpansRepo::rust();
    let line = support::line_number(spans.source("src/model.rs"), "pub depth: usize,") as usize;
    spans.replace_line("src/model.rs", line, "    pub depth: u64,");
    let answer = spans.impact();
    assert_eq!(
        seed_paths(report(&answer)),
        paths(&["model::Settings::depth"]),
        "{answer}"
    );
}

// _(A change inside a Rust field's attribute also seeds its struct)_.
#[test]
fn a_change_inside_a_fields_attribute_also_seeds_its_struct() {
    let spans = SpansRepo::rust();
    spans.replace_line("src/model.rs", 21, "    #[allow(unused)]");
    let answer = spans.impact();
    assert_eq!(
        seed_paths(report(&answer)),
        paths(&["model::Settings", "model::Settings::depth"]),
        "{answer}"
    );
}

// _(A change inside an attribute of a variant's field seeds up to the enum)_.
#[test]
fn a_change_inside_a_variant_fields_attribute_seeds_the_field_the_variant_and_the_enum() {
    let spans = SpansRepo::rust();
    spans.replace_line("src/model.rs", 39, "        #[allow(unused)]");
    let answer = spans.impact();
    assert_eq!(
        seed_paths(report(&answer)),
        paths(&[
            "model::Matcher",
            "model::Matcher::Detailed",
            "model::Matcher::Detailed::pattern",
        ]),
        "{answer}"
    );
}

// _(A change to a class-level variable's value also seeds its class)_ — a value spanning several
// lines, changed after its first.
#[test]
fn a_change_to_a_class_level_variable_also_seeds_its_class() {
    for file in PYTHON_INDEXES {
        let spans = SpansRepo::python(file);
        spans.replace_line("pkg/defaults.py", 6, "        \"/status\",");
        let answer = spans.impact();
        assert_eq!(
            seed_paths(report(&answer)),
            paths(&["pkg::defaults::Defaults", "pkg::defaults::Defaults::paths"]),
            "{file}: {answer}"
        );
    }
}

// _(A change to a module-level variable seeds the variable only)_.
#[test]
fn a_change_to_a_module_level_variable_seeds_the_variable_only() {
    for file in PYTHON_INDEXES {
        let spans = SpansRepo::python(file);
        spans.replace_line("pkg/config.py", 7, "    \"read\": 3,");
        let answer = spans.impact();
        assert_eq!(
            seed_paths(report(&answer)),
            paths(&["pkg::config::LIMITS"]),
            "{file}: {answer}"
        );
    }
}

// Insertion seeding over the declaration-spans fixtures: an inserted line is resolved from the file's
// post-change content.

/// An insertion case: the file, the insertions `(after line, text)` into it, and the seeds expected.
type InsertionCase = (&'static str, &'static [(usize, &'static str)], &'static [&'static str]);

/// Assert that `answer` seeds exactly `expected` (compared without workspace and package segments).
fn assert_seeds(answer: &serde_json::Value, expected: &[&str], context: &str) {
    assert_eq!(seed_paths(report(answer)), paths(expected), "{context}: {answer}");
}

/// Assert that `answer` is the typed-empty answer: nothing seeded and nothing unmappable.
fn assert_typed_empty(answer: &serde_json::Value, context: &str) {
    let report = report(answer);
    assert_eq!(
        report["seed_outcome"], "no_indexed_symbol_touched",
        "{context}: {answer}"
    );
    assert!(seed_names(report).is_empty(), "{context}: {answer}");
    assert!(report["unmappable"].is_null(), "{context}: {answer}");
}

/// Run every Python insertion case under each Python indexer.
fn check_python_insertions(cases: &[InsertionCase]) {
    for file in PYTHON_INDEXES {
        for (path, insertions, expected) in cases {
            let spans = SpansRepo::python(file);
            spans.insert_after(path, insertions);
            assert_seeds(&spans.impact(), expected, &format!("{file}, {path}"));
        }
    }
}

/// Run every Rust insertion case.
fn check_rust_insertions(cases: &[InsertionCase]) {
    for (path, insertions, expected) in cases {
        let spans = SpansRepo::rust();
        spans.insert_after(path, insertions);
        assert_seeds(&spans.impact(), expected, path);
    }
}

// _(An insertion as the first line of a body seeds its declaration)_ — a Python method and a Rust
// `impl` method.
#[test]
fn an_insertion_as_the_first_line_of_a_body_seeds_its_declaration() {
    check_python_insertions(&[(
        "pkg/session.py",
        &[(16, "        timeout = 5\n")],
        &["pkg::session::SessionInterface::open"],
    )]);
    check_rust_insertions(&[(
        "src/model.rs",
        &[(70, "        let _ = 1;\n")],
        &["model::impl::Settings<'a>::size"],
    )]);
}

// A line inserted inside a multi-line macro invocation seeds the function the invocation generates,
// which the syntax tree cannot see and the indexer supplies a span for.
#[test]
fn an_insertion_inside_a_macro_invocation_seeds_the_generated_function() {
    check_rust_insertions(&[("src/macros.rs", &[(16, "    // note\n")], &["macros::third_check"])]);
}

// A blank line inserted inside a body has no content to locate by, so its position decides: it seeds
// the declaration that contains that position.
#[test]
fn a_blank_line_inserted_inside_a_body_seeds_its_declaration() {
    check_python_insertions(&[(
        "pkg/session.py",
        &[(16, "\n")],
        &["pkg::session::SessionInterface::open"],
    )]);
    check_rust_insertions(&[("src/model.rs", &[(70, "\n")], &["model::impl::Settings<'a>::size"])]);
}

// _(An attribute line added to a Rust field seeds what an edited attribute seeds)_ — a struct field
// and a field of a struct-like variant.
#[test]
fn an_attribute_line_added_to_a_rust_field_seeds_what_an_edited_attribute_seeds() {
    check_rust_insertions(&[
        (
            "src/model.rs",
            &[(21, "    #[allow(unused)]\n")],
            &["model::Settings", "model::Settings::depth"],
        ),
        (
            "src/model.rs",
            &[(39, "        #[allow(unused)]\n")],
            &[
                "model::Matcher",
                "model::Matcher::Detailed",
                "model::Matcher::Detailed::pattern",
            ],
        ),
    ]);
}

// _(A line added inside a declaration's header seeds that declaration)_ — an added decorator and an
// added parameter line on Python methods, an added attribute and an added parameter line on Rust
// `impl` methods.
#[test]
fn a_line_added_inside_a_declarations_header_seeds_that_declaration() {
    check_python_insertions(&[
        (
            "pkg/session.py",
            &[(28, "    @classmethod\n")],
            &["pkg::session::SessionInterface::label"],
        ),
        (
            "pkg/session.py",
            &[(22, "        extra=0,\n")],
            &["pkg::session::SessionInterface::configure"],
        ),
    ]);
    check_rust_insertions(&[
        (
            "src/model.rs",
            &[(52, "    #[inline]\n")],
            &["model::impl::Settings<'_>::Describe::describe"],
        ),
        (
            "src/model.rs",
            &[(76, "        more: u8,\n")],
            &["model::impl::Settings<'a>::combine"],
        ),
    ]);
}

// _(An insertion after a top-level declaration seeds nothing)_ — a new function directly after an
// existing function's last line.
#[test]
fn an_insertion_after_a_top_level_declaration_seeds_nothing() {
    for file in PYTHON_INDEXES {
        let spans = SpansRepo::python(file);
        spans.insert_after("pkg/handlers.py", &[(13, "def added():\n    return 2\n")]);
        assert_typed_empty(&spans.impact(), file);
    }
    let spans = SpansRepo::rust();
    spans.insert_after("src/model.rs", &[(95, "pub fn added() -> bool {\n    true\n}\n")]);
    assert_typed_empty(&spans.impact(), "rust");
}

// _(A statement appended to a body seeds its declaration)_ — a Python method followed by another
// method, and a Rust function whose last body line follows a nested function.
#[test]
fn a_statement_appended_to_a_body_seeds_its_declaration() {
    check_python_insertions(&[(
        "pkg/session.py",
        &[(17, "        timeout = 1\n")],
        &["pkg::session::SessionInterface::open"],
    )]);
    check_rust_insertions(&[("src/model.rs", &[(88, "    let _ = 1;\n")], &["model::measure"])]);
}

// _(A new member seeds its container)_ — a class-level variable, a field, and a variant.
#[test]
fn a_new_member_seeds_its_container() {
    check_python_insertions(&[(
        "pkg/defaults.py",
        &[(3, "    scheme = \"http\"\n")],
        &["pkg::defaults::Defaults"],
    )]);
    check_rust_insertions(&[
        ("src/model.rs", &[(20, "    pub extra: bool,\n")], &["model::Settings"]),
        ("src/model.rs", &[(36, "    Prefix(String),\n")], &["model::Matcher"]),
    ]);
}

// _(A decorator or attribute added above an existing one seeds its declaration)_ — methods, top-level
// functions, a field (which also seeds its struct), and the first line of a file.
#[test]
fn a_decorator_or_attribute_added_above_an_existing_one_seeds_its_declaration() {
    check_python_insertions(&[
        (
            "pkg/session.py",
            &[(27, "    @classmethod\n")],
            &["pkg::session::SessionInterface::label"],
        ),
        (
            "pkg/session.py",
            &[(31, "    @classmethod\n")],
            &["pkg::session::SessionInterface::build"],
        ),
        ("pkg/handlers.py", &[(19, "@traced\n")], &["pkg::handlers::run"]),
        ("pkg/lead.py", &[(0, "@property\n")], &["pkg::lead::lead"]),
    ]);
    check_rust_insertions(&[
        (
            "src/model.rs",
            &[(68, "    #[must_use]\n")],
            &["model::impl::Settings<'a>::size"],
        ),
        ("src/model.rs", &[(83, "#[must_use]\n")], &["model::measure"]),
        (
            "src/model.rs",
            &[(20, "    #[allow(unused)]\n")],
            &["model::Settings", "model::Settings::depth"],
        ),
        ("src/sole.rs", &[(0, "#[allow(unused)]\n")], &["sole::Sole"]),
    ]);
}

// _(An import added above the first declaration seeds nothing)_ — a Python file whose first line is a
// decorated function and a Rust file whose first line is a struct.
#[test]
fn an_import_added_above_the_first_declaration_seeds_nothing() {
    for file in PYTHON_INDEXES {
        let spans = SpansRepo::python(file);
        spans.insert_after("pkg/lead.py", &[(0, "import sys\n")]);
        assert_typed_empty(&spans.impact(), file);
    }
    let spans = SpansRepo::rust();
    spans.insert_after("src/bare.rs", &[(0, "use std::fmt;\n")]);
    assert_typed_empty(&spans.impact(), "rust");
}

// _(An insertion is resolved in every seed mode)_ — a decorator or attribute above an existing one
// plus a second insertion earlier in the same file, presented as a working-tree change, a staged
// change, and a revision range.
#[test]
fn an_insertion_is_resolved_in_every_seed_mode() {
    let check = |spans: SpansRepo, path: &str, insertions: &[(usize, &str)], expected: &[&str], context: &str| {
        spans.insert_after(path, insertions);
        assert_seeds(&spans.impact(), expected, &format!("{context}, working tree"));
        spans.repo.git(&["add", path]);
        assert_seeds(
            &run_impact_json(&spans.repo, &spans.db, &["--staged"]),
            expected,
            &format!("{context}, staged"),
        );
        spans.repo.commit_all("insert lines");
        assert_seeds(
            &run_impact_json(&spans.repo, &spans.db, &["HEAD~1..HEAD"]),
            expected,
            &format!("{context}, range"),
        );
    };
    for file in PYTHON_INDEXES {
        check(
            SpansRepo::python(file),
            "pkg/session.py",
            &[(16, "        timeout = 5\n"), (27, "    @classmethod\n")],
            &[
                "pkg::session::SessionInterface::label",
                "pkg::session::SessionInterface::open",
            ],
            file,
        );
    }
    check(
        SpansRepo::rust(),
        "src/model.rs",
        &[(70, "        let _ = 1;\n"), (83, "#[must_use]\n")],
        &["model::impl::Settings<'a>::size", "model::measure"],
        "rust",
    );
}

// _(An insertion that does not parse after the change is unmappable)_ — the inserted region is
// disclosed and no declaration is seeded from it.
#[test]
fn an_insertion_that_does_not_parse_after_the_change_is_unmappable() {
    let assert_unmappable = |answer: &serde_json::Value, path: &str, context: &str| {
        let report = report(answer);
        assert_eq!(report["seed_outcome"], "none_resolvable", "{context}: {answer}");
        assert!(seed_names(report).is_empty(), "{context}: {answer}");
        let regions = report["unmappable"].as_array().expect("an unmappable list");
        assert_eq!(regions.len(), 1, "{context}: {answer}");
        assert_eq!(regions[0]["document_path"], path, "{context}: {answer}");
    };
    for file in PYTHON_INDEXES {
        let spans = SpansRepo::python(file);
        spans.insert_after("pkg/session.py", &[(16, "        = = 1\n")]);
        assert_unmappable(&spans.impact(), "pkg/session.py", file);
    }
    let spans = SpansRepo::rust();
    spans.insert_after("src/model.rs", &[(70, "        let = ;\n")]);
    assert_unmappable(&spans.impact(), "src/model.rs", "rust");
}

// An error that begins on the line right after an insertion, outside the inserted lines, does not
// make the insertion unmappable; an incomplete statement inside the inserted lines still does. The
// Rust insertion closes `check` early, so its own closing brace at column 0 is stray. No fixture
// Python function is followed directly by a column-0 line, so the Python insertion closes the
// `LIMITS` dict early.
#[test]
fn an_error_on_the_line_after_an_insertion_leaves_the_insertion_mappable() {
    check_rust_insertions(&[("src/model.rs", &[(94, "    }\n")], &["model::check"])]);
    check_python_insertions(&[(
        "pkg/config.py",
        &[(7, "    \"write\": 3,\n}\n")],
        &["pkg::config::LIMITS"],
    )]);

    let assert_none_resolvable = |answer: &serde_json::Value, context: &str| {
        let report = report(answer);
        assert_eq!(report["seed_outcome"], "none_resolvable", "{context}: {answer}");
        assert!(report["unmappable"].is_array(), "{context}: {answer}");
    };
    for file in PYTHON_INDEXES {
        let spans = SpansRepo::python(file);
        spans.insert_after("pkg/session.py", &[(16, "        x = (\n")]);
        assert_none_resolvable(&spans.impact(), file);
    }
    let spans = SpansRepo::rust();
    spans.insert_after("src/model.rs", &[(70, "        let x = 1\n")]);
    assert_none_resolvable(&spans.impact(), "rust");
}
