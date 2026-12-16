//! A Python build reads packages only from its resolved environment, through the real indexers:
//! the environment has no pip, `PATH` offers other pips, and the index must not
//! change. Each test runs for scip-python and ty-scip; an indexer that is not installed is skipped
//! with a message.

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rusqlite::Connection;

mod support;

const INDEXERS: [&str; 2] = ["scip-python", "ty-scip"];

/// The first `name` executable on the inherited `PATH`.
fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Whether `indexer` and the tools the test needs are installed; prints why not when they are not.
fn tools_present(indexer: &str) -> bool {
    let present = Command::new(indexer)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
        && Command::new("uv")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
    support::tool_present_or_skip(present, &format!("{indexer} or uv is not installed"))
}

/// A directory holding an executable shell script `name`.
fn write_script(dir: &Path, name: &str, body: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A `PATH` without any directory that holds a `pip` or `pip3`, plus a folder of links to the
/// tools the builds run, so removing a directory cannot remove a tool.
fn path_without_pip(links: &Path) -> OsString {
    std::fs::create_dir_all(links).unwrap();
    for tool in ["node", "scip-python", "ty-scip"] {
        if let Some(found) = find_on_path(tool) {
            let _ = std::os::unix::fs::symlink(found, links.join(tool));
        }
    }
    let mut dirs = vec![links.to_path_buf()];
    dirs.extend(
        std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .filter(|dir| !dir.join("pip").exists() && !dir.join("pip3").exists()),
    );
    std::env::join_paths(dirs).unwrap()
}

/// `dir` placed before the directories of `path`.
fn path_with_first(dir: &Path, path: &OsString) -> OsString {
    let mut dirs = vec![dir.to_path_buf()];
    dirs.extend(std::env::split_paths(path));
    std::env::join_paths(dirs).unwrap()
}

/// A Python workspace whose `.venv` was created without pip.
struct Workspace {
    dir: tempfile::TempDir,
}

impl Workspace {
    fn new(app_source: &str) -> Self {
        let workspace = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::write(
            workspace.root().join("pyproject.toml"),
            "[project]\nname = \"app\"\nversion = \"0\"\n",
        )
        .unwrap();
        std::fs::write(workspace.root().join("app.py"), app_source).unwrap();
        uv_venv(&workspace.root().join(".venv"));
        workspace
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn site_packages(&self) -> PathBuf {
        site_packages_of(&self.root().join(".venv"))
    }

    fn db(&self, name: &str) -> PathBuf {
        self.root().join(format!("{name}.db"))
    }

    /// Build the workspace with `indexer` into index `db_name`, with `path` as the build's `PATH`.
    fn build(&self, indexer: &str, db_name: &str, path: &OsString) -> Output {
        self.build_with(indexer, db_name, path, &[])
    }

    /// As `build`, with each of `vars` set. `VIRTUAL_ENV` and `PIP_CONFIG_FILE` are otherwise unset.
    fn build_with(&self, indexer: &str, db_name: &str, path: &OsString, vars: &[(&str, &Path)]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_c10r"));
        command
            .arg("--db")
            .arg(self.db(db_name))
            .args(["build", "--language", "python", "--python-indexer", indexer, "."])
            .current_dir(self.root())
            .env("PATH", path)
            .env_remove("VIRTUAL_ENV")
            .env_remove("PIP_CONFIG_FILE")
            .envs(vars.iter().copied());
        command.output().unwrap()
    }
}

fn site_packages_of(venv: &Path) -> PathBuf {
    std::fs::read_dir(venv.join("lib"))
        .unwrap()
        .flatten()
        .map(|entry| entry.path().join("site-packages"))
        .find(|candidate| candidate.is_dir())
        .expect("the environment has a site-packages directory")
}

/// Install a package `name` with one module defining `function` into `site_packages`, as the files
/// an installer leaves: the module and a `<name>-1.0.dist-info` folder with `METADATA` and `RECORD`.
fn install_package(site_packages: &Path, name: &str, function: &str) {
    let module = site_packages.join(name);
    std::fs::create_dir_all(&module).unwrap();
    std::fs::write(module.join("__init__.py"), format!("def {function}():\n    return 1\n")).unwrap();
    let info = site_packages.join(format!("{name}-1.0.dist-info"));
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(
        info.join("METADATA"),
        format!("Metadata-Version: 2.1\nName: {name}\nVersion: 1.0\n"),
    )
    .unwrap();
    std::fs::write(
        info.join("RECORD"),
        format!("{name}/__init__.py,,\n{name}-1.0.dist-info/METADATA,,\n{name}-1.0.dist-info/RECORD,,\n"),
    )
    .unwrap();
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Every row of `table`, each rendered to text and sorted, so two indexes compare by content.
fn rows(db: &Path, table: &str) -> Vec<String> {
    let connection = Connection::open(db).unwrap();
    let mut statement = connection.prepare(&format!("SELECT * FROM {table}")).unwrap();
    let columns = statement.column_count();
    let mut rendered: Vec<String> = statement
        .query_map([], |row| {
            Ok((0..columns)
                .filter(|&i| row.as_ref().column_name(i) != Ok("id"))
                .map(|i| format!("{:?}", row.get_ref(i).unwrap()))
                .collect::<Vec<_>>()
                .join("|"))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rendered.sort();
    rendered
}

/// Create a virtual environment at `path`.
fn uv_venv(path: &Path) {
    uv_venv_with(path, &[]);
}

/// Create a virtual environment at `path`, passing `options` to `uv venv`.
fn uv_venv_with(path: &Path, options: &[&str]) {
    let created = Command::new("uv")
        .args(["venv", "--quiet", "--clear"])
        .args(options)
        .arg(path)
        .output()
        .unwrap();
    assert!(created.status.success(), "{}", String::from_utf8_lossy(&created.stderr));
}

/// Whether `sql`, a `count(*)` query with one parameter, counts any row in the index at `db`.
fn exists(db: &Path, sql: &str, param: String) -> bool {
    let connection = Connection::open(db).unwrap();
    let count: i64 = connection.query_row(sql, [param], |row| row.get(0)).unwrap();
    count > 0
}

/// Whether the index records an edge from the workspace into the symbol named `target`.
fn index_reaches(db: &Path, target: &str) -> bool {
    exists(
        db,
        "SELECT count(*) FROM edges WHERE dst_id LIKE ?1 AND src_id LIKE '%app%'",
        format!("%{target}"),
    )
}

/// Whether the index records an unresolved call named `name`.
fn records_unresolved_call(db: &Path, name: &str) -> bool {
    exists(
        db,
        "SELECT count(*) FROM unresolved_calls WHERE name = ?1",
        name.to_string(),
    )
}

const APP: &str = "import thirdparty\n\n\ndef run():\n    return thirdparty.greet()\n";

#[test]
fn build_without_pip() {
    for indexer in INDEXERS {
        if !tools_present(indexer) {
            continue;
        }
        let workspace = Workspace::new(APP);
        install_package(&workspace.site_packages(), "thirdparty", "greet");
        let scratch = tempfile::tempdir().unwrap();

        let out = workspace.build(indexer, "index", &path_without_pip(&scratch.path().join("links")));

        assert!(out.status.success(), "{indexer} build failed: {}", stderr(&out));
        let db = workspace.db("index");
        // The call is in the index either as a reference into the package or as an unresolved call
        // by name, whichever the indexer records.
        assert!(
            index_reaches(&db, "thirdparty::greet") || records_unresolved_call(&db, "greet"),
            "{indexer}: the workspace's call into the package is recorded"
        );
    }
}

#[test]
fn build_ignores_path_pip() {
    for indexer in INDEXERS {
        if !tools_present(indexer) {
            continue;
        }
        let workspace = Workspace::new(APP);
        install_package(&workspace.site_packages(), "thirdparty", "greet");
        let scratch = tempfile::tempdir().unwrap();
        let without_pip = path_without_pip(&scratch.path().join("links"));
        let stubs = scratch.path().join("stubs");
        for name in ["pip", "pip3"] {
            write_script(&stubs, name, "echo \"pip stub: refusing\" >&2\nexit 1");
        }

        let clean = workspace.build(indexer, "clean", &without_pip);
        let stubbed = workspace.build(indexer, "stubbed", &path_with_first(&stubs, &without_pip));

        assert!(
            clean.status.success(),
            "{indexer} build without pip failed: {}",
            stderr(&clean)
        );
        assert!(
            stubbed.status.success(),
            "{indexer} build with failing pip stubs failed: {}",
            stderr(&stubbed)
        );
        for table in ["symbols", "edges", "occurrences", "unresolved_calls"] {
            assert_eq!(
                rows(&workspace.db("stubbed"), table),
                rows(&workspace.db("clean"), table),
                "{indexer}: the {table} of both indexes are equal"
            );
        }
    }
}

#[test]
fn build_ignores_pip_configuration() {
    for indexer in INDEXERS {
        if !tools_present(indexer) {
            continue;
        }
        let workspace = Workspace::new(APP);
        // The environment has its own pip, which an unreadable configuration file makes fail.
        uv_venv_with(&workspace.root().join(".venv"), &["--seed"]);
        install_package(&workspace.site_packages(), "thirdparty", "greet");
        let scratch = tempfile::tempdir().unwrap();
        let without_pip = path_without_pip(&scratch.path().join("links"));
        let broken = scratch.path().join("pip.conf");
        std::fs::write(&broken, "[global\nbroken").unwrap();

        let clean = workspace.build(indexer, "clean", &without_pip);
        let configured = workspace.build_with(indexer, "configured", &without_pip, &[("PIP_CONFIG_FILE", &broken)]);

        assert!(clean.status.success(), "{indexer} build failed: {}", stderr(&clean));
        assert!(
            configured.status.success(),
            "{indexer} build with a broken pip configuration failed: {}",
            stderr(&configured)
        );
        for table in ["symbols", "edges", "occurrences", "unresolved_calls"] {
            assert_eq!(
                rows(&workspace.db("configured"), table),
                rows(&workspace.db("clean"), table),
                "{indexer}: the {table} of both indexes are equal"
            );
        }
    }
}

#[test]
fn build_uses_the_environment_interpreter() {
    let indexer = "scip-python";
    if !tools_present(indexer) {
        return;
    }
    let workspace = Workspace::new(
        "import onlya\nimport onlyb\n\n\ndef run():\n    onlyb.fetch_b()\n    return onlya.fetch_a()\n",
    );
    // The workspace environment offers `python` but no `python3`.
    install_package(&workspace.site_packages(), "onlya", "fetch_a");
    std::fs::remove_file(workspace.root().join(".venv/bin/python3")).unwrap();
    // Another environment, whose interpreter is the first `python3` on the build's PATH.
    let other = tempfile::tempdir().unwrap();
    uv_venv(&other.path().join("env"));
    install_package(&site_packages_of(&other.path().join("env")), "onlyb", "fetch_b");
    let path = path_with_first(&other.path().join("env/bin"), &std::env::var_os("PATH").unwrap());

    let out = workspace.build(indexer, "index", &path);

    assert!(out.status.success(), "{indexer} build failed: {}", stderr(&out));
    let db = workspace.db("index");
    assert!(
        index_reaches(&db, "onlya::fetch_a"),
        "the call into the environment's package resolves"
    );
    assert!(
        !index_reaches(&db, "onlyb::fetch_b"),
        "a package of another interpreter on PATH does not resolve"
    );
}

#[test]
fn build_ignores_an_activated_environment_it_did_not_choose() {
    // Only scip-python records which package a call resolves to; ty-scip records the call the
    // same way whether or not the package is installed, so its index cannot show the difference.
    let indexer = "scip-python";
    if !tools_present(indexer) {
        return;
    }
    let workspace = Workspace::new(
        "import onlya\nimport onlyb\n\n\ndef run():\n    onlyb.fetch_b()\n    return onlya.fetch_a()\n",
    );
    install_package(&workspace.site_packages(), "onlya", "fetch_a");
    // Another environment, activated the way a shell activates it: `VIRTUAL_ENV` and its `bin` first
    // on `PATH`. The workspace `.venv` comes first in the resolution order, so the build uses it.
    let other = tempfile::tempdir().unwrap();
    let activated = other.path().join("env");
    uv_venv(&activated);
    install_package(&site_packages_of(&activated), "onlyb", "fetch_b");
    let path = path_with_first(&activated.join("bin"), &std::env::var_os("PATH").unwrap());

    let out = workspace.build_with(indexer, "index", &path, &[("VIRTUAL_ENV", &activated)]);

    assert!(out.status.success(), "{indexer} build failed: {}", stderr(&out));
    let db = workspace.db("index");
    assert!(
        index_reaches(&db, "onlya::fetch_a"),
        "the call into the workspace environment's package resolves"
    );
    assert!(
        !index_reaches(&db, "onlyb::fetch_b"),
        "a package of the activated environment does not resolve"
    );
}
