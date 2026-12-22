use std::fs;

use octotask_core::{Error, Force, Outcome, RunState, find_run, start_workspace};

use super::{last_run, one_run, one_run_of, run_json, workspace_logs};
use crate::up::{WORKSPACE, workspace_with_commands};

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
    let running =
        start_workspace(&fx.home(), &fx.project(), WORKSPACE, &[], Force::default()).unwrap();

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
fn a_run_whose_lock_cannot_be_opened_is_interrupted() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);
    one_run(&fx);
    let run = last_run(&fx);
    let mut summary = run_json(&run);
    summary["ended"] = serde_json::Value::Null;
    fs::write(run.join("run.json"), summary.to_string()).unwrap();
    // A link to itself cannot be opened, even by root.
    fs::remove_file(run.join("run.lock")).unwrap();
    std::os::unix::fs::symlink("run.lock", run.join("run.lock")).unwrap();

    let found = find_run(&fx.home(), &fx.project(), WORKSPACE, None, None).unwrap();

    assert_eq!(found.state, RunState::Interrupted);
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

#[test]
fn a_run_shows_the_branch_of_its_workspace() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);
    one_run(&fx);
    let dir = last_run(&fx);
    let mut summary = run_json(&dir);
    assert_eq!(summary["workspace"], WORKSPACE);
    assert_eq!(summary["branch"], "feat/login");
    let shown = |summary: &serde_json::Value| {
        fs::write(dir.join("run.json"), summary.to_string()).unwrap();
        let run = find_run(&fx.home(), &fx.project(), WORKSPACE, None, None).unwrap();
        run.summary.shown_branch().to_string()
    };

    // A run of an older version lacks the branch: its repos may say it.
    summary.as_object_mut().unwrap().remove("branch");
    assert_eq!(shown(&summary), "feat/login");
    summary["repos"][0]["branch"] = "other".into();
    assert_eq!(shown(&summary), WORKSPACE);
}

#[test]
fn a_run_written_before_the_log_paths_still_reads() {
    let fx = workspace_with_commands(&[("api", Some("echo hi"))]);
    one_run(&fx);
    let dir = last_run(&fx);
    let mut summary = run_json(&dir);
    summary["repos"][0].as_object_mut().unwrap().remove("logs");
    fs::write(dir.join("run.json"), summary.to_string()).unwrap();

    let run = find_run(&fx.home(), &fx.project(), WORKSPACE, None, None).unwrap();

    assert!(run.summary.repos[0].logs.is_empty());
    assert_eq!(run.files_dir("api"), dir.join("repos/api/files"));
}
