//! The `silent-cartographer` command runs `c10r` with the same arguments and exit status.

use std::process::{Command, Output};

fn run(binary: &str, args: &[&str]) -> Output {
    Command::new(binary).args(args).output().unwrap()
}

#[test]
fn launcher_answers_as_c10r() {
    let c10r = run(env!("CARGO_BIN_EXE_c10r"), &["--version"]);
    let launcher = run(env!("CARGO_BIN_EXE_silent-cartographer"), &["--version"]);
    assert!(c10r.status.success());
    assert_eq!(launcher.status.code(), c10r.status.code());
    assert_eq!(launcher.stdout, c10r.stdout);
}

// Tool installers link each command into a shared `bin` directory that holds no `c10r` of its own.
#[cfg(unix)]
#[test]
fn launcher_finds_c10r_through_a_symbolic_link() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("silent-cartographer");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_silent-cartographer"), &link).unwrap();
    let c10r = run(env!("CARGO_BIN_EXE_c10r"), &["--version"]);
    let launcher = run(link.to_str().unwrap(), &["--version"]);
    assert!(launcher.status.success());
    assert_eq!(launcher.stdout, c10r.stdout);
}

#[test]
fn launcher_passes_through_a_failing_exit_status() {
    let args = ["--no-such-flag"];
    let c10r = run(env!("CARGO_BIN_EXE_c10r"), &args);
    let launcher = run(env!("CARGO_BIN_EXE_silent-cartographer"), &args);
    assert_eq!(c10r.status.code(), Some(2));
    assert_eq!(launcher.status.code(), c10r.status.code());
    assert_eq!(launcher.stderr, c10r.stderr);
}
