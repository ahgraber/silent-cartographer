//! The Python environment rule through the built binary: which environment a build resolves, how
//! `build` and `status` name it, and how queries judge it fresh. Indexers are stubs that answer
//! `--version` and write an empty SCIP index, so what is asserted is the environment c10r itself
//! resolves, records, and reports.

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

use support::{fake_venv, prepend_path, write_indexing_stub};

/// A Python workspace with stub indexers and a separate directory for environments outside it.
struct PythonProject {
    workspace: tempfile::TempDir,
    elsewhere: tempfile::TempDir,
    stubs: tempfile::TempDir,
}

impl PythonProject {
    fn new() -> Self {
        let project = Self {
            workspace: tempfile::tempdir().unwrap(),
            elsewhere: tempfile::tempdir().unwrap(),
            stubs: tempfile::tempdir().unwrap(),
        };
        std::fs::write(project.root().join("pyproject.toml"), "# fixture manifest\n").unwrap();
        std::fs::write(project.root().join("app.py"), "x = 1\n").unwrap();
        write_indexing_stub(project.stubs.path(), "scip-python", "0.6.0");
        write_indexing_stub(project.stubs.path(), "ty-scip", "0.1.0");
        project
    }

    fn root(&self) -> &Path {
        self.workspace.path()
    }

    fn db(&self, name: &str) -> PathBuf {
        self.elsewhere.path().join(format!("{name}.db"))
    }

    /// An environment inside the workspace.
    fn inside_venv(&self, name: &str) -> PathBuf {
        fake_venv(self.root(), name)
    }

    /// An environment outside the workspace.
    fn outside_venv(&self, name: &str) -> PathBuf {
        fake_venv(self.elsewhere.path(), name)
    }

    /// The built `c10r` against index `db`, with the stub indexers found on `PATH` and
    /// `$VIRTUAL_ENV` set to `virtual_env` or removed.
    fn c10r(&self, db: &str, args: &[&str], virtual_env: Option<&Path>) -> Output {
        self.c10r_at(&self.db(db), args, virtual_env)
    }

    /// [`Self::c10r`] against the index at `db`, which may belong to another project.
    fn c10r_at(&self, db: &Path, args: &[&str], virtual_env: Option<&Path>) -> Output {
        self.command(db, args, virtual_env).output().unwrap()
    }

    /// The command [`Self::c10r_at`] runs, for a caller that sets more of its environment.
    fn command(&self, db: &Path, args: &[&str], virtual_env: Option<&Path>) -> Command {
        let bin_dir = Path::new(env!("CARGO_BIN_EXE_c10r")).parent().unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_c10r"));
        cmd.arg("--db")
            .arg(db)
            .args(args)
            .current_dir(self.root())
            .env("PATH", prepend_path(&[bin_dir, self.stubs.path()]));
        match virtual_env {
            Some(path) => cmd.env("VIRTUAL_ENV", path),
            None => cmd.env_remove("VIRTUAL_ENV"),
        };
        cmd
    }

    /// A Python build of the workspace; `extra` holds options placed before the root.
    fn build(&self, db: &str, extra: &[&str], virtual_env: Option<&Path>, json: bool) -> Output {
        let mut args = if json { vec!["--json"] } else { vec![] };
        args.extend(["build", "--language", "python"]);
        args.extend(extra);
        args.push(".");
        self.c10r(db, &args, virtual_env)
    }

    fn status(&self, db: &str, json: bool) -> Output {
        self.c10r(
            db,
            if json {
                &["--json", "status"][..]
            } else {
                &["status"][..]
            },
            None,
        )
    }

