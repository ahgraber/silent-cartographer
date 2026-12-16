//! The agent skill the binary carries, and its installation into the folders agents read.
//!
//! The skill's files live in the repository's `skills/c10r/` folder and are embedded at build time,
//! so the skill an installed binary writes is the skill that shipped with it.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use serde::Serialize;

use crate::git::{GitError, show_toplevel};

/// The skill's `SKILL.md`, embedded.
const SKILL_MD: &str = include_str!("../skills/c10r/SKILL.md");

/// Every file of the skill: its path relative to the skill folder, and its content.
pub const SKILL_FILES: &[(&str, &str)] = &[
    ("SKILL.md", SKILL_MD),
    (
        "references/environments.md",
        include_str!("../skills/c10r/references/environments.md"),
    ),
];

/// The skill's `SKILL.md`, byte for byte.
pub fn skill_markdown() -> &'static str {
    SKILL_MD
}

/// Where the skill folder lives under an install root.
const SKILL_FOLDER: &str = ".agents/skills/c10r";
/// Where the Claude Code link lives under an install root.
const LINK_PATH: &str = ".claude/skills/c10r";
/// The link's target, relative to the folder that holds the link.
const LINK_TARGET: &str = "../../.agents/skills/c10r";

/// Whether the install links the skill for Claude Code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkRequest {
    /// Create the link.
    Link,
    /// Create no link, by the user's choice.
    NoLink,
    /// Create no link because nobody could be asked; the report names the flag that links.
    CouldNotAsk,
}

/// What the install did to one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PathState {
    /// The path did not exist.
    Created,
    /// The path existed with other content and now holds the skill's.
    Updated,
    /// The path already matched.
    Unchanged,
}

impl PathState {
    fn label(self) -> &'static str {
        match self {
            PathState::Created => "created",
            PathState::Updated => "updated",
            PathState::Unchanged => "unchanged",
        }
    }
}

/// One handled path and what happened to it.
#[derive(Debug, Clone, Serialize)]
pub struct PathReport {
    /// The absolute path.
    pub path: String,
    /// What the install did to it.
    pub state: PathState,
}

/// The outcome of a completed install.
#[derive(Debug, Clone, Serialize)]
pub struct SkillInstallOutcome {
    /// The skill folder, its files, and the link when one was requested, in that order.
    pub paths: Vec<PathReport>,
    /// A line naming the flag that links, present when no link was made because nobody could be
    /// asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_hint: Option<String>,
}

/// Render `outcome` as JSON, or as one `<state> <path>` line per handled path.
pub fn render_install_report(outcome: &SkillInstallOutcome, json: bool) -> String {
    if json {
        return serde_json::to_string_pretty(outcome).unwrap_or_else(|_| "{}".to_string());
    }
    let mut lines: Vec<String> = outcome
        .paths
        .iter()
        .map(|p| format!("{} {}", p.state.label(), crate::render::sanitize(&p.path)))
        .collect();
    lines.extend(outcome.link_hint.clone());
    lines.join("\n")
}

/// The directory the skill installs under: the home directory with `global`; otherwise the top level
/// of the Git repository that holds `cwd`, or `cwd` itself when it is in no repository.
pub fn install_root(cwd: &Path, global: bool) -> Result<PathBuf> {
    if global {
        return std::env::home_dir()
            .ok_or_else(|| anyhow!("the home directory is not known, so `--global` has nowhere to install. Set HOME and run the command again."));
    }
    match show_toplevel(cwd).map_err(GitError::into_failure)? {
        Some(top) => Ok(top),
        None => Ok(cwd.to_path_buf()),
    }
}

/// Install the skill under `root` and, when `link` asks for it, link it for Claude Code.
///
/// `global` is the run's scope; it only shapes the commands that messages suggest.
///
/// The skill folder is written first, then the link, so a refused link leaves the folder written. A
/// file that already holds the skill's content is left untouched, and no other file is ever removed
/// or changed.
pub fn install(root: &Path, link: LinkRequest, global: bool) -> Result<SkillInstallOutcome> {
    let retry = retry_command(link, global);
    let skill_dir = root.join(SKILL_FOLDER);
    let folder_existed = match fs::symlink_metadata(&skill_dir) {
        Ok(meta) if meta.is_dir() => true,
        Ok(_) => return Err(conflict(&skill_dir, &[], &retry)),
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => return Err(unwritable(&skill_dir, &e, &[], &retry)),
    };
    if !folder_existed {
        fs::create_dir_all(&skill_dir).map_err(|e| unwritable(&skill_dir, &e, &[], &retry))?;
    }
    // The folder's report followed by the files' reports.
    let with_folder = |folder: PathState, files: &[PathReport]| -> Vec<PathReport> {
        std::iter::once(report(&skill_dir, folder))
            .chain(files.iter().cloned())
            .collect()
    };
    let before_files = if folder_existed {
        PathState::Unchanged
    } else {
        PathState::Created
    };

    let mut files: Vec<PathReport> = Vec::new();
    for (relative, content) in SKILL_FILES {
        let dest = skill_dir.join(relative);
        let state = write_if_different(&dest, content.as_bytes())
            .map_err(|e| unwritable(&dest, &e, &with_folder(before_files, &files), &retry))?;
        files.push(report(&dest, state));
    }
    let folder_state = if folder_existed && files.iter().any(|p| p.state != PathState::Unchanged) {
        PathState::Updated
    } else {
        before_files
    };
    let mut paths = with_folder(folder_state, &files);

    if link == LinkRequest::Link {
        let link_path = root.join(LINK_PATH);
        let state = ensure_link(&link_path, &skill_dir, &paths, &retry)?;
        paths.push(report(&link_path, state));
    }

    let link_hint = (link == LinkRequest::CouldNotAsk).then(|| {
        format!(
            "no link was made for Claude Code; run `{}` to link it at {}",
            retry_command(LinkRequest::Link, global),
            crate::render::sanitize(&root.join(LINK_PATH).display().to_string())
        )
    });
    Ok(SkillInstallOutcome { paths, link_hint })
}

