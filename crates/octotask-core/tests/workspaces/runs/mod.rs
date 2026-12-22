//! Tests for `src/workspaces/runs/`, plus the helpers they share.

mod reader;
mod writer;

use std::fs;
use std::path::{Path, PathBuf};

use octotask_core::{Force, RunState, find_run, plain_text, start_workspace};
use serde_json::Value;

use crate::up::{WORKSPACE, workspace_with_commands};
use crate::{Fixture, PROJECT};

#[test]
fn plain_text_leaves_out_the_escape_sequences_of_a_terminal() {
    let cases = [
        ("\x1b[1;31mred\x1b[0m and bold", "red and bold"),
        ("\x1b]8;;https://example.com\x07link\x1b]8;;\x1b\\", "link"),
        ("a\x1b(Bb\x1b7c", "abc"),
        ("50%\r100%", "50%\r100%"),
        ("cut \x1b[3", "cut "),
        ("plain", "plain"),
    ];

    for (raw, plain) in cases {
        assert_eq!(plain_text(raw), plain, "{raw:?}");
    }
}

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
    let running = start_workspace(
        &fx.home(),
        &fx.project(),
        WORKSPACE,
        repos,
        Force::default(),
    )
    .unwrap();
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
