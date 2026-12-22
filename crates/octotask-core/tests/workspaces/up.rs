use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use octotask_core::{
    Error, Force, NewRepo, Placement, UpEvent, create_workspace, register_repo, start_workspace,
};

use super::{Fixture, PROJECT, commit_here, git, keep_project_base, refuse_missing_base};

pub(super) const WORKSPACE: &str = "feat-login";

/// Prints `ready` once it has started a `sleep` and written its pid to `sleep.pid`.
pub(super) const SLEEP_IN_BACKGROUND: &str = "sleep 300 & echo $! > sleep.pid; echo ready; wait";

/// The workspace `feat-login` over these repos, each with its run command if it has one.
pub(super) fn workspace_with_commands(repos: &[(&str, Option<&str>)]) -> Fixture {
    let fx = Fixture::new();
    for (name, _) in repos {
        fx.register(&fx.remote(name));
    }
    fx.registry()
        .update_project(PROJECT, |project| {
            repos
                .iter()
                .try_for_each(|(name, run)| project.set_repo_run(name, *run))
        })
        .unwrap();
    create_workspace(
        &fx.registry(),
        PROJECT,
        "feat/login",
        &Placement::default(),
        false,
    )
    .unwrap();
    fx
}

pub(super) fn set_setup(fx: &Fixture, repo: &str, setup: &str) {
    fx.registry()
        .update_project(PROJECT, |project| project.set_repo_setup(repo, Some(setup)))
        .unwrap();
}

fn set_setup_inputs(fx: &Fixture, repo: &str, inputs: &[&str]) {
    fx.registry()
        .update_project(PROJECT, |project| {
            project.set_repo_setup_inputs(repo, Some(inputs))
        })
        .unwrap();
}

fn set_build(fx: &Fixture, repo: &str, build: &str, inputs: &[&str], check: Option<&str>) {
    fx.registry()
        .update_project(PROJECT, |project| {
            project.set_repo_build(repo, Some(build))?;
            project.set_repo_build_inputs(repo, Some(inputs))?;
            project.set_repo_build_check(repo, check)
        })
        .unwrap();
}

pub(super) fn checkout(fx: &Fixture, repo: &str) -> PathBuf {
    fx.workspace_dir(WORKSPACE).join(repo)
}

#[derive(Default)]
pub(super) struct Seen {
    pub(super) lines: Vec<(String, String)>,
    pub(super) exits: Vec<(String, ExitStatus)>,
    pub(super) warnings: Vec<String>,
}

impl Seen {
    pub(super) fn record(&mut self, event: UpEvent) {
        match event {
            UpEvent::Output { repo, line } => self.lines.push((repo.to_string(), line.to_string())),
            UpEvent::Exited { repo, status, .. } => self.exits.push((repo.to_string(), status)),
            UpEvent::Warning { message } => self.warnings.push(message.to_string()),
        }
    }

    /// Every line shown for the repo: the commands octok runs, each after `$ `, and what they print.
    fn lines_of(&self, repo: &str) -> Vec<&str> {
        self.lines
            .iter()
            .filter(|(owner, _)| owner == repo)
            .map(|(_, line)| line.as_str())
            .collect()
    }

    /// What the commands of the repo printed.
    fn printed_by(&self, repo: &str) -> Vec<&str> {
        let mut lines = self.lines_of(repo);
        lines.retain(|line| !line.starts_with("$ "));
        lines
    }

    pub(super) fn exit_of(&self, repo: &str) -> ExitStatus {
        let exits: Vec<_> = self.exits.iter().filter(|(key, _)| key == repo).collect();
        assert_eq!(exits.len(), 1, "exits of {repo}: {:?}", self.exits);
        exits[0].1
    }
}

/// Starts the workspace and waits for every command to end, stopping them all at the first
/// `ready` line when `stop_when_ready`.
pub(super) fn run_to_the_end(fx: &Fixture, stop_when_ready: bool) -> (bool, Seen) {
    run_forcing(fx, Force::default(), stop_when_ready)
}

