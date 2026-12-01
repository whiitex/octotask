use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;

use octotask_core::{Error, Pane, PaneSpec, Terminal};
use tempfile::TempDir;

use super::{install, is_child, run_in_child};

const LOG: &str = "FAKE_TERMINAL_TEST_LOG";
const SHOW_TITLE: &str = r#"printf '\033]2;%s\007\033[1m%s\033[0m\n' "$1" "$1"; shift; exec "$@""#;

fn wezterm() -> Terminal {
    Terminal::WezTerm { pane: "7".into() }
}

fn ghostty() -> Terminal {
    Terminal::Ghostty {
        tty: "/dev/ttys007".into(),
    }
}

fn spec<'a>(title: &'a str, program: &'a [&'a str]) -> PaneSpec<'a> {
    PaneSpec { title, program }
}

fn ids(panes: &[Pane]) -> Vec<&str> {
    panes.iter().map(Pane::id).collect()
}

/// The lines the fake terminal logged, each split on its tabs.
fn calls() -> Vec<Vec<String>> {
    let log = fs::read_to_string(env::var_os(LOG).unwrap()).unwrap_or_default();
    log.lines()
        .map(|line| line.split('\t').map(str::to_string).collect())
        .collect()
}

/// What a pane runs for `title` and `program`: the title shown first, with no shell string built.
fn pane_program(title: &str, program: &[&str]) -> Vec<String> {
    let mut words = vec!["sh", "-c", SHOW_TITLE, "sh", title];
    words.extend(program);
    words.into_iter().map(str::to_string).collect()
}

