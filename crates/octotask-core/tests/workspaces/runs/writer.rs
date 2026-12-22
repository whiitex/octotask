use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use octotask_core::{Force, Outcome, RunState, UpEvent, find_run, start_workspace};
use serde_json::Value;

use super::{
    assert_rfc3339_in_seconds, file_name, in_start_order, last_run, one_run, run_ids, run_json,
    terminal_log, timeline_entry, workspace_logs,
};
use crate::up::{
    SLEEP_IN_BACKGROUND, Seen, WORKSPACE, checkout, run_to_the_end, set_env, set_setup,
    workspace_with_commands,
};
use crate::{PROJECT, head, permissions_are_enforced};

#[test]
fn a_run_says_the_port_in_the_env_of_each_repo() {
    let repos = ["api", "web", "worker"].map(|repo| (repo, Some("true")));
    let fx = workspace_with_commands(&repos);
    set_env(&fx, "api", &[("PORT", "9005")]);
    set_env(&fx, "web", &[("PORT", "not a port")]);

    let running =
        start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default()).unwrap();
    let summary = run_json(running.logs());
    running.wait(|_| {});

    let ports = ["api", "web", "worker"].map(|key| {
        let repos = summary["repos"].as_array().unwrap();
        repos.iter().find(|repo| repo["key"] == key).unwrap()["port"].clone()
    });
    assert_eq!(ports, [Value::from(9005), Value::Null, Value::Null]);
}

#[test]
fn a_run_writes_what_each_repo_printed_and_how_it_ended() {
    let fx = workspace_with_commands(&[
        ("api", Some("echo hello; exit 3")),
        ("web", Some("echo hi")),
    ]);

    let running =
        start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default()).unwrap();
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
fn a_live_run_is_never_deleted() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);
    let live =
        start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default()).unwrap();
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
    // Only permissions make a folder undeletable here, and they do not stop root.
    if !permissions_are_enforced() {
        return;
    }
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);
    let started: Vec<String> = (0..10).map(|_| one_run(&fx)).collect();
    let locked = workspace_logs(&fx).join(&started[0]).join("repos/api");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();

    let result = start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default());

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    result.unwrap().wait(|_| {});
    assert!(locked.exists());
}

#[test]
fn a_log_folder_that_cannot_be_created_starts_nothing() {
    let fx = workspace_with_commands(&[("api", Some("touch started"))]);
    fs::write(fx.home_dir().join("logs"), "not a folder").unwrap();

    let result = start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default());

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
    let running =
        start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default()).unwrap();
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
    let running =
        start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default()).unwrap();
    let run = running.logs().to_path_buf();
    let stopper = running.stopper();
    let mut seen = Seen::default();
    let summary = run.join("run.json");

    // A folder in the place of `run.json` fails the write of the stop, even for root; the ends
    // after it are written once the folder is gone.
    running.wait(|event| {
        match event {
            UpEvent::Output { line: "ready", .. } => {
                fs::remove_file(&summary).unwrap();
                fs::create_dir(&summary).unwrap();
                stopper.stop();
            }
            UpEvent::Warning { .. } => fs::remove_dir(&summary).unwrap(),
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
