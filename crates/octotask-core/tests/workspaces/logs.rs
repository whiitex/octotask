use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use octotask_core::{Error, Outcome, RunState, UpEvent, find_run, start_workspace};
use serde_json::Value;

use super::up::{
    SLEEP_IN_BACKGROUND, Seen, WORKSPACE, checkout, run_to_the_end, set_env, set_setup,
    workspace_with_commands,
};
use super::{Fixture, PROJECT, head};

fn workspace_logs(fx: &Fixture) -> PathBuf {
    fx.home_dir().join("logs").join(PROJECT).join(WORKSPACE)
}

/// The folder of the last run, as `latest` points at it.
fn last_run(fx: &Fixture) -> PathBuf {
    let latest = workspace_logs(fx).join("latest");
    workspace_logs(fx).join(fs::read_link(latest).unwrap())
}

fn run_json(run: &Path) -> Value {
    let raw = fs::read_to_string(run.join("run.json")).unwrap();
    assert_eq!(raw.lines().count(), 1, "{raw}");
    assert!(raw.ends_with('\n'), "{raw:?}");
    serde_json::from_str(&raw).unwrap()
}

fn terminal_log(run: &Path, repo: &str) -> String {
    fs::read_to_string(run.join("repos").join(repo).join("terminal.log")).unwrap()
}

/// Run ids in the order they were started: the time, then the `-N` suffix as a number.
fn in_start_order(mut ids: Vec<String>) -> Vec<String> {
    ids.sort_by_key(|id| {
        let (time, suffix) = match id.rsplit_once('-') {
            Some((time, suffix)) if time.contains('-') => {
                (time.to_string(), suffix.parse().unwrap())
            }
            _ => (id.clone(), 1),
        };
        (time, suffix)
    });
    ids
}

/// Names of the run folders of the workspace, `latest` left out.
fn run_ids(fx: &Fixture) -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(workspace_logs(fx))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "latest")
        .collect();
    ids.sort();
    ids
}

/// Runs the workspace to the end and returns the id of its run.
fn one_run(fx: &Fixture) -> String {
    one_run_of(fx, &[])
}

/// Runs these repos of the workspace to the end and returns the id of their run.
fn one_run_of(fx: &Fixture, repos: &[&str]) -> String {
    let running = start_workspace(&fx.home(), &fx.project(), WORKSPACE, repos).unwrap();
    let id = file_name(running.logs());
    running.wait(|_| {});
    id
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_str().unwrap().to_string()
}

/// `HH:MM:SS.mmm <label> | <line>`, split into the label and the line.
fn timeline_entry(entry: &str) -> (&str, &str) {
    let (time, rest) = entry.split_at(12);
    let digits = [0, 1, 3, 4, 6, 7, 9, 10, 11];
    for (index, char) in time.char_indices() {
        let expected_digit = digits.contains(&index);
        assert_eq!(char.is_ascii_digit(), expected_digit, "{entry}");
    }
    assert_eq!(&time[2..3], ":", "{entry}");
    assert_eq!(&time[8..9], ".", "{entry}");
    let rest = rest.strip_prefix(' ').unwrap();
    rest.split_once(" | ").unwrap()
}

/// A time such as `2026-11-29T14:57:42+01:00`.
fn assert_rfc3339_in_seconds(value: &Value) {
    let time = value
        .as_str()
        .unwrap_or_else(|| panic!("not a time: {value}"));
    assert_eq!(time.len(), 25, "{time}");
    assert_eq!(&time[10..11], "T", "{time}");
    assert!(matches!(&time[19..20], "+" | "-"), "{time}");
}