/// Like `run_to_the_end`, running the steps of `force` even when they are up to date.
fn run_forcing(fx: &Fixture, force: Force, stop_when_ready: bool) -> (bool, Seen) {
    let running = start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], force).unwrap();
    let stopper = running.stopper();
    let mut seen = Seen::default();
    let all_succeeded = running.wait(|event| {
        if stop_when_ready && matches!(event, UpEvent::Output { line: "ready", .. }) {
            stopper.stop();
        }
        seen.record(event);
    });
    (all_succeeded, seen)
}

fn start_error(fx: &Fixture, repos: &[&str]) -> Error {
    start_forcing_error(fx, repos, Force::default())
}

fn start_forcing_error(fx: &Fixture, repos: &[&str], force: Force) -> Error {
    start_workspace(&fx.home(), &fx.project(), WORKSPACE, repos, force)
        .err()
        .unwrap()
}

fn is_running(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// The process whose pid is in `pid_file` is gone, at the latest a moment from now.
fn assert_stopped(pid_file: &Path) {
    let pid = fs::read_to_string(pid_file).unwrap().trim().to_string();
    let deadline = Instant::now() + Duration::from_secs(5);
    while is_running(&pid) {
        assert!(Instant::now() < deadline, "process {pid} is still running");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_warning_is_an_event_with_its_message() {
    let warning = UpEvent::Warning {
        message: "/logs/run.json: Permission denied",
    };

    assert_eq!(
        serde_json::to_value(warning).unwrap(),
        serde_json::json!({"event": "warning", "message": "/logs/run.json: Permission denied"})
    );
}

#[test]
fn up_runs_each_command_in_its_checkout_and_reports_output_and_exit() {
    let fx = workspace_with_commands(&[
        (
            "frontend",
            Some(r#"echo "out in $(basename "$PWD")"; echo err >&2"#),
        ),
        ("backend", Some("pwd -P")),
        ("docs", None),
    ]);

    let running =
        start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default()).unwrap();
    let started: Vec<&str> = running.started().collect();
    assert_eq!(started, ["frontend", "backend"]);
    let mut seen = Seen::default();
    let all_succeeded = running.wait(|event| seen.record(event));

    assert!(all_succeeded);
    assert_eq!(
        seen.lines_of("frontend"),
        [
            r#"$ echo "out in $(basename "$PWD")"; echo err >&2"#,
            "out in frontend",
            "err"
        ]
    );
    let backend = checkout(&fx, "backend").canonicalize().unwrap();
    assert_eq!(seen.printed_by("backend"), [backend.to_str().unwrap()]);
    assert!(seen.exit_of("frontend").success());
    assert!(seen.exit_of("backend").success());
    assert!(seen.lines_of("docs").is_empty());
    assert_eq!(seen.exits.len(), 2);
}

#[test]
fn up_runs_the_command_of_the_workspace_instead_of_the_one_of_the_repo() {
    let fx = workspace_with_commands(&[("frontend", Some("echo from the repo"))]);
    fx.registry()
        .update_project(PROJECT, |project| {
            project.set_workspace_run(WORKSPACE, "frontend", Some("echo from the workspace"))
        })
        .unwrap();

    let (_, seen) = run_to_the_end(&fx, false);

    assert_eq!(seen.printed_by("frontend"), ["from the workspace"]);
}

#[test]
fn up_starts_only_the_repos_it_is_given_by_key_or_alias() {
    let fx = workspace_with_commands(&[
        ("frontend", Some("echo web")),
        ("backend", Some("echo api")),
        ("agent", Some("echo agent")),
    ]);
    fx.registry()
        .update_project(PROJECT, |project| project.set_alias("backend", "api"))
        .unwrap();

    let running = start_workspace(
        &fx.home(),
        &fx.project(),
        WORKSPACE,
        &["api", "frontend"],
        Force::default(),
    )
    .unwrap();
    let started: Vec<String> = running.started().map(str::to_string).collect();
    let mut seen = Seen::default();
    running.wait(|event| seen.record(event));

    assert_eq!(started, ["frontend", "backend"]);
    assert_eq!(seen.exits.len(), 2);
    assert!(seen.lines_of("agent").is_empty());
}

#[test]
fn a_repo_given_to_up_must_exist_and_have_a_run_command() {
    let fx = workspace_with_commands(&[("frontend", Some("echo web")), ("docs", None)]);

    let err = start_error(&fx, &["frontend", "docs"]);
    assert!(
        matches!(&err, Error::NoRunCommand(repo) if repo == "docs"),
        "{err:?}"
    );
    assert!(
        err.to_string().contains("octok repo set docs --run"),
        "{err}"
    );

    let err = start_error(&fx, &["nope"]);
    assert!(matches!(err, Error::RepoNotFound(_)), "{err:?}");
}

#[test]
fn a_failing_command_is_reported_and_does_not_stop_the_others() {
    let fx = workspace_with_commands(&[
        ("frontend", Some("exit 3")),
        ("backend", Some("sleep 1; echo still here")),
    ]);

    let (all_succeeded, seen) = run_to_the_end(&fx, false);

    assert!(!all_succeeded);
    assert_eq!(seen.exit_of("frontend").code(), Some(3));
    assert_eq!(seen.printed_by("backend"), ["still here"]);
    assert!(seen.exit_of("backend").success());
}

#[test]
fn setup_runs_before_the_first_run_and_again_only_when_it_changes() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_setup(&fx, "frontend", "echo installed >> setup.log");
    let setups = || fs::read_to_string(checkout(&fx, "frontend").join("setup.log")).unwrap();

    let (all_succeeded, seen) = run_to_the_end(&fx, false);
    assert!(all_succeeded);
    assert_eq!(
        seen.lines_of("frontend"),
        ["$ echo installed >> setup.log", "$ echo run", "run"]
    );

    let (_, seen) = run_to_the_end(&fx, false);
    assert_eq!(seen.lines_of("frontend"), ["$ echo run", "run"]);
    assert_eq!(setups(), "installed\n");

    set_setup(&fx, "frontend", "echo installed again >> setup.log");
    run_to_the_end(&fx, false);
    assert_eq!(setups(), "installed\ninstalled again\n");
}

#[test]
fn a_failing_setup_keeps_the_repo_from_running_and_is_tried_again() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_setup(&fx, "frontend", "echo try >> tries.log; exit 4");

    let (all_succeeded, seen) = run_to_the_end(&fx, false);
    assert!(!all_succeeded);
    assert_eq!(seen.exit_of("frontend").code(), Some(4));
    assert!(seen.printed_by("frontend").is_empty());

    run_to_the_end(&fx, false);
    let tries = fs::read_to_string(checkout(&fx, "frontend").join("tries.log")).unwrap();
    assert_eq!(tries, "try\ntry\n");
}

/// Adds a line to `../builds.log`, out of the checkout so that its inputs stay the same.
const BUILD: &str = "echo built >> ../builds.log";

/// Lines of the file `name` next to the checkouts, 0 when it is not there.
fn count(fx: &Fixture, name: &str) -> usize {
    let path = fx.workspace_dir(WORKSPACE).join(name);
    fs::read_to_string(path).map_or(0, |text| text.lines().count())
}

fn commit_file(dir: &Path, name: &str, content: &str) {
    fs::write(dir.join(name), content).unwrap();
    git(dir, &["add", name]);
    commit_here(dir, name);
}

#[test]
fn build_runs_after_the_setup_and_before_the_run() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_setup(&fx, "frontend", "echo setup");
    set_build(&fx, "frontend", "echo build", &[], None);

    let (all_succeeded, seen) = run_to_the_end(&fx, false);

    assert!(all_succeeded, "{:?}", seen.lines);
    assert_eq!(
        seen.lines_of("frontend"),
        [
            "$ echo setup",
            "setup",
            "$ echo build",
            "build",
            "$ echo run",
            "run"
        ]
    );
}

