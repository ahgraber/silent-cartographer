//! Process-level tests for the embedded agent skill: its content, `c10r skill`, and
//! `c10r skill install`, through the built binary.
//!
//! Each install test runs in its own scratch directory with `HOME` pointed at another scratch
//! directory, so nothing is ever written to the developer's own `.agents` or `.claude` folders.

use std::fs;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use silent_cartographer::skill::SKILL_FILES;

const SKILL_FOLDER: &str = ".agents/skills/c10r";
const LINK_PATH: &str = ".claude/skills/c10r";

fn embedded(relative: &str) -> &'static str {
    SKILL_FILES.iter().find(|(path, _)| *path == relative).unwrap().1
}

fn c10r(dir: &Path, home: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_c10r"));
    cmd.args(args).current_dir(dir).env("HOME", home).stdin(Stdio::null());
    cmd
}

fn run(dir: &Path, home: &Path, args: &[&str]) -> Output {
    c10r(dir, home, args).output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A scratch directory (canonicalized, so paths match what the binary reports) and a home directory.
struct Scratch {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let root = base.join("work");
        let home = base.join("home");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&home).unwrap();
        Scratch { _tmp: tmp, root, home }
    }

    fn git_repo() -> Self {
        let scratch = Self::new();
        let status = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&scratch.root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(status.success());
        scratch
    }

    fn run(&self, args: &[&str]) -> Output {
        run(&self.root, &self.home, args)
    }
}

/// The content of `path` as a comparable string: absent, a file's bytes, a link's target, or a
/// folder's entries recursively.
fn snapshot(path: &Path) -> String {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return "absent".to_string();
    };
    if meta.file_type().is_symlink() {
        return format!("link:{}", fs::read_link(path).unwrap().display());
    }
    if meta.is_dir() {
        let mut entries: Vec<String> = fs::read_dir(path)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                format!("{}={}", e.file_name().to_string_lossy(), snapshot(&e.path()))
            })
            .collect();
        entries.sort();
        return format!("dir[{}]", entries.join(";"));
    }
    format!("file:{}", String::from_utf8_lossy(&fs::read(path).unwrap()))
}

fn assert_skill_installed(root: &Path) {
    for (relative, content) in SKILL_FILES {
        assert_eq!(
            fs::read_to_string(root.join(SKILL_FOLDER).join(relative)).unwrap(),
            *content,
            "{relative}"
        );
    }
}

fn assert_claude_link(root: &Path) {
    let link = root.join(LINK_PATH);
    assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("../../.agents/skills/c10r"));
    assert_eq!(
        fs::canonicalize(&link).unwrap(),
        fs::canonicalize(root.join(SKILL_FOLDER)).unwrap()
    );
}

fn frontmatter_value(skill: &str, key: &str) -> Option<String> {
    let body = skill.strip_prefix("---\n")?;
    let (frontmatter, _) = body.split_once("\n---")?;
    frontmatter
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{key}:")))
        .map(|v| v.trim().to_string())
}

#[test]
fn skill_frontmatter_has_name_and_description() {
    let skill = embedded("SKILL.md");
    for key in ["name", "description"] {
        let value = frontmatter_value(skill, key).unwrap_or_default();
        assert!(!value.is_empty(), "frontmatter `{key}` is missing or empty");
    }
}

/// Every `c10r <command>` the text names: in an inline code span, or as the start of a line inside a
/// fenced block.
fn named_commands(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        let spans: Vec<&str> = if in_fence {
            vec![line.trim()]
        } else {
            line.split('`').skip(1).step_by(2).collect()
        };
        for span in spans {
            if let Some(rest) = span.strip_prefix("c10r ")
                && let Some(word) = rest.split_whitespace().next()
                && !word.starts_with(['-', '<'])
            {
                found.push(word.to_string());
            }
        }
    }
    found
}