#[test]
fn a_run_writes_what_each_repo_printed_and_how_it_ended() {
    let fx = workspace_with_commands(&[
        ("api", Some("echo hello; exit 3")),
        ("web", Some("echo hi")),
    ]);

    let running = start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[]).unwrap();
    let run = running.logs().to_path_buf();
    running.wait(|_| {});

    assert_eq!(run.parent().unwrap(), workspace_logs(&fx));
    assert_eq!(
        terminal_log(&run, "api"),
        "$ echo hello; exit 3\nhello\nended (exit status: 3)\n"
    );
    assert!(terminal_log(&run, "web").ends_with("hi\nended (exit status: 0)\n"));
    let timeline = fs::read_to_string(run.join("timeline.log")).unwrap();
    let entries: Vec<(&str, &str)> = timeline.lines().map(timeline_entry).collect();
    let of = |label| -> Vec<&str> {
        let lines = entries.iter().filter(|(owner, _)| *owner == label);
        lines.map(|(_, line)| *line).collect()
    };
    assert_eq!(
        of("api"),
        ["$ echo hello; exit 3", "hello", "ended (exit status: 3)"]
    );
    assert_eq!(of("web"), ["$ echo hi", "hi", "ended (exit status: 0)"]);
    assert_eq!(entries.len(), 6, "{timeline}");

    let summary = run_json(&run);
    assert_eq!(summary["schema"], 1);
    assert_eq!(summary["run"], file_name(&run));
    assert_eq!(summary["project"], PROJECT);
    assert_eq!(summary["workspace"], WORKSPACE);
    assert_rfc3339_in_seconds(&summary["started"]);
    assert_rfc3339_in_seconds(&summary["ended"]);
    assert_eq!(summary["stopped"], Value::Null);
    let repos = summary["repos"].as_array().unwrap();
    for (repo, (key, outcome, code)) in repos
        .iter()
        .zip([("api", "failed", 3), ("web", "succeeded", 0)])
    {
        assert_eq!(repo["key"], key);
        assert_eq!(repo["alias"], Value::Null);
        assert_eq!(repo["location"], "local");
        assert_eq!(repo["branch"], "feat/login");
        assert_eq!(repo["head"], head(&checkout(&fx, key), "HEAD"));
        assert_eq!(repo.get("commit"), None);
        assert_rfc3339_in_seconds(&repo["ended"]);
        assert_eq!(repo["outcome"], outcome);
        assert_eq!(repo["code"], code);
        assert_eq!(repo["signal"], Value::Null);
    }
    assert_eq!(repos.len(), 2);
}

#[test]
fn a_stopped_run_says_when_and_which_repos_were_stopped() {
    let fx = workspace_with_commands(&[("api", Some(SLEEP_IN_BACKGROUND))]);

    run_to_the_end(&fx, true);

    let run = last_run(&fx);
    let summary = run_json(&run);
    assert_rfc3339_in_seconds(&summary["stopped"]);
    assert_rfc3339_in_seconds(&summary["ended"]);
    assert_eq!(summary["repos"][0]["outcome"], "stopped");
    assert_eq!(terminal_log(&run, "api").lines().last(), Some("stopped"));
}

#[test]
fn run_json_never_holds_commands_or_env_values() {
    let fx = workspace_with_commands(&[("api", Some("echo s3cret-command"))]);
    set_setup(&fx, "api", "echo s3cret-command-setup");
    set_env(&fx, "api", &[("TOKEN", "s3cret-value")]);

    run_to_the_end(&fx, false);

    let raw = fs::read_to_string(last_run(&fx).join("run.json")).unwrap();
    assert!(!raw.contains("s3cret"), "{raw}");
}

#[test]
fn latest_points_at_the_last_run() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);

    one_run(&fx);
    let second = one_run(&fx);

    let latest = fs::read_link(workspace_logs(&fx).join("latest")).unwrap();
    assert_eq!(latest, Path::new(&second));
}

#[test]
fn only_the_ten_most_recent_runs_are_kept() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);

    let started: Vec<String> = (0..12).map(|_| one_run(&fx)).collect();

    assert_eq!(in_start_order(started.clone()), started);
    assert_eq!(in_start_order(run_ids(&fx)), started[2..]);
}

#[test]
fn a_run_suffix_is_compared_as_a_number() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);
    let old = "20260101-000000";
    let mut old_runs = vec![old.to_string()];
    old_runs.extend((2..=11).map(|suffix| format!("{old}-{suffix}")));
    for id in &old_runs {
        fs::create_dir_all(workspace_logs(&fx).join(id)).unwrap();
    }

    let new = one_run(&fx);

    let mut kept = old_runs[2..].to_vec();
    kept.push(new);
    assert_eq!(in_start_order(run_ids(&fx)), kept);
}