#[test]
fn a_build_without_inputs_or_check_runs_at_every_start() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_build(&fx, "frontend", BUILD, &[], None);

    run_to_the_end(&fx, false);
    run_to_the_end(&fx, false);

    assert_eq!(count(&fx, "builds.log"), 2);
}

#[test]
fn a_build_with_inputs_runs_again_only_when_a_file_it_reads_changes() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_build(&fx, "frontend", BUILD, &["."], None);
    let dir = checkout(&fx, "frontend");
    commit_file(&dir, "page.js", "v1");

    run_to_the_end(&fx, false);
    let (_, seen) = run_to_the_end(&fx, false);
    assert_eq!(seen.lines_of("frontend"), ["$ echo run", "run"]);
    assert_eq!(count(&fx, "builds.log"), 1);

    fs::write(dir.join("page.js"), "v2").unwrap();
    run_to_the_end(&fx, false);
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "builds.log"), 2, "a tracked file changed");

    fs::write(dir.join("new.js"), "new").unwrap();
    run_to_the_end(&fx, false);
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "builds.log"), 3, "an untracked file appeared");

    fs::remove_file(dir.join("page.js")).unwrap();
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "builds.log"), 4, "a tracked file was deleted");
}

#[test]
fn an_ignored_file_counts_only_when_it_is_an_input_itself() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_build(&fx, "frontend", BUILD, &[".", ".env"], None);
    let dir = checkout(&fx, "frontend");
    commit_file(&dir, ".gitignore", ".env\ncache/\n");
    run_to_the_end(&fx, false);

    fs::write(dir.join(".env"), "SECRET=1").unwrap();
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "builds.log"), 2, "the input .env changed");

    fs::create_dir(dir.join("cache")).unwrap();
    fs::write(dir.join("cache/data"), "data").unwrap();
    run_to_the_end(&fx, false);
    assert_eq!(
        count(&fx, "builds.log"),
        2,
        "an ignored file is not an input"
    );
}

