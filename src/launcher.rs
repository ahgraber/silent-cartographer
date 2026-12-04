//! The `silent-cartographer` command: runs the `c10r` binary installed beside it, with the same
//! arguments, so either name works after an install that ships both.
//!
//! It links none of the crate's code, so it stays small; a copy of `c10r` under the second name
//! would carry the embedded search model twice.

use std::env;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

/// Exit code when `c10r` cannot be started: the taxonomy's operational failure.
const LAUNCH_FAILURE: u8 = 1;

fn main() -> ExitCode {
    let c10r = match sibling_c10r() {
        Ok(path) => path,
        Err(err) => {
            eprintln!("silent-cartographer: cannot locate its own executable: {err}");
            return ExitCode::from(LAUNCH_FAILURE);
        }
    };
    let mut command = Command::new(&c10r);
    command.args(env::args_os().skip(1));
    run(command, &c10r)
}

/// The `c10r` beside this executable. Symbolic links are resolved first, because tool installers
/// link the command into a shared `bin` directory while the binaries stay together elsewhere.
fn sibling_c10r() -> std::io::Result<PathBuf> {
    let own = env::current_exe()?.canonicalize()?;
    Ok(own.with_file_name(format!("c10r{}", env::consts::EXE_SUFFIX)))
}

/// Replaces this process with `c10r`, so its exit status, signals, and streams pass through
/// unchanged.
#[cfg(unix)]
fn run(mut command: Command, c10r: &std::path::Path) -> ExitCode {
    use std::os::unix::process::CommandExt;
    let err = command.exec();
    eprintln!("silent-cartographer: cannot run {}: {err}", c10r.display());
    ExitCode::from(LAUNCH_FAILURE)
}

#[cfg(not(unix))]
fn run(mut command: Command, c10r: &std::path::Path) -> ExitCode {
    match command.status() {
        Ok(status) => ExitCode::from(status.code().map_or(LAUNCH_FAILURE, |code| code as u8)),
        Err(err) => {
            eprintln!("silent-cartographer: cannot run {}: {err}", c10r.display());
            ExitCode::from(LAUNCH_FAILURE)
        }
    }
}