#[test]
fn a_live_run_is_never_deleted() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);
    let live = start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[]).unwrap();
    let live_run = live.logs().to_path_buf();

    for _ in 0..11 {
        one_run(&fx);
    }

    assert!(live_run.join("run.json").exists());
    assert_eq!(run_ids(&fx).len(), 11);
    drop(live);
}

#[test]
fn an_old_run_that_cannot_be_deleted_does_not_stop_the_next_start() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);
    let started: Vec<String> = (0..10).map(|_| one_run(&fx)).collect();
    let locked = workspace_logs(&fx).join(&started[0]).join("repos/api");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();

    let result = start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[]);

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    result.unwrap().wait(|_| {});
    assert!(locked.exists());
}

#[test]
fn a_log_folder_that_cannot_be_created_starts_nothing() {
    let fx = workspace_with_commands(&[("api", Some("touch started"))]);
    fs::write(fx.home_dir().join("logs"), "not a folder").unwrap();

    let result = start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[]);

    assert!(result.is_err());
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(!checkout(&fx, "api").join("started").exists());
}

#[test]
fn a_run_folder_deleted_meanwhile_gives_one_warning() {
    let fx = workspace_with_commands(&[
        ("api", Some(SLEEP_IN_BACKGROUND)),
        ("web", Some("sleep 300")),
    ]);
    let running = start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[]).unwrap();
    let run = running.logs().to_path_buf();
    let stopper = running.stopper();
    let mut seen = Seen::default();

    running.wait(|event| {
        if matches!(event, UpEvent::Output { line: "ready", .. }) {
            fs::remove_dir_all(&run).unwrap();
            stopper.stop();
        }
        seen.record(event);
    });

    assert_eq!(seen.warnings.len(), 1, "{:?}", seen.warnings);
    seen.exit_of("api");
    seen.exit_of("web");
}

#[test]
fn a_run_goes_on_being_written_after_a_failed_write() {
    let fx = workspace_with_commands(&[
        ("api", Some(SLEEP_IN_BACKGROUND)),
        ("web", Some("sleep 300")),
    ]);
    let running = start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[]).unwrap();
    let run = running.logs().to_path_buf();
    let stopper = running.stopper();
    let mut seen = Seen::default();
    let set_mode = |mode| fs::set_permissions(&run, fs::Permissions::from_mode(mode)).unwrap();

    // The stop cannot be written in `run.json`, and the ends after it can.
    running.wait(|event| {
        match event {
            UpEvent::Output { line: "ready", .. } => {
                set_mode(0o555);
                stopper.stop();
            }
            UpEvent::Warning { .. } => set_mode(0o755),
            _ => {}
        }
        seen.record(event);
    });

    assert_eq!(seen.warnings.len(), 1, "{:?}", seen.warnings);
    let found = find_run(&fx.home(), &fx.project(), WORKSPACE, None, None).unwrap();
    assert_eq!(found.state, RunState::Ended);
    assert!(found.summary.stopped.is_some());
    for repo in &found.summary.repos {
        assert_eq!(repo.outcome, Some(Outcome::Stopped), "{}", repo.key);
    }
}

#[test]
fn the_last_run_is_found_with_its_state() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);
    one_run(&fx);
    let last = one_run(&fx);

    let run = find_run(&fx.home(), &fx.project(), WORKSPACE, None, None).unwrap();

    assert_eq!(run.path, workspace_logs(&fx).join(&last));
    assert_eq!(run.state, RunState::Ended);
    assert_eq!(run.summary.run, last);
    assert_eq!(run.summary.workspace, WORKSPACE);
    assert_eq!(run.summary.repos.len(), 1);
    assert_eq!(run.summary.repos[0].key, "api");
    assert_eq!(run.summary.repos[0].outcome, Some(Outcome::Succeeded));
    assert_eq!(
        run.terminal_log("api"),
        run.path.join("repos/api/terminal.log")
    );
}