#[test]
fn a_build_with_inputs_runs_again_when_its_env_or_its_text_changes() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_build(&fx, "frontend", BUILD, &["."], None);
    set_env(&fx, "frontend", &[("PORT", "9008")]);
    run_to_the_end(&fx, false);
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "builds.log"), 1);

    set_env(&fx, "frontend", &[("PORT", "9009")]);
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "builds.log"), 2, "the env changed");

    set_build(&fx, "frontend", &format!("{BUILD} # again"), &["."], None);
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "builds.log"), 3, "the build changed");
}

#[test]
fn the_saved_state_of_a_build_never_holds_an_env_value() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_build(&fx, "frontend", BUILD, &["."], None);
    set_env(&fx, "frontend", &[("TOKEN", "s3cret-value")]);
    run_to_the_end(&fx, false);

    let git_dir = git(
        &checkout(&fx, "frontend"),
        &["rev-parse", "--absolute-git-dir"],
    );
    let git_dir = PathBuf::from(git_dir.trim_end());
    let state = fs::read_to_string(git_dir.join("octok-build")).unwrap();
    assert!(state.starts_with(BUILD), "{state}");
    assert!(!state.contains("s3cret-value"), "{state}");
}

#[test]
fn a_failing_check_makes_the_build_due_and_is_not_run_when_it_is_due_already() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_build(
        &fx,
        "frontend",
        "touch ../built",
        &[],
        Some("test -e ../built"),
    );

    let (_, seen) = run_to_the_end(&fx, false);
    assert_eq!(
        seen.lines_of("frontend"),
        ["$ touch ../built", "$ echo run", "run"]
    );

    let (_, seen) = run_to_the_end(&fx, false);
    assert_eq!(
        seen.lines_of("frontend"),
        ["$ test -e ../built", "$ echo run", "run"]
    );

    fs::remove_file(fx.workspace_dir(WORKSPACE).join("built")).unwrap();
    let (all_succeeded, seen) = run_to_the_end(&fx, false);
    assert!(all_succeeded, "{:?}", seen.lines);
    assert_eq!(
        seen.lines_of("frontend"),
        [
            "$ test -e ../built",
            "$ touch ../built",
            "$ echo run",
            "run"
        ]
    );
}

#[test]
fn the_build_and_its_check_see_the_env_of_their_repo() {
    let fx = workspace_with_commands(&[("frontend", Some("true"))]);
    let check = r#"printf 'check %s\n' "$PORT"; exit 1"#;
    let build = r#"printf 'build %s\n' "$PORT""#;
    set_build(&fx, "frontend", build, &[], Some(check));
    set_env(&fx, "frontend", &[("PORT", "9008")]);
    run_to_the_end(&fx, false);

    let (_, seen) = run_to_the_end(&fx, false);

    assert_eq!(seen.printed_by("frontend"), ["check 9008", "build 9008"]);
}

