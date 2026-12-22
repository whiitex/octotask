use std::fs::{self, File};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use octotask_core::{Force, start_workspace};
use serde_json::json;

use crate::up::{Seen, WORKSPACE, checkout, workspace_with_commands};
use crate::{Fixture, PROJECT, git, permissions_are_enforced};

/// The workspace with the repo `api`, which runs `run` and writes its logs to `logs`.
fn api_with_logs(run: &str, logs: &[&str]) -> Fixture {
    let fx = workspace_with_commands(&[("api", Some(run))]);
    fx.registry()
        .update_project(PROJECT, |project| {
            logs.iter()
                .try_for_each(|path| project.add_repo_log("api", path))
        })
        .unwrap();
    fx
}

/// Runs the workspace to the end and returns its run folder and what it reported.
fn run(fx: &Fixture) -> (PathBuf, Seen) {
    let running =
        start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default()).unwrap();
    let dir = running.logs().to_path_buf();
    let mut seen = Seen::default();
    running.wait(|event| seen.record(event));
    (dir, seen)
}

fn files(run: &Path) -> PathBuf {
    run.join("repos/api/files")
}

/// A file of the checkout that was last written a minute before the run.
fn write_before_the_run(fx: &Fixture, path: &str, text: &str) {
    let path = checkout(fx, "api").join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    let a_minute_ago = SystemTime::now() - Duration::from_secs(60);
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(a_minute_ago)
        .unwrap();
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

#[test]
fn a_file_written_during_the_run_is_copied() {
    let fx = api_with_logs(
        "mkdir -p logs/tools && echo call > logs/tools/a.log",
        &["logs"],
    );

    let (run, seen) = run(&fx);

    assert_eq!(read(&files(&run).join("logs/tools/a.log")), "call\n");
    assert!(seen.warnings.is_empty(), "{:?}", seen.warnings);
}

#[test]
fn a_file_written_right_at_the_start_is_copied() {
    let fx = api_with_logs("echo call > server.log", &["server.log"]);

    let (run, _) = run(&fx);

    assert_eq!(read(&files(&run).join("server.log")), "call\n");
    let git_dir = git(&checkout(&fx, "api"), &["rev-parse", "--absolute-git-dir"]);
    let marker = Path::new(&git_dir).join("octok-logs-since");
    assert!(marker.is_file());
    assert!(!marker.with_extension("tick").exists());
}

#[test]
fn a_file_older_than_the_run_is_not_copied() {
    let fx = api_with_logs("echo new > logs/new.log", &["logs"]);
    write_before_the_run(&fx, "logs/old.log", "old\n");

    let (run, _) = run(&fx);

    assert_eq!(read(&files(&run).join("logs/new.log")), "new\n");
    assert!(!files(&run).join("logs/old.log").exists());
}

#[test]
fn a_file_changed_during_the_run_is_copied_again() {
    let fx = api_with_logs("echo appended >> logs/old.log", &["logs"]);
    write_before_the_run(&fx, "logs/old.log", "old\n");

    let (run, _) = run(&fx);

    assert_eq!(read(&files(&run).join("logs/old.log")), "old\nappended\n");
}

#[test]
fn a_log_path_that_does_not_exist_is_not_an_error() {
    let fx = api_with_logs("exit 3", &["nope"]);

    let (run, seen) = run(&fx);

    assert!(seen.warnings.is_empty(), "{:?}", seen.warnings);
    assert_eq!(seen.exit_of("api").code(), Some(3));
    assert!(!files(&run).exists());
}

#[test]
fn a_single_file_and_a_path_with_a_space_or_a_dash_are_copied() {
    let fx = api_with_logs(
        r#"echo server > server.log; mkdir -p "my logs" && echo mine > "my logs/m.log"; echo odd > ./-odd; echo other > other.log"#,
        &["server.log", "my logs", "-odd"],
    );

    let (run, seen) = run(&fx);

    assert!(seen.warnings.is_empty(), "{:?}", seen.warnings);
    assert_eq!(read(&files(&run).join("server.log")), "server\n");
    assert_eq!(read(&files(&run).join("my logs/m.log")), "mine\n");
    assert_eq!(read(&files(&run).join("-odd")), "odd\n");
    assert!(!files(&run).join("other.log").exists());
}

#[test]
fn a_log_path_that_is_a_symbolic_link_is_followed() {
    let fx = api_with_logs("echo call > logs/a.log", &["logs"]);
    let outside = fx.tmp.path().join("outside logs");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, checkout(&fx, "api").join("logs")).unwrap();

    let (run, seen) = run(&fx);

    assert!(seen.warnings.is_empty(), "{:?}", seen.warnings);
    assert_eq!(read(&files(&run).join("logs/a.log")), "call\n");
    let copied_logs = fs::symlink_metadata(files(&run).join("logs")).unwrap();
    assert!(copied_logs.is_dir());
}