#[test]
fn a_run_in_progress_is_running_and_a_killed_one_is_interrupted() {
    let fx = workspace_with_commands(&[("api", Some("sleep 300"))]);
    let running = start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[]).unwrap();

    let live = find_run(&fx.home(), &fx.project(), WORKSPACE, None, None).unwrap();
    assert_eq!(live.state, RunState::Running);
    drop(running);

    // What octok leaves when it is killed: no `ended`, and a lock nobody holds.
    let killed = workspace_logs(&fx).join("20990101-000000");
    fs::create_dir(&killed).unwrap();
    fs::write(killed.join("run.lock"), "").unwrap();
    let mut summary = run_json(&live.path);
    summary["run"] = "20990101-000000".into();
    fs::write(killed.join("run.json"), summary.to_string()).unwrap();

    let run = find_run(&fx.home(), &fx.project(), WORKSPACE, None, None).unwrap();
    assert_eq!(run.path, killed);
    assert_eq!(run.state, RunState::Interrupted);
}

#[test]
fn a_probe_at_the_same_time_does_not_make_a_killed_run_running() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);
    one_run(&fx);
    // What octok leaves when it is killed: no `ended`, and a lock nobody holds.
    let killed = last_run(&fx);
    let mut summary = run_json(&killed);
    summary["ended"] = Value::Null;
    fs::write(killed.join("run.json"), summary.to_string()).unwrap();
    let probe = fs::File::open(killed.join("run.lock")).unwrap();
    probe.lock_shared().unwrap();

    let run = find_run(&fx.home(), &fx.project(), WORKSPACE, None, None).unwrap();

    assert_eq!(run.state, RunState::Interrupted);
}

#[test]
fn a_run_is_found_by_id() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);
    let first = one_run(&fx);
    one_run(&fx);

    let run = find_run(&fx.home(), &fx.project(), WORKSPACE, Some(&first), None).unwrap();

    assert_eq!(run.path, workspace_logs(&fx).join(&first));
    assert_eq!(run.summary.run, first);
}

#[test]
fn a_run_id_without_a_run_is_not_found() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);
    one_run(&fx);
    // Where `../../x` leads from the runs of the workspace, if it were a path.
    let outside = fx.home_dir().join("logs").join("x");
    fs::create_dir_all(&outside).unwrap();
    fs::copy(last_run(&fx).join("run.json"), outside.join("run.json")).unwrap();
    // A folder that `octok up` is still creating, or failed to.
    let unwritten = "20990101-000000";
    fs::create_dir(workspace_logs(&fx).join(unwritten)).unwrap();

    for id in ["nope", "../../x", unwritten] {
        for of in [None, Some("api")] {
            let error = find_run(&fx.home(), &fx.project(), WORKSPACE, Some(id), of).unwrap_err();

            let Error::RunNotFound {
                workspace,
                run,
                repo,
            } = &error
            else {
                panic!("{error}");
            };
            assert_eq!(
                (workspace.as_str(), run.as_str(), repo.as_deref()),
                (WORKSPACE, id, None)
            );
        }
    }
}

#[test]
fn the_last_run_of_a_repo_skips_the_runs_that_did_not_start_it() {
    let fx = workspace_with_commands(&[("api", Some("echo hi")), ("web", Some("echo hi"))]);
    let of_api = one_run_of(&fx, &["api"]);
    one_run_of(&fx, &["web"]);

    let run = find_run(&fx.home(), &fx.project(), WORKSPACE, None, Some("api")).unwrap();

    assert_eq!(run.summary.run, of_api);
}

#[test]
fn a_run_id_that_did_not_start_the_repo_says_so() {
    let fx = workspace_with_commands(&[("api", Some("echo hi")), ("web", Some("echo hi"))]);
    let of_web = one_run_of(&fx, &["web"]);

    let error = find_run(
        &fx.home(),
        &fx.project(),
        WORKSPACE,
        Some(&of_web),
        Some("api"),
    )
    .unwrap_err();

    let Error::RunNotFound {
        workspace,
        run,
        repo,
    } = &error
    else {
        panic!("{error}");
    };
    assert_eq!(
        (workspace.as_str(), run.as_str(), repo.as_deref()),
        (WORKSPACE, of_web.as_str(), Some("api"))
    );
}

#[test]
fn a_workspace_without_runs_has_none() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);

    for repo in [None, Some("api")] {
        let error = find_run(&fx.home(), &fx.project(), WORKSPACE, None, repo).unwrap_err();

        let Error::NoRuns {
            workspace,
            repo: of,
        } = &error
        else {
            panic!("{error}");
        };
        assert_eq!((workspace.as_str(), of.as_deref()), (WORKSPACE, repo));
    }
}