#[test]
fn a_failing_build_keeps_the_repo_from_running_and_is_tried_again() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_build(
        &fx,
        "frontend",
        "echo try >> ../tries.log; exit 4",
        &["."],
        None,
    );

    let (all_succeeded, seen) = run_to_the_end(&fx, false);
    assert!(!all_succeeded);
    assert_eq!(seen.exit_of("frontend").code(), Some(4));
    assert!(seen.printed_by("frontend").is_empty());

    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "tries.log"), 2);
}

#[test]
fn a_build_that_failed_is_due_even_when_its_inputs_change_back() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    let build = format!("{BUILD}; test ! -e ../broken");
    set_build(&fx, "frontend", &build, &["."], None);
    let dir = checkout(&fx, "frontend");
    run_to_the_end(&fx, false);

    fs::write(fx.workspace_dir(WORKSPACE).join("broken"), "").unwrap();
    fs::write(dir.join("page.js"), "v2").unwrap();
    let (all_succeeded, _) = run_to_the_end(&fx, false);
    assert!(!all_succeeded);

    fs::remove_file(fx.workspace_dir(WORKSPACE).join("broken")).unwrap();
    fs::remove_file(dir.join("page.js")).unwrap();
    let (all_succeeded, _) = run_to_the_end(&fx, false);
    assert!(all_succeeded);
    assert_eq!(count(&fx, "builds.log"), 3);
}

#[test]
fn a_setup_that_ran_makes_the_build_run() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_setup(&fx, "frontend", "true");
    set_build(&fx, "frontend", BUILD, &["."], None);
    run_to_the_end(&fx, false);
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "builds.log"), 1);

    set_setup(&fx, "frontend", "true # again");
    run_to_the_end(&fx, false);

    assert_eq!(count(&fx, "builds.log"), 2);
}

#[test]
fn force_runs_the_setup_or_the_build_even_when_they_are_up_to_date() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_setup(&fx, "frontend", "echo installed >> ../setups.log");
    set_build(&fx, "frontend", BUILD, &["."], Some("true"));
    run_to_the_end(&fx, false);

    let build = Force {
        build: true,
        ..Force::default()
    };
    let (_, seen) = run_forcing(&fx, build, false);
    assert_eq!(
        seen.lines_of("frontend"),
        [&format!("$ {BUILD}"), "$ echo run", "run"]
    );
    assert_eq!((count(&fx, "setups.log"), count(&fx, "builds.log")), (1, 2));

    let setup = Force {
        setup: true,
        ..Force::default()
    };
    run_forcing(&fx, setup, false);
    assert_eq!((count(&fx, "setups.log"), count(&fx, "builds.log")), (2, 3));
}

#[test]
fn forcing_a_step_that_no_repo_to_start_has_starts_nothing() {
    let fx = workspace_with_commands(&[
        ("frontend", Some("echo started > started")),
        ("backend", Some("echo started > started")),
    ]);
    set_build(&fx, "frontend", "true", &[], None);
    let (build, setup) = (
        Force {
            build: true,
            ..Force::default()
        },
        Force {
            setup: true,
            ..Force::default()
        },
    );

    let err = start_forcing_error(&fx, &["backend"], build);
    assert!(
        matches!(&err, Error::NothingToForce { step: "build", .. }),
        "{err:?}"
    );
    let err = start_forcing_error(&fx, &[], setup);
    assert!(
        matches!(&err, Error::NothingToForce { step: "setup", .. }),
        "{err:?}"
    );
    assert!(
        err.to_string().contains("octok repo set <repo> --setup"),
        "{err}"
    );
    thread::sleep(Duration::from_millis(200));
    for repo in ["backend", "frontend"] {
        assert!(!checkout(&fx, repo).join("started").exists(), "{repo}");
    }
}

#[test]
fn stop_during_the_build_starts_nothing_after_it() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_build(&fx, "frontend", "echo ready; sleep 300", &[], None);

    let (all_succeeded, seen) = run_to_the_end(&fx, true);

    assert!(!all_succeeded);
    assert_eq!(seen.printed_by("frontend"), ["ready"]);
}