/// The command that repeats an install with the run's link choice and scope.
fn retry_command(link: LinkRequest, global: bool) -> String {
    let mut command = "c10r skill install".to_string();
    match link {
        LinkRequest::Link => command.push_str(" --claude"),
        LinkRequest::NoLink => command.push_str(" --no-claude"),
        LinkRequest::CouldNotAsk => {}
    }
    if global {
        command.push_str(" --global");
    }
    command
}

fn report(path: &Path, state: PathState) -> PathReport {
    PathReport {
        path: path.display().to_string(),
        state,
    }
}

/// Write `content` to `dest` unless it already holds exactly that, creating missing parent folders.
fn write_if_different(dest: &Path, content: &[u8]) -> std::io::Result<PathState> {
    let state = match fs::read(dest) {
        Ok(existing) if existing == content => return Ok(PathState::Unchanged),
        Ok(_) => PathState::Updated,
        Err(e) if e.kind() == ErrorKind::NotFound => PathState::Created,
        Err(e) => return Err(e),
    };
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(dest, content)?;
    Ok(state)
}

/// Create `link_path` as a link to `skill_dir`, or accept an existing link that resolves there.
fn ensure_link(link_path: &Path, skill_dir: &Path, written: &[PathReport], retry: &str) -> Result<PathState> {
    match fs::symlink_metadata(link_path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            if resolved_link(link_path, skill_dir).1 {
                Ok(PathState::Unchanged)
            } else {
                Err(conflict(link_path, written, retry))
            }
        }
        Ok(_) => Err(conflict(link_path, written, retry)),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if let Some(parent) = link_path.parent() {
                fs::create_dir_all(parent).map_err(|e| unwritable(link_path, &e, written, retry))?;
            }
            std::os::unix::fs::symlink(LINK_TARGET, link_path)
                .map_err(|e| unwritable(link_path, &e, written, retry))?;
            // LINK_TARGET is relative, so a link in a parent folder moves where it resolves from.
            let (resolved, resolves_to_skill) = resolved_link(link_path, skill_dir);
            if !resolves_to_skill {
                let _ = fs::remove_file(link_path);
                return Err(misdirected(link_path, resolved.as_deref(), written));
            }
            Ok(PathState::Created)
        }
        Err(e) => Err(unwritable(link_path, &e, written, retry)),
    }
}

/// Where `link_path` resolves, and whether that is `skill_dir`.
fn resolved_link(link_path: &Path, skill_dir: &Path) -> (Option<PathBuf>, bool) {
    let resolved = fs::canonicalize(link_path).ok();
    let resolves_to_skill = resolved.is_some() && resolved == fs::canonicalize(skill_dir).ok();
    (resolved, resolves_to_skill)
}

/// The sentence that closes an install failure: what was written before it.
fn written_sentence(written: &[PathReport]) -> String {
    let changed: Vec<&str> = written
        .iter()
        .filter(|p| p.state != PathState::Unchanged)
        .map(|p| p.path.as_str())
        .collect();
    if changed.is_empty() {
        "No path was written.".to_string()
    } else {
        format!("Written before the failure: {}.", changed.join(", "))
    }
}

/// What occupies `path`, in words.
fn describe(path: &Path) -> String {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => match fs::read_link(path) {
            Ok(target) => format!("a link to {}", target.display()),
            Err(_) => "a link".to_string(),
        },
        Ok(meta) if meta.is_dir() => "a folder".to_string(),
        _ => "a file".to_string(),
    }
}

fn misdirected(link_path: &Path, resolved: Option<&Path>, written: &[PathReport]) -> anyhow::Error {
    let resolves = match resolved {
        Some(target) => format!("resolves to {}", target.display()),
        None => "resolves to nothing".to_string(),
    };
    anyhow!(
        "{link} does not resolve to the skill folder because a parent folder is a link to elsewhere: it {resolves}. c10r removed the link it created. {written} Make .claude/skills a real folder, or create the link by hand so that it points to the skill folder.",
        link = link_path.display(),
        written = written_sentence(written),
    )
}

fn conflict(path: &Path, written: &[PathReport], retry: &str) -> anyhow::Error {
    anyhow!(
        "{path} is {what}, so the skill that c10r installs there would be hidden behind it. c10r left it unchanged. {written} Remove {path} and run `{retry}` again.",
        path = path.display(),
        what = describe(path),
        written = written_sentence(written),
    )
}

fn unwritable(path: &Path, error: &std::io::Error, written: &[PathReport], retry: &str) -> anyhow::Error {
    anyhow!(
        "c10r cannot write {path}: {error}. {written} Make the path writable or remove what blocks it, then run `{retry}` again.",
        path = path.display(),
        written = written_sentence(written),
    )
}