#[test]
fn a_log_path_that_is_a_link_to_a_file_is_copied_as_its_content() {
    let fx = api_with_logs("echo call > server.log", &["server.log"]);
    let outside = fx.tmp.path().join("outside.log");
    fs::write(&outside, "").unwrap();
    symlink(&outside, checkout(&fx, "api").join("server.log")).unwrap();

    let (run, seen) = run(&fx);

    assert!(seen.warnings.is_empty(), "{:?}", seen.warnings);
    let copied = files(&run).join("server.log");
    assert!(fs::symlink_metadata(&copied).unwrap().is_file());
    assert_eq!(read(&copied), "call\n");
}

#[test]
fn a_file_whose_name_holds_a_newline_is_copied_under_its_name() {
    let fx = api_with_logs(
        r#"echo call > "logs/a
b.log""#,
        &["logs"],
    );
    write_before_the_run(&fx, "logs/old.log", "old\n");
    write_before_the_run(&fx, "b.log", "outside the log paths\n");

    let (run, seen) = run(&fx);

    assert!(seen.warnings.is_empty(), "{:?}", seen.warnings);
    assert_eq!(read(&files(&run).join("logs/a\nb.log")), "call\n");
    assert!(!files(&run).join("b.log").exists());
}

#[test]
fn the_files_that_can_be_read_are_copied_when_one_folder_cannot() {
    if !permissions_are_enforced() {
        return;
    }
    let fx = api_with_logs(
        "echo call > logs/a.log; echo up > server.log",
        &["logs", "server.log"],
    );
    let secret = checkout(&fx, "api").join("logs/secret");
    fs::create_dir_all(&secret).unwrap();
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();

    let (run, seen) = run(&fx);

    fs::set_permissions(&secret, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(read(&files(&run).join("logs/a.log")), "call\n");
    assert_eq!(read(&files(&run).join("server.log")), "up\n");
    assert_eq!(seen.warnings.len(), 1, "{:?}", seen.warnings);
    assert!(
        seen.warnings[0].starts_with("cannot copy the logs of `api`: "),
        "{}",
        seen.warnings[0]
    );
}

#[test]
fn files_are_copied_while_the_repo_still_runs() {
    let fx = api_with_logs(
        "mkdir -p logs && echo early > logs/a.log && sleep 300",
        &["logs"],
    );
    let running =
        start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default()).unwrap();
    let copied = files(running.logs()).join("logs/a.log");
    let stopper = running.stopper();

    let watcher = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !copied.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(100));
        }
        let copied_while_running = copied.exists();
        stopper.stop();
        copied_while_running
    });
    running.wait(|_| {});

    assert!(watcher.join().unwrap(), "not copied within 15 seconds");
}

#[test]
fn a_copy_that_fails_warns_once_and_changes_nothing() {
    // Ends only once the test has made the copy fail, so the last copy comes after.
    let fx = api_with_logs(
        "mkdir -p logs && echo call > logs/a.log; until [ -e go ]; do sleep 0.1; done; exit 3",
        &["logs"],
    );
    let running =
        start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default()).unwrap();
    fs::write(files(running.logs()), "not a folder").unwrap();
    fs::write(checkout(&fx, "api").join("go"), "").unwrap();
    let mut seen = Seen::default();

    running.wait(|event| seen.record(event));

    assert_eq!(seen.warnings.len(), 1, "{:?}", seen.warnings);
    assert!(
        seen.warnings[0].starts_with("cannot copy the logs of `api`: "),
        "{}",
        seen.warnings[0]
    );
    assert_eq!(seen.exit_of("api").code(), Some(3));
}

#[test]
fn run_json_lists_the_log_paths() {
    let fx = api_with_logs("echo hi", &["logs", "server.log"]);

    let (run, _) = run(&fx);

    let summary: serde_json::Value = serde_json::from_str(&read(&run.join("run.json"))).unwrap();
    assert_eq!(summary["repos"][0]["logs"], json!(["logs", "server.log"]));
}