#[test]
fn a_step_stopped_before_its_end_is_due_again_even_when_it_exits_well() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    let stopped_well = "trap 'exit 0' TERM; echo ready; sleep 300 & wait";
    set_build(&fx, "frontend", stopped_well, &["."], None);

    run_to_the_end(&fx, true);
    let (_, seen) = run_to_the_end(&fx, true);
    assert_eq!(seen.printed_by("frontend"), ["ready"], "the build");

    set_setup(&fx, "frontend", stopped_well);
    run_to_the_end(&fx, true);
    let (_, seen) = run_to_the_end(&fx, true);
    assert_eq!(
        seen.lines_of("frontend"),
        [&format!("$ {stopped_well}"), "ready"],
        "the setup"
    );
}

#[test]
fn an_unreadable_input_does_not_hide_a_change_to_the_others() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_build(&fx, "frontend", BUILD, &["."], None);
    let dir = checkout(&fx, "frontend");
    fs::write(dir.join("a.key"), "key").unwrap();
    fs::set_permissions(dir.join("a.key"), fs::Permissions::from_mode(0o000)).unwrap();
    fs::write(dir.join("b.js"), "v1").unwrap();
    run_to_the_end(&fx, false);

    fs::write(dir.join("b.js"), "v2").unwrap();
    run_to_the_end(&fx, false);

    assert_eq!(count(&fx, "builds.log"), 2);
}

#[test]
fn stop_during_the_check_starts_nothing_after_it() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_build(&fx, "frontend", BUILD, &[], Some("echo ready; sleep 300"));
    run_to_the_end(&fx, false);

    let (all_succeeded, seen) = run_to_the_end(&fx, true);

    assert!(!all_succeeded);
    assert_eq!(
        seen.lines_of("frontend"),
        ["$ echo ready; sleep 300", "ready"]
    );
    assert_eq!(count(&fx, "builds.log"), 1);
}

#[test]
fn a_setup_with_inputs_runs_again_when_an_input_changes() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_setup(&fx, "frontend", "echo installed >> ../setups.log");
    set_setup_inputs(&fx, "frontend", &["deps.lock"]);
    let dir = checkout(&fx, "frontend");
    run_to_the_end(&fx, false);
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "setups.log"), 1);

    fs::write(dir.join("deps.lock"), "v1").unwrap();
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "setups.log"), 2, "the input changed");

    fs::write(dir.join("other.txt"), "other").unwrap();
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "setups.log"), 2, "not an input");
}

#[test]
fn inputs_count_whatever_characters_their_names_have() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_build(&fx, "frontend", BUILD, &["docs ü", "my secret.env"], None);
    let dir = checkout(&fx, "frontend");
    fs::write(dir.join(".gitignore"), "my secret.env\n").unwrap();
    fs::create_dir(dir.join("docs ü")).unwrap();
    let names = ["naïve file.md", r#""quoted" \ name.md"#];
    for name in names {
        fs::write(dir.join("docs ü").join(name), "v1").unwrap();
    }
    run_to_the_end(&fx, false);
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "builds.log"), 1);

    for (changed, name) in names.iter().enumerate() {
        fs::write(dir.join("docs ü").join(name), "v2").unwrap();
        run_to_the_end(&fx, false);
        assert_eq!(count(&fx, "builds.log"), changed + 2, "{name}");
    }
    fs::write(dir.join("my secret.env"), "SECRET=1").unwrap();
    run_to_the_end(&fx, false);
    run_to_the_end(&fx, false);
    assert_eq!(count(&fx, "builds.log"), 4);
}

#[test]
fn a_setup_marker_of_an_earlier_octok_counts_as_up_to_date() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    let setup = "echo installed >> ../setups.log";
    set_setup(&fx, "frontend", setup);
    let git_dir = git(
        &checkout(&fx, "frontend"),
        &["rev-parse", "--absolute-git-dir"],
    );
    fs::write(
        Path::new(&git_dir).join("octok-setup"),
        format!("{setup}\n"),
    )
    .unwrap();

    let (_, seen) = run_to_the_end(&fx, false);

    assert_eq!(seen.lines_of("frontend"), ["$ echo run", "run"]);
    assert_eq!(count(&fx, "setups.log"), 0);
}

