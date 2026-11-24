//! `completions` contract tests: a supported shell emits a non-empty script on standard output with
//! no diagnostic, an unsupported shell is a usage error naming the accepted set, `--json` is rejected
//! as meaningless for a script answer, and the command needs no index.
//!
//! These drive the built `c10r` binary through `std::process::Command` so the process-level contract
//! (exit codes, stdout/stderr separation) is observed as a caller would.

use std::process::Command;

use clap::CommandFactory;
use silent_cartographer::cli::Cli;

/// A fresh invocation of the built binary (never the ambient `c10r` on `PATH`).
fn c10r() -> Command {
    Command::new(env!("CARGO_BIN_EXE_c10r"))
}

/// The visible top-level command names, read from the live command tree — the observable drift
/// guard: a renamed, removed, or newly added command changes this set, and the emitted script must
/// follow. The assertions anchor on the structural spelling each generator uses for a command word
/// (`'<name>:` in zsh's `_describe` entries, `c10r,<name>)` in bash's case arms), not a bare
/// substring a help sentence could mask.
fn top_level_commands() -> Vec<String> {
    let commands: Vec<String> = Cli::command()
        .get_subcommands()
        .filter(|sub| !sub.is_hide_set() && sub.get_name() != "help")
        .map(|sub| sub.get_name().to_string())
        .collect();
    assert!(!commands.is_empty(), "the command tree has visible commands");
    commands
}

// _(Shell completion scripts: a supported shell)_ — `completions zsh` succeeds, emits a non-empty
// script on standard output with no diagnostic, and the script names every current top-level command.
// _(Shell completion scripts: completion precedes any build)_ — run in an empty directory, it creates
// no index as a side effect.
#[test]
fn completions_zsh_emits_a_script_naming_the_current_commands() {
    // No `--db`/index anywhere: completions needs no index, so an empty temp directory is orientation
    // enough (the same "runs before build" guarantee `manifest` and `doctor` carry).
    let dir = tempfile::tempdir().unwrap();

    let out = c10r()
        .current_dir(dir.path())
        .args(["completions", "zsh"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty(), "no diagnostic on a successful script emission");
    let script = String::from_utf8(out.stdout).expect("the script is valid UTF-8");
    assert!(!script.is_empty(), "a non-empty script lands on standard output");
    for command in top_level_commands() {
        // The `_describe` command-word entry (`'get:Retrieve …'`): a structural anchor a help
        // sentence cannot fake, so a renamed or removed command fails here.
        let anchor = format!("'{command}:");
        assert!(
            script.contains(&anchor),
            "the zsh script carries the command-word entry for `{command}` (anchor `{anchor}`)"
        );
    }
    // A flag entry (`'--json[...]'`): the script covers flags as well as command words.
    assert!(
        script.contains("'--json["),
        "the zsh script carries the `--json` flag entry"
    );
    assert!(
        !dir.path().join(".c10r").exists(),
        "completions created no index as a side effect"
    );
}

// _(Shell completion scripts: a second supported shell)_ — `completions bash` succeeds with a
// non-empty script distinct from the zsh script (each shell's generator produces its own syntax).
#[test]
fn completions_bash_emits_a_script_distinct_from_zsh() {
    let dir = tempfile::tempdir().unwrap();

    let zsh = c10r()
        .current_dir(dir.path())
        .args(["completions", "zsh"])
        .output()
        .unwrap();
    let bash = c10r()
        .current_dir(dir.path())
        .args(["completions", "bash"])
        .output()
        .unwrap();

    assert_eq!(bash.status.code(), Some(0));
    assert!(bash.stderr.is_empty(), "no diagnostic on a successful script emission");
    let script = String::from_utf8(bash.stdout.clone()).expect("the script is valid UTF-8");
    assert!(!script.is_empty(), "a non-empty script lands on standard output");
    for command in top_level_commands() {
        // The generator's case arm for each command word (`c10r,get)`): the structural anchor a
        // help sentence cannot fake.
        let anchor = format!("c10r,{command})");
        assert!(
            script.contains(&anchor),
            "the bash script carries the case arm for `{command}` (anchor `{anchor}`)"
        );
    }
    // A flag in a command's option list: the script covers flags as well as command words.
    assert!(script.contains(" --json "), "the bash script lists the `--json` flag");
    assert_ne!(zsh.stdout, bash.stdout, "the bash script differs from the zsh script");
}

// _(Shell completion scripts: an unknown shell is a usage error)_ — an unsupported shell value is
// rejected as a usage error, and the diagnostic lists the accepted shells.
#[test]
fn unknown_shell_is_a_usage_error_listing_the_accepted_shells() {
    let dir = tempfile::tempdir().unwrap();

    let out = c10r()
        .current_dir(dir.path())
        .args(["completions", "nosuchshell"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2), "an out-of-set shell value is a usage error");
    let stderr = String::from_utf8_lossy(&out.stderr);
    for shell in ["bash", "elvish", "fish", "powershell", "zsh"] {
        assert!(stderr.contains(shell), "the diagnostic lists `{shell}`: {stderr}");
    }
    assert!(out.stdout.is_empty(), "no script is emitted for a rejected shell value");
}

// _(Shell completion scripts: an explicit `--json` is rejected)_ — a completion script is not a
// machine answer, so an explicit `--json` is rejected as a usage error naming why, rather than
// silently ignored, mirroring the modal content-bound teaching-error convention.
#[test]
fn explicit_json_with_completions_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();

    let out = c10r()
        .current_dir(dir.path())
        .args(["--json", "completions", "zsh"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(2),
        "an explicit --json on completions is a usage error"
    );
    assert!(
        out.stdout.is_empty(),
        "no script is emitted when the invocation is rejected"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("--json") && stderr.contains("completions"),
        "the diagnostic names --json and completions: {stderr}"
    );
}