#[test]
fn skill_names_only_surface_commands() {
    let scratch = Scratch::new();
    let output = scratch.run(&["manifest"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let manifest: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let surface: Vec<&str> = manifest["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();

    let mut checked = 0;
    for (path, content) in SKILL_FILES {
        for command in named_commands(content) {
            assert!(surface.contains(&command.as_str()), "{path} names `c10r {command}`");
            checked += 1;
        }
    }
    assert!(checked > 0, "the skill names no commands");
}

#[test]
fn skill_environment_order_matches_rule() {
    let text = embedded("references/environments.md");
    let python = text.split("\n## Python").nth(1).expect("a Python section");
    let python = python.split("\n## ").next().unwrap();

    // The resolver's order: the indexer's project declaration, `--environment`, a `.venv` or `venv`
    // directory, the environment the existing index was built against, the activated environment.
    let markers = [
        "pyrightconfig.json",
        "--environment",
        ".venv",
        "existing index",
        "$VIRTUAL_ENV",
    ];
    let items: Vec<&str> = python
        .lines()
        .filter(|l| l.split_once(". ").is_some_and(|(n, _)| n.parse::<u32>().is_ok()))
        .collect();
    assert_eq!(items.len(), markers.len(), "{items:?}");
    for (item, marker) in items.iter().zip(markers) {
        assert!(item.contains(marker), "`{item}` should name {marker}");
    }
    assert!(python.contains("c10r build"), "names the build answer");
    assert!(python.contains("c10r status"), "names the status report");
    assert!(
        python.contains("is the last source"),
        "states that the activated environment is last"
    );
    assert!(
        python.contains("Pass `--environment <path>` only when"),
        "states when `--environment` is needed"
    );
    assert!(
        python.contains("`stale_environment`"),
        "explains the changed-environment staleness reason"
    );
}

#[test]
fn skill_maps_each_question_to_its_command() {
    let skill = embedded("SKILL.md");
    assert!(
        skill.contains("## When to use c10r instead of text search"),
        "states when to prefer c10r"
    );
    let rows: Vec<&str> = skill.lines().filter(|l| l.starts_with("| ")).collect();
    let questions = [
        ("defined", "`c10r get"),
        ("used", "--relation references"),
        ("depends on this symbol", "--relation dependents"),
        ("Git diff", "`c10r impact"),
        ("structured", "--relation contains"),
        ("described thing", "`c10r search"),
    ];
    for (question, command) in questions {
        let row = rows
            .iter()
            .find(|r| r.split('|').nth(1).is_some_and(|q| q.contains(question)))
            .unwrap_or_else(|| panic!("no row asks about `{question}`"));
        assert!(row.contains(command), "`{question}` should map to {command}: {row}");
    }
}

#[test]
fn skill_prints_without_index() {
    let scratch = Scratch::new();
    let output = scratch.run(&["skill"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(output.stdout, embedded("SKILL.md").as_bytes());
}

#[test]
fn skill_rejects_explicit_json() {
    let scratch = Scratch::new();
    let output = scratch.run(&["skill", "--json"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(output.stdout.is_empty());
}

#[test]
fn skill_install_at_repository_root() {
    let scratch = Scratch::git_repo();
    let sub = scratch.root.join("a/b");
    fs::create_dir_all(&sub).unwrap();
    let output = run(&sub, &scratch.home, &["skill", "install", "--no-claude"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_skill_installed(&scratch.root);
    assert!(!sub.join(".agents").exists());
    assert!(!scratch.root.join(".claude").exists());
    let folder = scratch.root.join(SKILL_FOLDER).display().to_string();
    assert!(
        stdout(&output).contains(&format!("created {folder}\n")),
        "{}",
        stdout(&output)
    );
}

#[test]
fn skill_install_outside_repository() {
    let scratch = Scratch::new();
    let output = scratch.run(&["skill", "install", "--no-claude"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_skill_installed(&scratch.root);
}

#[test]
fn skill_install_creates_claude_link() {
    let scratch = Scratch::git_repo();
    let output = scratch.run(&["skill", "install", "--claude"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_skill_installed(&scratch.root);
    assert_claude_link(&scratch.root);
    let text = stdout(&output);
    for path in [SKILL_FOLDER, LINK_PATH] {
        let full = scratch.root.join(path).display().to_string();
        assert!(text.contains(&format!("created {full}")), "{text}");
    }
}

/// A pseudo-terminal pair as `(master, slave)`.
fn open_pty() -> (OwnedFd, OwnedFd) {
    let (mut master, mut slave) = (0, 0);
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut::<u8>() as _,
            std::ptr::null_mut::<u8>() as _,
        )
    };
    assert_eq!(rc, 0, "openpty: {}", std::io::Error::last_os_error());
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

#[test]
fn skill_install_asks_at_terminal() {
    use std::io::Write;
    let scratch = Scratch::git_repo();
    let (master, slave) = open_pty();
    let mut master = fs::File::from(master);
    master.write_all(b"yes\n").unwrap();
    let mut cmd = c10r(&scratch.root, &scratch.home, &["skill", "install"]);
    cmd.stdin(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave))
        .stdout(Stdio::piped());
    let output = cmd.spawn().unwrap().wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_skill_installed(&scratch.root);
    assert_claude_link(&scratch.root);
}

#[test]
fn skill_install_headless_makes_no_link() {
    let scratch = Scratch::git_repo();
    let output = scratch.run(&["skill", "install"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_skill_installed(&scratch.root);
    assert!(fs::symlink_metadata(scratch.root.join(LINK_PATH)).is_err());
    assert!(!stderr(&output).contains("Link the skill"), "{}", stderr(&output));
    assert!(stdout(&output).contains("--claude"), "{}", stdout(&output));
}

/// The state of each reported path from `--json` output, keyed by path.
fn json_states(output: &Output) -> Vec<(String, String)> {
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    report["paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["path"].as_str().unwrap().to_string(),
                p["state"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[test]
fn skill_install_rerun_is_unchanged() {
    let scratch = Scratch::git_repo();
    let first = scratch.run(&["skill", "install", "--claude"]);
    assert!(first.status.success(), "{}", stderr(&first));
    let before = snapshot(&scratch.root.join(".agents")) + &snapshot(&scratch.root.join(".claude"));

    let second = scratch.run(&["skill", "install", "--claude"]);
    assert!(second.status.success(), "{}", stderr(&second));
    let after = snapshot(&scratch.root.join(".agents")) + &snapshot(&scratch.root.join(".claude"));
    assert_eq!(before, after);

    let states = json_states(&scratch.run(&["skill", "install", "--claude", "--json"]));
    assert_eq!(states.len(), 2 + SKILL_FILES.len());
    assert!(states.iter().all(|(_, state)| state == "unchanged"), "{states:?}");
    let text = stdout(&second);
    assert!(!text.contains("created") && !text.contains("updated"), "{text}");
}

#[test]
fn skill_install_replaces_edited_file() {
    let scratch = Scratch::git_repo();
    assert!(scratch.run(&["skill", "install", "--no-claude"]).status.success());
    let file = scratch.root.join(SKILL_FOLDER).join("SKILL.md");
    fs::write(&file, "edited").unwrap();
    let output = scratch.run(&["skill", "install", "--no-claude"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_skill_installed(&scratch.root);
    assert!(
        stdout(&output).contains(&format!("updated {}", file.display())),
        "{}",
        stdout(&output)
    );
}

#[test]
fn skill_install_leaves_other_skills() {
    let scratch = Scratch::git_repo();
    for parent in [".agents/skills/other", ".claude/skills/other"] {
        let dir = scratch.root.join(parent);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), format!("other skill in {parent}")).unwrap();
    }
    let before = (
        snapshot(&scratch.root.join(".agents/skills/other")),
        snapshot(&scratch.root.join(".claude/skills/other")),
    );
    let output = scratch.run(&["skill", "install", "--claude"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        before,
        (
            snapshot(&scratch.root.join(".agents/skills/other")),
            snapshot(&scratch.root.join(".claude/skills/other")),
        )
    );
}

#[test]
fn skill_install_global_writes_home() {
    let scratch = Scratch::git_repo();
    let output = scratch.run(&["skill", "install", "--global", "--claude"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_skill_installed(&scratch.home);
    assert_claude_link(&scratch.home);
    assert!(
        fs::read_dir(&scratch.root)
            .unwrap()
            .all(|e| e.unwrap().file_name() == ".git"),
        "nothing is written in the repository"
    );
}

#[test]
fn skill_install_refuses_claude_folder() {
    let scratch = Scratch::git_repo();
    let claude = scratch.root.join(LINK_PATH);
    fs::create_dir_all(&claude).unwrap();
    fs::write(claude.join("SKILL.md"), "not ours").unwrap();
    let before = snapshot(&claude);

    let output = scratch.run(&["skill", "install", "--claude"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(snapshot(&claude), before);
    assert_skill_installed(&scratch.root);
    let error = stderr(&output);
    assert!(error.contains(&claude.display().to_string()), "{error}");
    assert!(error.contains("a folder"), "{error}");
    assert!(error.contains("would be hidden"), "{error}");
    assert!(error.contains("Remove") && error.contains("again"), "{error}");
}

#[test]
fn skill_install_refuses_agents_link() {
    let scratch = Scratch::git_repo();
    let target = scratch.root.join("elsewhere");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("SKILL.md"), "not ours").unwrap();
    let agents = scratch.root.join(SKILL_FOLDER);
    fs::create_dir_all(agents.parent().unwrap()).unwrap();
    symlink(&target, &agents).unwrap();
    let before = (snapshot(&agents), snapshot(&target));

    let output = scratch.run(&["skill", "install", "--claude"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!((snapshot(&agents), snapshot(&target)), before);
    let error = stderr(&output);
    assert!(error.contains(&agents.display().to_string()), "{error}");
    assert!(error.contains("a link to"), "{error}");
    assert!(error.contains("would be hidden"), "{error}");
    assert!(error.contains("Remove") && error.contains("again"), "{error}");
}

#[test]
fn skill_install_unwritable_path() {
    let scratch = Scratch::git_repo();
    fs::write(scratch.root.join(".agents"), "a file").unwrap();
    let output = scratch.run(&["skill", "install", "--claude"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let error = stderr(&output);
    assert!(
        error.contains(&scratch.root.join(".agents").display().to_string()),
        "{error}"
    );
    assert!(error.contains("No path was written"), "{error}");
    assert_eq!(snapshot(&scratch.root.join(".agents")), "file:a file");
}

#[test]
fn skill_install_unwritable_link_names_the_written_skill() {
    let scratch = Scratch::git_repo();
    fs::write(scratch.root.join(".claude"), "a file").unwrap();
    let output = scratch.run(&["skill", "install", "--claude"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_skill_installed(&scratch.root);
    assert_eq!(snapshot(&scratch.root.join(".claude")), "file:a file");
    let error = stderr(&output);
    assert!(
        error.contains(&scratch.root.join(LINK_PATH).display().to_string()),
        "{error}"
    );
    let written = error
        .split_once("Written before the failure:")
        .map(|(_, w)| w)
        .unwrap_or_default();
    for (relative, _) in SKILL_FILES {
        let path = scratch.root.join(SKILL_FOLDER).join(relative);
        assert!(written.contains(&path.display().to_string()), "{error}");
    }
}

/// The six starting states of a path the install may meet.
#[derive(Debug, Clone, Copy)]
enum Start {
    Absent,
    MatchingFolder,
    FolderWithOtherText,
    File,
    LinkToSkillFolder,
    LinkElsewhere,
}

const STARTS: [Start; 6] = [
    Start::Absent,
    Start::MatchingFolder,
    Start::FolderWithOtherText,
    Start::File,
    Start::LinkToSkillFolder,
    Start::LinkElsewhere,
];

/// Put `path` into `start`; `link_to_skill` is what a link that resolves to the skill folder points
/// at, and `elsewhere` is a folder that is not the skill folder.
fn arrange(path: &Path, start: Start, link_to_skill: &Path, elsewhere: &Path) {
    if matches!(start, Start::Absent) {
        return;
    }
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    match start {
        Start::Absent => {}
        Start::MatchingFolder | Start::FolderWithOtherText => {
            for (relative, content) in SKILL_FILES {
                let file = path.join(relative);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, content).unwrap();
            }
            if matches!(start, Start::FolderWithOtherText) {
                fs::write(path.join("SKILL.md"), "other text").unwrap();
            }
        }
        Start::File => fs::write(path, "a file").unwrap(),
        Start::LinkToSkillFolder => symlink(link_to_skill, path).unwrap(),
        Start::LinkElsewhere => symlink(elsewhere, path).unwrap(),
    }
}

#[test]
fn skill_install_states() {
    let flags: [&[&str]; 3] = [&["--claude"], &["--no-claude"], &[]];
    for agents_start in STARTS {
        for claude_start in STARTS {
            for flag in flags {
                let scratch = Scratch::new();
                let root = &scratch.root;
                let elsewhere = root.join("elsewhere");
                let real_skill = root.join("real-skill");
                fs::create_dir_all(&elsewhere).unwrap();
                fs::create_dir_all(&real_skill).unwrap();
                let agents = root.join(SKILL_FOLDER);
                let claude = root.join(LINK_PATH);
                arrange(&agents, agents_start, &real_skill, &elsewhere);
                arrange(
                    &claude,
                    claude_start,
                    Path::new("../../.agents/skills/c10r"),
                    &elsewhere,
                );

                let label = format!("agents={agents_start:?} claude={claude_start:?} flags={flag:?}");
                let links = flag == ["--claude"];
                let agents_ok = matches!(
                    agents_start,
                    Start::Absent | Start::MatchingFolder | Start::FolderWithOtherText
                );
                let claude_ok = matches!(claude_start, Start::Absent | Start::LinkToSkillFolder);
                let should_succeed = agents_ok && (!links || claude_ok);

                let args: Vec<&str> = ["skill", "install", "--json"]
                    .into_iter()
                    .chain(flag.iter().copied())
                    .collect();
                let conflict = if agents_ok { &claude } else { &agents };
                let before = snapshot(conflict);
                let output = scratch.run(&args);
                if should_succeed {
                    assert_eq!(output.status.code(), Some(0), "{label}: {}", stderr(&output));
                    assert_skill_installed(root);
                    if links {
                        assert_claude_link(root);
                    }
                    let second = scratch.run(&args);
                    assert_eq!(second.status.code(), Some(0), "{label}: {}", stderr(&second));
                    let states = json_states(&second);
                    assert!(states.iter().all(|(_, s)| s == "unchanged"), "{label}: {states:?}");
                } else {
                    assert_eq!(output.status.code(), Some(1), "{label}: {}", stderr(&output));
                    assert!(stderr(&output).contains(&conflict.display().to_string()), "{label}");
                    assert_eq!(snapshot(conflict), before, "{label}: the conflicting path changed");
                }
            }
        }
    }
}

#[test]
fn skill_install_headless_hint_keeps_global() {
    let scratch = Scratch::git_repo();
    let output = scratch.run(&["skill", "install", "--global"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("`c10r skill install --claude --global`"),
        "{}",
        stdout(&output)
    );
    let output = scratch.run(&["skill", "install"]);
    assert!(
        stdout(&output).contains("`c10r skill install --claude`"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn skill_install_conflict_retry_keeps_options() {
    let scratch = Scratch::git_repo();
    let claude = scratch.home.join(LINK_PATH);
    fs::create_dir_all(&claude).unwrap();
    let output = scratch.run(&["skill", "install", "--global", "--claude"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("`c10r skill install --claude --global`"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn skill_install_unwritable_retry_keeps_options() {
    let scratch = Scratch::git_repo();
    fs::write(scratch.root.join(".agents"), "a file").unwrap();
    let output = scratch.run(&["skill", "install", "--no-claude"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("`c10r skill install --no-claude`"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn skill_install_removes_link_that_resolves_elsewhere() {
    let scratch = Scratch::git_repo();
    let elsewhere = scratch.root.join("far/away");
    fs::create_dir_all(&elsewhere).unwrap();
    symlink(&elsewhere, scratch.root.join(".claude")).unwrap();

    let output = scratch.run(&["skill", "install", "--claude"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let error = stderr(&output);
    assert!(
        error.contains(&scratch.root.join(LINK_PATH).display().to_string()),
        "{error}"
    );
    assert!(error.contains("does not resolve to the skill folder"), "{error}");
    assert!(error.contains("Written before the failure"), "{error}");
    assert!(
        fs::symlink_metadata(elsewhere.join("skills/c10r")).is_err(),
        "the unresolvable link is removed"
    );
    assert_skill_installed(&scratch.root);
}

#[test]
fn skill_install_follows_parent_links_that_resolve() {
    let scratch = Scratch::git_repo();
    let dotfiles = scratch.root.join("dotfiles");
    fs::create_dir_all(dotfiles.join(".agents")).unwrap();
    fs::create_dir_all(dotfiles.join(".claude")).unwrap();
    symlink(dotfiles.join(".agents"), scratch.root.join(".agents")).unwrap();
    symlink(dotfiles.join(".claude"), scratch.root.join(".claude")).unwrap();

    let output = scratch.run(&["skill", "install", "--claude"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        fs::canonicalize(scratch.root.join(LINK_PATH)).unwrap(),
        fs::canonicalize(scratch.root.join(SKILL_FOLDER)).unwrap()
    );
}