#[test]
fn stop_ends_every_command_and_the_processes_it_started() {
    let fx = workspace_with_commands(&[
        ("frontend", Some(SLEEP_IN_BACKGROUND)),
        ("backend", Some("sleep 300")),
    ]);
    let started = Instant::now();

    let (all_succeeded, seen) = run_to_the_end(&fx, true);

    assert!(!all_succeeded);
    assert!(!seen.exit_of("frontend").success());
    assert!(!seen.exit_of("backend").success());
    assert!(started.elapsed() < Duration::from_secs(8), "stop was slow");
    assert_stopped(&checkout(&fx, "frontend").join("sleep.pid"));
}

#[test]
fn stop_during_the_setup_does_not_start_the_run_command() {
    let fx = workspace_with_commands(&[("frontend", Some("echo run"))]);
    set_setup(&fx, "frontend", "echo ready; sleep 300");

    let (all_succeeded, seen) = run_to_the_end(&fx, true);

    assert!(!all_succeeded);
    assert_eq!(seen.printed_by("frontend"), ["ready"]);
}

#[test]
fn a_command_that_ignores_the_stop_is_killed_after_ten_seconds() {
    let ignore_the_stop =
        "trap '' TERM; echo $$ > shell.pid; echo ready; while :; do sleep 1; done";
    let fx = workspace_with_commands(&[("frontend", Some(ignore_the_stop))]);
    let started = Instant::now();

    let (all_succeeded, seen) = run_to_the_end(&fx, true);

    assert!(!all_succeeded);
    assert_eq!(seen.exit_of("frontend").signal(), Some(9));
    assert!(
        started.elapsed() >= Duration::from_secs(9),
        "killed too soon"
    );
    assert_stopped(&checkout(&fx, "frontend").join("shell.pid"));
}

#[test]
fn dropping_a_running_workspace_stops_its_commands() {
    let fx = workspace_with_commands(&[("frontend", Some(SLEEP_IN_BACKGROUND))]);
    let pid_file = checkout(&fx, "frontend").join("sleep.pid");

    let running =
        start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default()).unwrap();
    while !pid_file.exists() {
        thread::sleep(Duration::from_millis(20));
    }
    drop(running);

    assert_stopped(&pid_file);
}

#[test]
fn up_is_refused_for_a_workspace_that_does_not_exist() {
    let fx = workspace_with_commands(&[("frontend", Some("echo hi"))]);

    let err = start_workspace(
        &fx.home(),
        &fx.project(),
        "feat-other",
        &[],
        Force::default(),
    )
    .err()
    .unwrap();

    assert!(
        matches!(&err, Error::WorkspaceNotFound(name) if name == "feat-other"),
        "{err:?}"
    );
}

#[test]
fn up_is_refused_when_no_repo_has_a_run_command() {
    let fx = workspace_with_commands(&[("frontend", None)]);

    let err = start_error(&fx, &[]);

    assert!(matches!(err, Error::NothingToRun(_)), "{err:?}");
    assert!(err.to_string().contains("octok repo set"), "{err}");
}

#[test]
fn up_starts_nothing_when_a_repo_to_run_has_no_worktree() {
    let fx = workspace_with_commands(&[("frontend", Some("echo started > started"))]);
    let late = NewRepo {
        url: &fx.remote("backend"),
        ..Default::default()
    };
    register_repo(
        &fx.registry(),
        PROJECT,
        &late,
        refuse_missing_base,
        keep_project_base,
    )
    .unwrap();
    fx.registry()
        .update_project(PROJECT, |project| {
            project.set_repo_run("backend", Some("echo hi"))
        })
        .unwrap();

    let err = start_error(&fx, &[]);

    assert!(
        matches!(&err, Error::NoWorktree { repo, .. } if repo == "backend"),
        "{err:?}"
    );
    assert!(!checkout(&fx, "frontend").join("started").exists());
}

pub(super) fn set_env(fx: &Fixture, repo: &str, values: &[(&str, &str)]) {
    fx.registry()
        .update_project(PROJECT, |project| {
            values
                .iter()
                .try_for_each(|(name, value)| project.set_repo_env(repo, name, Some(value)))
        })
        .unwrap();
}