    /// The freshness answer of a query against index `db`.
    fn query(&self, db: &str, virtual_env: Option<&Path>) -> Value {
        let out = self.c10r(db, &["--json", "find", "x"], virtual_env);
        assert!(out.status.success(), "{}", stderr(&out));
        json(&out)
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn json(out: &Output) -> Value {
    assert!(out.status.success(), "{}", stderr(out));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn human(out: &Output) -> String {
    assert!(out.status.success(), "{}", stderr(out));
    String::from_utf8(out.stdout.clone()).unwrap()
}

/// The `environment_inputs` of a build answer for one resolved environment.
fn build_input(path: &Path, source: &str) -> Value {
    serde_json::json!([{ "name": "interpreter_environment", "value": path.display().to_string(), "source": source }])
}

/// The `environment_inputs` of a status answer for one recorded environment.
fn status_input(path: &Path) -> Value {
    serde_json::json!([{ "name": "interpreter_environment", "value": path.display().to_string() }])
}

/// The `environment: ...` lines of a human answer.
fn environment_lines(text: &str) -> Vec<&str> {
    text.lines().filter(|line| line.starts_with("environment:")).collect()
}

fn write_pyright_declaration(project: &PythonProject, declared: &Path) {
    std::fs::write(
        project.root().join("pyrightconfig.json"),
        format!(
            "{{ \"venvPath\": {:?}, \"venv\": {:?} }}",
            declared.parent().unwrap(),
            declared.file_name().unwrap()
        ),
    )
    .unwrap();
}

// _(Scenario: Each source is named)_
#[test]
fn every_source_of_the_rule_is_named_in_both_answers() {
    type Case = (&'static str, &'static str);
    let cases: [Case; 5] = [
        ("project_declaration", "project declaration"),
        ("option", "--environment option"),
        ("workspace_directory", "workspace directory"),
        ("previous_build", "previous build"),
        ("activated_environment", "activated environment"),
    ];
    for (source, words) in cases {
        let project = PythonProject::new();
        let mut extra: Vec<String> = Vec::new();
        let mut virtual_env = None;
        let expected = match source {
            "project_declaration" => {
                let declared = project.outside_venv("declared");
                write_pyright_declaration(&project, &declared);
                declared
            }
            "option" => {
                let chosen = project.outside_venv("chosen");
                extra = vec!["--environment".to_string(), chosen.display().to_string()];
                chosen
            }
            "workspace_directory" => project.inside_venv(".venv"),
            "previous_build" => {
                let chosen = project.outside_venv("chosen");
                for db in ["json", "human"] {
                    let first = project.build(db, &["--environment", chosen.to_str().unwrap()], None, true);
                    assert!(first.status.success(), "{}", stderr(&first));
                }
                chosen
            }
            _ => {
                let activated = project.outside_venv("activated");
                virtual_env = Some(activated.clone());
                activated
            }
        };
        let extra: Vec<&str> = extra.iter().map(String::as_str).collect();

        let machine = json(&project.build("json", &extra, virtual_env.as_deref(), true));
        assert_eq!(
            machine["environment_inputs"],
            build_input(&expected, source),
            "{source}"
        );

        let text = human(&project.build("human", &extra, virtual_env.as_deref(), false));
        assert_eq!(
            environment_lines(&text),
            [format!("environment: {} ({words})", expected.display())],
            "{source}: {text}"
        );

        // The recorded environment comes before `$VIRTUAL_ENV` in the rule, so it chooses the second build.
        let (source, words) = match source {
            "activated_environment" => ("previous_build", "previous build"),
            _ => (source, words),
        };
        let again = json(&project.build("json", &extra, virtual_env.as_deref(), true));
        assert_eq!(again["rebuilt"], false, "{source}: {again}");
        assert_eq!(again["environment_inputs"], build_input(&expected, source), "{source}");
        let text = human(&project.build("human", &extra, virtual_env.as_deref(), false));
        assert!(text.starts_with("already current:"), "{source}: {text}");
        assert_eq!(
            environment_lines(&text),
            [format!("environment: {} ({words})", expected.display())],
            "{source}: {text}"
        );
    }
}

// _(Scenario: An already-current build names the environment)_
#[test]
fn an_already_current_build_names_the_environment() {
    let project = PythonProject::new();
    let venv = project.inside_venv(".venv");
    assert!(project.build("index", &[], None, true).status.success());

    let machine = json(&project.build("index", &[], None, true));
    assert_eq!(machine["rebuilt"], false, "{machine}");
    assert_eq!(machine["environment_inputs"], build_input(&venv, "workspace_directory"));

    let text = human(&project.build("index", &[], None, false));
    assert!(text.starts_with("already current:"), "{text}");
    assert_eq!(
        environment_lines(&text),
        [format!("environment: {} (workspace directory)", venv.display())]
    );
}

/// A Rust workspace with a stub `rust-analyzer`.
struct RustProject {
    project: PythonProject,
}

impl RustProject {
    fn new() -> Self {
        let project = PythonProject::new();
        // A manifest `cargo metadata` can read, so the build records the target inventory.
        std::fs::remove_file(project.root().join("pyproject.toml")).unwrap();
        std::fs::write(
            project.root().join("Cargo.toml"),
            "[package]\nname = \"env-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [lib]\npath = \"src/a.rs\"\n\n[workspace]\n",
        )
        .unwrap();
        std::fs::create_dir(project.root().join("src")).unwrap();
        std::fs::write(project.root().join("src/a.rs"), "pub fn a() {}\n").unwrap();
        write_indexing_stub(project.stubs.path(), "rust-analyzer", "1.85.0");
        Self { project }
    }

    fn build(&self, db: &str, json: bool) -> Output {
        let mut args = if json { vec!["--json"] } else { vec![] };
        args.extend(["build", "--language", "rust", "."]);
        self.project.c10r(db, &args, None)
    }
}

// _(Scenario: A Rust build names no environment)_
#[test]
fn a_rust_build_names_no_environment() {
    let rust = RustProject::new();
    let machine = json(&rust.build("json", true));
    assert_eq!(machine["rebuilt"], true, "{machine}");
    assert_eq!(machine["environment_inputs"], serde_json::json!([]));
    let text = human(&rust.build("human", false));
    assert!(text.starts_with("built:"), "{text}");
    assert!(environment_lines(&text).is_empty(), "{text}");
}

// _(Scenario: A Rust index names no environment)_
#[test]
fn a_rust_index_status_names_no_environment() {
    let rust = RustProject::new();
    assert!(rust.build("index", true).status.success());
    let machine = json(&rust.project.status("index", true));
    assert_eq!(machine["environment_inputs"], serde_json::json!([]));
    let text = human(&rust.project.status("index", false));
    assert!(environment_lines(&text).is_empty(), "{text}");
}

// _(Scenario: A pyright declaration names the environment for scip-python)_ and _(Scenario: A ty
// declaration names the environment for ty-scip)_
#[test]
fn a_declaration_is_recorded_as_the_environment_for_each_indexer() {
    for indexer in ["scip-python", "ty-scip"] {
        let project = PythonProject::new();
        project.inside_venv(".venv");
        let declared = project.outside_venv("declared");
        match indexer {
            "scip-python" => write_pyright_declaration(&project, &declared),
            _ => std::fs::write(
                project.root().join("ty.toml"),
                format!("[environment]\npython = {:?}\n", declared),
            )
            .unwrap(),
        }
        let build = json(&project.build("index", &["--python-indexer", indexer], None, true));
        assert_eq!(
            build["environment_inputs"],
            build_input(&declared, "project_declaration"),
            "{indexer}"
        );
        let status = json(&project.status("index", true));
        assert_eq!(status["provenance"]["analyzer_name"], indexer);
        assert_eq!(status["environment_inputs"], status_input(&declared), "{indexer}");
    }
}

// scip-python reads `scip-pyrightconfig.json` ahead of `pyrightconfig.json`, so that is the file whose
// environment a build records.
#[test]
fn a_scip_specific_declaration_is_the_recorded_environment_for_scip_python() {
    let project = PythonProject::new();
    project.inside_venv(".venv");
    let declared = project.outside_venv("declared");
    let other = project.outside_venv("other");
    write_pyright_declaration(&project, &other);
    std::fs::write(
        project.root().join("scip-pyrightconfig.json"),
        format!(
            "{{ \"venvPath\": {:?}, \"venv\": {:?} }}",
            declared.parent().unwrap(),
            declared.file_name().unwrap()
        ),
    )
    .unwrap();
    let build = json(&project.build("index", &["--python-indexer", "scip-python"], None, true));
    assert_eq!(
        build["environment_inputs"],
        build_input(&declared, "project_declaration")
    );
}

// _(Scenario: A home-relative declaration resolves the same for either indexer)_ and _(Scenario: A
// declaration that names an unset variable refuses)_
#[test]
fn a_home_relative_declaration_resolves_the_same_for_either_indexer() {
    for indexer in ["scip-python", "ty-scip"] {
        let project = PythonProject::new();
        project.inside_venv(".venv");
        let declared = project.outside_venv("declared");
        match indexer {
            "scip-python" => std::fs::write(
                project.root().join("pyrightconfig.json"),
                r#"{ "venvPath": "~", "venv": "declared" }"#,
            ),
            _ => std::fs::write(
                project.root().join("ty.toml"),
                "[environment]\npython = \"~/declared\"\n",
            ),
        }
        .unwrap();
        let args = [
            "--json",
            "build",
            "--language",
            "python",
            "--python-indexer",
            indexer,
            ".",
        ];
        let build = |home: Option<&Path>| {
            let mut cmd = project.command(&project.db("index"), &args, None);
            match home {
                Some(home) => cmd.env("HOME", home),
                None => cmd.env_remove("HOME"),
            };
            cmd.output().unwrap()
        };

        let out = build(Some(project.elsewhere.path()));
        assert_eq!(
            json(&out)["environment_inputs"],
            build_input(&declared, "project_declaration"),
            "{indexer}"
        );

        let out = build(None);
        assert_eq!(out.status.code(), Some(5), "{indexer}: {}", stderr(&out));
        let file = if indexer == "scip-python" {
            "pyrightconfig.json"
        } else {
            "ty.toml"
        };
        for named in ["$HOME", file] {
            assert!(stderr(&out).contains(named), "{indexer}: {}", stderr(&out));
        }
    }
}

// _(Scenario: An option that conflicts with a declaration refuses)_
#[test]
fn an_option_conflicting_with_a_declaration_refuses_and_persists_nothing() {
    let project = PythonProject::new();
    let declared = project.outside_venv("declared");
    let other = project.outside_venv("other");
    write_pyright_declaration(&project, &declared);

    let out = project.build("index", &["--environment", other.to_str().unwrap()], None, false);
    assert_eq!(out.status.code(), Some(5), "{}", stderr(&out));
    let message = stderr(&out);
    assert!(message.contains(other.to_str().unwrap()), "{message}");
    assert!(message.contains("pyrightconfig.json"), "{message}");
    assert!(!project.db("index").exists(), "the refused build persisted nothing");
}

// _(Scenario: A missing declared environment refuses)_
#[test]
fn a_missing_declared_environment_refuses_and_persists_nothing() {
    let project = PythonProject::new();
    project.inside_venv(".venv");
    let missing = project.elsewhere.path().join("gone");
    write_pyright_declaration(&project, &missing);

    let out = project.build("index", &[], None, false);
    assert_eq!(out.status.code(), Some(5), "{}", stderr(&out));
    assert!(stderr(&out).contains("pyrightconfig.json"), "{}", stderr(&out));
    assert!(!project.db("index").exists(), "the refused build persisted nothing");
}

// _(Scenario: A declared environment that cannot be used names the declaration to change)_
#[test]
fn a_broken_declared_environment_names_the_declaration_to_change() {
    for (indexer, file) in [("scip-python", "pyrightconfig.json"), ("ty-scip", "ty.toml")] {
        let project = PythonProject::new();
        let broken = project.elsewhere.path().join("broken");
        std::fs::create_dir(&broken).unwrap();
        match indexer {
            "scip-python" => write_pyright_declaration(&project, &broken),
            _ => std::fs::write(
                project.root().join(file),
                format!("[environment]\npython = {broken:?}\n"),
            )
            .unwrap(),
        }
        let out = project.build("index", &["--python-indexer", indexer], None, false);
        assert!(!out.status.success(), "{indexer}");
        let message = stderr(&out);
        assert!(
            message.contains(file) && message.contains("change the declaration"),
            "{indexer}: {message}"
        );
        assert!(!message.contains("Pass `--environment"), "{indexer}: {message}");
        assert!(!project.db("index").exists(), "the refused build persisted nothing");
    }
}

// _(Scenario: A missing activated environment refuses)_
#[test]
fn a_missing_activated_environment_refuses_and_names_the_variable() {
    for indexer in ["scip-python", "ty-scip"] {
        let project = PythonProject::new();
        let missing = project.elsewhere.path().join("gone");

        let out = project.build("index", &["--python-indexer", indexer], Some(&missing), false);
        assert_eq!(out.status.code(), Some(5), "{indexer}: {}", stderr(&out));
        let message = stderr(&out);
        assert!(
            message.contains("$VIRTUAL_ENV") && message.contains(&missing.display().to_string()),
            "{indexer}: {message}"
        );
        assert!(!project.db("index").exists(), "the refused build persisted nothing");
    }
}

// A workspace or an environment reached through a symbolic link at build time is the same directory
// a query reaches by its real path, so the answer is fresh.
#[test]
fn paths_reached_through_symbolic_links_answer_fresh() {
    for case in ["workspace link", "environment link"] {
        let project = PythonProject::new();
        let venv = project.inside_venv(".venv");
        let link = project.elsewhere.path().join("link");
        let (target, args): (&Path, Vec<&std::ffi::OsStr>) = match case {
            "workspace link" => (project.root(), vec![link.as_os_str()]),
            _ => (&venv, vec!["--environment".as_ref(), link.as_os_str(), ".".as_ref()]),
        };
        std::os::unix::fs::symlink(target, &link).unwrap();
        let out = project
            .command(&project.db("index"), &["build", "--language", "python"], None)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{case}: {}", stderr(&out));

        let answer = project.query("index", None);
        assert_eq!(answer["freshness"], "fresh", "{case}: {answer}");
    }
}

// _(Scenario: The workspace directory outranks an activated environment)_
#[test]
fn the_workspace_directory_outranks_an_activated_environment() {
    let project = PythonProject::new();
    let venv = project.inside_venv(".venv");
    let activated = project.outside_venv("activated");

    assert!(project.build("index", &[], Some(&activated), true).status.success());
    assert_eq!(
        json(&project.status("index", true))["environment_inputs"],
        status_input(&venv)
    );
}

// _(Scenario: A rebuild keeps an environment chosen by the option)_
#[test]
fn a_rebuild_keeps_an_environment_chosen_by_the_option() {
    let project = PythonProject::new();
    let chosen = project.outside_venv("chosen");
    let activated = project.outside_venv("activated");
    let first = project.build("index", &["--environment", chosen.to_str().unwrap()], None, true);
    assert!(first.status.success(), "{}", stderr(&first));

    std::fs::write(project.root().join("app.py"), "x = 2\n").unwrap();
    let rebuild = json(&project.build("index", &[], Some(&activated), true));
    assert_eq!(rebuild["rebuilt"], true, "{rebuild}");
    assert_eq!(rebuild["environment_inputs"], build_input(&chosen, "previous_build"));
    assert_eq!(
        json(&project.status("index", true))["environment_inputs"],
        status_input(&chosen)
    );
}

// _(Scenario: Another workspace's index does not name the environment)_
#[test]
fn another_workspaces_index_does_not_name_the_environment() {
    let other = PythonProject::new();
    let chosen = other.outside_venv("chosen");
    let first = other.build("index", &["--environment", chosen.to_str().unwrap()], None, true);
    assert!(first.status.success(), "{}", stderr(&first));
    let shared = other.db("index");

    let project = PythonProject::new();
    let activated = project.outside_venv("activated");
    let status = json(&project.c10r_at(&shared, &["--json", "status"], Some(&activated)));
    assert!(
        status["stale_reasons"]
            .as_array()
            .unwrap()
            .contains(&"stale_environment".into()),
        "the other workspace's environment is not this one's: {status}"
    );

    let args = ["--json", "build", "--language", "python", "."];
    let build = json(&project.c10r_at(&shared, &args, Some(&activated)));
    assert_eq!(
        build["environment_inputs"],
        build_input(&activated, "activated_environment")
    );
}

#[test]
fn a_query_discloses_why_the_environment_does_not_resolve() {
    let project = PythonProject::new();
    project.inside_venv(".venv");
    assert!(project.build("index", &[], None, true).status.success());
    std::fs::write(project.root().join("pyrightconfig.json"), "{ \"venv\": ").unwrap();

    let out = project.c10r("index", &["--json", "find", "x"], None);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(json(&out)["freshness"], "stale_environment");
    let message = stderr(&out);
    assert!(message.contains("does not resolve"), "{message}");
    assert!(message.contains("pyrightconfig.json"), "{message}");
}

// _(Scenario: A removed recorded environment is not reused)_
#[test]
fn a_removed_recorded_environment_falls_through_to_the_activated_one() {
    let project = PythonProject::new();
    let chosen = project.outside_venv("chosen");
    let activated = project.outside_venv("activated");
    let first = project.build("index", &["--environment", chosen.to_str().unwrap()], None, true);
    assert!(first.status.success(), "{}", stderr(&first));
    std::fs::remove_dir_all(&chosen).unwrap();

    let rebuild = json(&project.build("index", &[], Some(&activated), true));
    assert_eq!(
        rebuild["environment_inputs"],
        build_input(&activated, "activated_environment")
    );
    assert_eq!(
        json(&project.status("index", true))["environment_inputs"],
        status_input(&activated)
    );
}

// _(Scenario: A query ignores an activated environment while the workspace names one)_
#[test]
fn a_query_ignores_an_activated_environment_while_the_workspace_names_one() {
    let project = PythonProject::new();
    project.inside_venv(".venv");
    let activated = project.outside_venv("activated");
    assert!(project.build("index", &[], None, true).status.success());

    assert_eq!(project.query("index", Some(&activated))["freshness"], "fresh");
}

// _(Scenario: A query answers fresh for an environment chosen by the option)_
#[test]
fn a_query_answers_fresh_for_an_environment_chosen_by_the_option() {
    let project = PythonProject::new();
    let chosen = project.outside_venv("chosen");
    let build = project.build("index", &["--environment", chosen.to_str().unwrap()], None, true);
    assert!(build.status.success(), "{}", stderr(&build));

    assert_eq!(project.query("index", None)["freshness"], "fresh");
}

// _(Scenario: A changed declaration marks the index stale)_
#[test]
fn a_changed_declaration_marks_the_index_stale_and_its_refresh_command_repairs_it() {
    let project = PythonProject::new();
    let first = project.outside_venv("first");
    let second = project.outside_venv("second");
    write_pyright_declaration(&project, &first);
    assert!(project.build("index", &[], None, true).status.success());
    assert_eq!(project.query("index", None)["freshness"], "fresh");

    write_pyright_declaration(&project, &second);
    let stale = project.query("index", None);
    assert_eq!(stale["freshness"], "stale_environment", "{stale}");

    let bin_dir = Path::new(env!("CARGO_BIN_EXE_c10r")).parent().unwrap();
    let refresh = stale["refresh"]
        .as_str()
        .expect("a stale answer carries a refresh command");
    let status = Command::new("sh")
        .arg("-c")
        .arg(refresh)
        .current_dir(project.root())
        .env("PATH", prepend_path(&[bin_dir, project.stubs.path()]))
        .env_remove("VIRTUAL_ENV")
        .status()
        .unwrap();
    assert!(status.success(), "the refresh command runs: {refresh}");
    assert_eq!(project.query("index", None)["freshness"], "fresh");
    assert_eq!(
        json(&project.status("index", true))["environment_inputs"],
        status_input(&second)
    );
}

// _(Scenario: A Python index names its environment)_
#[test]
fn a_python_index_status_names_its_environment() {
    let project = PythonProject::new();
    let venv = project.inside_venv(".venv");
    assert!(project.build("index", &[], None, true).status.success());

    assert_eq!(
        json(&project.status("index", true))["environment_inputs"],
        status_input(&venv)
    );
    let text = human(&project.status("index", false));
    assert_eq!(environment_lines(&text), [format!("environment: {}", venv.display())]);
}

// _(Scenario: A changed environment still names the recorded one)_
#[test]
fn a_changed_environment_still_names_the_recorded_one() {
    let project = PythonProject::new();
    let activated = project.outside_venv("activated");
    assert!(project.build("index", &[], Some(&activated), true).status.success());
    project.inside_venv(".venv");

    let status = json(&project.status("index", true));
    assert_eq!(
        status["stale_reasons"],
        serde_json::json!(["stale_environment"]),
        "{status}"
    );
    assert_eq!(status["environment_inputs"], status_input(&activated));
    let text = human(&project.status("index", false));
    assert!(text.contains("\nstale reasons: stale_environment\n"), "{text}");
    assert_eq!(
        environment_lines(&text),
        [format!("environment: {}", activated.display())]
    );
}