fn line(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

fn split_line(head: &[&str], title: &str, program: &[&str]) -> Vec<String> {
    let mut words = line(head);
    words.push("--".into());
    words.extend(pane_program(title, program));
    words
}

/// Runs the calling test again with the fake `wezterm` and `osascript` first on `PATH`; `vars` come last.
fn in_child_with_fakes(test_name: &str, vars: &[(&str, &str)]) {
    let tmp = TempDir::new().unwrap();
    let bin = tmp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    install(&bin, "wezterm");
    install(&bin, "osascript");
    let log = tmp.path().join("calls.log");
    let mut path = bin.into_os_string();
    path.push(":");
    path.push(env::var_os("PATH").unwrap_or_default());
    let mut all: Vec<(&str, OsString)> = vec![
        ("PATH", path),
        ("FAKE_WEZTERM_LOG", log.clone().into()),
        ("FAKE_OSASCRIPT_LOG", log.clone().into()),
        (LOG, log.into()),
    ];
    all.extend(
        vars.iter()
            .map(|(name, value)| (*name, OsString::from(value))),
    );
    let all: Vec<(&str, &OsStr)> = all
        .iter()
        .map(|(name, value)| (*name, value.as_os_str()))
        .collect();
    run_in_child(module_path!(), test_name, &all);
}

#[test]
fn one_wezterm_pane_is_opened_on_the_right_and_the_focus_comes_back() {
    if !is_child() {
        return in_child_with_fakes(
            "one_wezterm_pane_is_opened_on_the_right_and_the_focus_comes_back",
            &[],
        );
    }

    let panes = wezterm().open_panes(&[spec("api", &["tail", "-f", "a.log"])]);

    assert_eq!(ids(&panes.unwrap()), ["101"]);
    assert_eq!(
        calls(),
        [
            split_line(
                &[
                    "cli",
                    "split-pane",
                    "--pane-id",
                    "7",
                    "--right",
                    "--percent",
                    "70"
                ],
                "api",
                &["tail", "-f", "a.log"]
            ),
            line(&["cli", "activate-pane", "--pane-id", "7"]),
        ]
    );
}

#[test]
fn three_wezterm_panes_share_the_column_in_equal_heights() {
    if !is_child() {
        return in_child_with_fakes("three_wezterm_panes_share_the_column_in_equal_heights", &[]);
    }

    let panes = wezterm().open_panes(&[spec("a", &["a"]), spec("b", &["b"]), spec("c", &["c"])]);

    assert_eq!(ids(&panes.unwrap()), ["101", "102", "103"]);
    let heads: Vec<String> = calls()
        .iter()
        .map(|call| call.iter().take(7).cloned().collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        heads,
        [
            "cli split-pane --pane-id 7 --right --percent 70",
            "cli split-pane --pane-id 101 --bottom --percent 67",
            "cli split-pane --pane-id 102 --bottom --percent 50",
            "cli activate-pane --pane-id 7",
        ]
    );
}

#[test]
fn the_title_and_the_program_reach_a_wezterm_pane_as_separate_arguments() {
    if !is_child() {
        return in_child_with_fakes(
            "the_title_and_the_program_reach_a_wezterm_pane_as_separate_arguments",
            &[],
        );
    }

    let program = ["tail", "-f", "my 100% logs/a.log"];
    wezterm()
        .open_panes(&[spec("my repo's", &program)])
        .unwrap();

    assert!(calls()[0].ends_with(&pane_program("my repo's", &program)));
}

#[test]
fn a_wezterm_pane_that_cannot_be_opened_closes_the_ones_before_it() {
    if !is_child() {
        return in_child_with_fakes(
            "a_wezterm_pane_that_cannot_be_opened_closes_the_ones_before_it",
            &[("FAKE_WEZTERM_FAIL_AT", "2")],
        );
    }

    let error = wezterm()
        .open_panes(&[spec("a", &["a"]), spec("b", &["b"]), spec("c", &["c"])])
        .unwrap_err();

    assert!(error.to_string().contains("cannot split"), "{error}");
    let calls = calls();
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert_eq!(calls[2], line(&["cli", "kill-pane", "--pane-id", "101"]));
}

#[test]
fn closing_a_wezterm_pane_kills_it_and_never_fails() {
    if !is_child() {
        return in_child_with_fakes("closing_a_wezterm_pane_kills_it_and_never_fails", &[]);
    }
    let terminal = wezterm();
    let pane = terminal.open_panes(&[spec("a", &["a"])]).unwrap().remove(0);

    terminal.close(&pane);
    terminal.close(&pane);

    let calls = calls();
    assert_eq!(calls[2], line(&["cli", "kill-pane", "--pane-id", "101"]));
    assert_eq!(calls.len(), 4);
}

#[test]
fn a_missing_wezterm_is_tool_not_found() {
    if !is_child() {
        // Only the system folders, where no `wezterm` is installed.
        return in_child_with_fakes(
            "a_missing_wezterm_is_tool_not_found",
            &[("PATH", "/usr/bin:/bin")],
        );
    }

    let error = wezterm().open_panes(&[spec("a", &["a"])]).unwrap_err();

    assert!(matches!(error, Error::ToolNotFound("wezterm")), "{error:?}");
}

#[test]
fn ghostty_splits_its_terminal_into_a_column_of_shell_commands() {
    if !is_child() {
        return in_child_with_fakes(
            "ghostty_splits_its_terminal_into_a_column_of_shell_commands",
            &[],
        );
    }

    let panes = ghostty().open_panes(&[
        spec("my repo's", &["tail", "-f", "my 100% logs/a.log"]),
        spec("web", &["tail", "-f", "b.log"]),
    ]);

    assert_eq!(ids(&panes.unwrap()), ["201", "202"]);
    let show_title =
        r#"'printf '\''\033]2;%s\007\033[1m%s\033[0m\n'\'' "$1" "$1"; shift; exec "$@"'"#;
    assert_eq!(
        calls(),
        [line(&[
            "split",
            "/dev/ttys007",
            &format!("sh -c {show_title} sh 'my repo'\\''s' tail -f 'my 100% logs/a.log'"),
            &format!("sh -c {show_title} sh web tail -f b.log"),
        ])]
    );
}

#[test]
fn a_ghostty_split_that_fails_is_an_error() {
    if !is_child() {
        return in_child_with_fakes(
            "a_ghostty_split_that_fails_is_an_error",
            &[("FAKE_OSASCRIPT_FAIL", "1")],
        );
    }

    let error = ghostty().open_panes(&[spec("a", &["a"])]).unwrap_err();

    assert!(error.to_string().contains("cannot split"), "{error}");
}

#[test]
fn closing_a_ghostty_terminal_closes_it_by_id() {
    if !is_child() {
        return in_child_with_fakes("closing_a_ghostty_terminal_closes_it_by_id", &[]);
    }
    let terminal = ghostty();
    let pane = terminal.open_panes(&[spec("a", &["a"])]).unwrap().remove(0);

    terminal.close(&pane);

    assert_eq!(calls()[1], line(&["close", "201"]));
}