#[test]
fn setup_and_run_see_the_env_of_their_repo() {
    let fx = workspace_with_commands(&[("backend", Some(r#"printf '%s\n' "$PORT""#))]);
    set_setup(&fx, "backend", r#"printf '%s\n' "$PORT" > setup.out"#);
    set_env(&fx, "backend", &[("PORT", "9008")]);

    let (all_succeeded, seen) = run_to_the_end(&fx, false);

    assert!(all_succeeded, "{:?}", seen.lines);
    assert_eq!(seen.printed_by("backend"), ["9008"]);
    let setup_out = fs::read_to_string(checkout(&fx, "backend").join("setup.out")).unwrap();
    assert_eq!(setup_out, "9008\n");
}

#[test]
fn the_env_of_the_workspace_wins_and_other_repos_are_read() {
    let fx = workspace_with_commands(&[
        ("backend", Some(r#"printf 'port=%s\n' "$PORT""#)),
        ("frontend", Some(r#"printf 'api=%s\n' "$API""#)),
    ]);
    set_env(&fx, "backend", &[("PORT", "9008")]);
    set_env(
        &fx,
        "frontend",
        &[("API", "http://localhost:{{repos.backend.env.PORT}}")],
    );
    fx.registry()
        .update_project(PROJECT, |project| {
            project.set_workspace_env(WORKSPACE, "backend", "PORT", Some("9009"))
        })
        .unwrap();

    let (all_succeeded, seen) = run_to_the_end(&fx, false);

    assert!(all_succeeded, "{:?}", seen.lines);
    assert_eq!(seen.printed_by("backend"), ["port=9009"]);
    assert_eq!(seen.printed_by("frontend"), ["api=http://localhost:9009"]);
}

#[test]
fn values_reach_the_command_unchanged() {
    let value = r#"a b 'c' "d" $HOME ; e=f \n {x}"#;
    let fx = workspace_with_commands(&[("backend", Some(r#"printf '%s\n' "$VALUE""#))]);
    set_env(&fx, "backend", &[("VALUE", value), ("EMPTY", "")]);

    let (all_succeeded, seen) = run_to_the_end(&fx, false);

    assert!(all_succeeded, "{:?}", seen.lines);
    assert_eq!(seen.printed_by("backend"), [value]);
}

#[test]
fn env_names_of_the_supervisor_do_not_change_it() {
    let fx = workspace_with_commands(&[("backend", Some(r#"printf '%s\n' "$stopping$status""#))]);
    set_setup(&fx, "backend", "true");
    set_setup_inputs(&fx, "backend", &["."]);
    set_build(&fx, "backend", "true", &["."], Some("true"));
    let names = [
        "dir",
        "run",
        "setup",
        "setup_inputs",
        "setup_check",
        "setup_forced",
        "build",
        "build_inputs",
        "build_check",
        "build_forced",
        "step_marker",
        "step_command",
        "step_inputs",
        "step_check",
        "step_due",
        "step_state",
        "step_ran",
        "inputs",
        "files",
        "path",
        "file",
        "silence",
        "stopping",
        "signaled",
        "status",
        "command",
        "marker",
        "beats",
        "quiet",
        "seen",
        "now",
        "assignment",
        "terminal",
        "scratch",
        "at_terminal",
    ];
    let values: Vec<(&str, &str)> = names.iter().map(|name| (*name, "7")).collect();
    set_env(&fx, "backend", &values);

    run_to_the_end(&fx, false);
    let (all_succeeded, seen) = run_to_the_end(&fx, false);

    assert!(all_succeeded, "{:?}", seen.lines);
    assert_eq!(
        seen.lines_of("backend")[..2],
        ["$ true", "$ printf '%s\\n' \"$stopping$status\""]
    );
    assert_eq!(seen.printed_by("backend"), ["77"]);
    assert!(seen.exit_of("backend").success());
}

#[test]
fn an_undefined_variable_starts_nothing() {
    let fx = workspace_with_commands(&[
        ("backend", Some("echo started > started")),
        ("frontend", Some("echo started > started")),
    ]);
    set_env(&fx, "frontend", &[("API", "{{repos.backend.env.PORT}}")]);

    let err = start_error(&fx, &[]);

    assert!(
        matches!(&err, Error::UndefinedVariable { repo, .. } if repo == "frontend"),
        "{err:?}"
    );
    thread::sleep(Duration::from_millis(200));
    for repo in ["backend", "frontend"] {
        assert!(!checkout(&fx, repo).join("started").exists(), "{repo}");
    }
}
