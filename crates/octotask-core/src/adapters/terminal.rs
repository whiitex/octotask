use std::env;
use std::io;
use std::os::fd::AsFd;
use std::process::{Command, Stdio};

use super::ssh::shell_quote;
use super::utils::{Place, run_checked, run_checked_with_input};
use crate::Result;

/// A terminal octok can open panes in: this file is the only code that knows one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Terminal {
    /// WezTerm, with the id of the pane octok runs in.
    WezTerm { pane: String },
    /// Ghostty on macOS, driven through AppleScript, with the tty of the terminal octok runs in.
    Ghostty { tty: String },
}

/// A pane octok opened, by the id its terminal gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pane(String);

/// What one pane shows: a title, and the program that runs in it with its arguments.
#[derive(Debug, Clone, Copy)]
pub struct PaneSpec<'a> {
    pub title: &'a str,
    pub program: &'a [&'a str],
}

/// Width of the column of panes in WezTerm, in percent.
const COLUMN_PERCENT: usize = 70;

/// Sets the title of the pane and prints it in bold, then runs the program given after it.
const SHOW_TITLE: &str = r#"printf '\033]2;%s\007\033[1m%s\033[0m\n' "$1" "$1"; shift; exec "$@""#;

/// Splits the Ghostty terminal at the tty `argv[1]` into a column on its right, one terminal per
/// shell command after it, and prints their ids. On an error it closes the ones it opened.
const GHOSTTY_SPLIT: &str = r#"on run argv
    tell application "Ghostty"
        set origin to first terminal whose tty is (item 1 of argv)
        set opened to {}
        try
            repeat with i from 2 to count of argv
                set cfg to new surface configuration
                set command of cfg to item i of argv
                if i is 2 then
                    set end of opened to split origin direction right with configuration cfg
                else
                    set end of opened to split (last item of opened) direction down with configuration cfg
                end if
            end repeat
            perform action "equalize_splits" on origin
            focus origin
        on error message
            repeat with t in opened
                close t
            end repeat
            error message
        end try
        set ids to {}
        repeat with t in opened
            set end of ids to id of t
        end repeat
    end tell
    set AppleScript's text item delimiters to linefeed
    return ids as text
end run"#;

const GHOSTTY_CLOSE: &str = r#"on run argv
    tell application "Ghostty" to close terminal id (item 1 of argv)
end run"#;

impl Terminal {
    /// The terminal octok runs in, when it is one that can open panes.
    pub fn detect() -> Option<Self> {
        if let Some(pane) = env::var("WEZTERM_PANE")
            .ok()
            .filter(|pane| !pane.is_empty())
        {
            return Some(Self::WezTerm { pane });
        }
        // Ghostty can be scripted only on macOS.
        let in_ghostty = cfg!(target_os = "macos")
            && env::var("TERM_PROGRAM").is_ok_and(|name| name == "ghostty");
        if in_ghostty {
            return stdout_tty().map(|tty| Self::Ghostty { tty });
        }
        None
    }

    /// Opens one pane per spec, in a column on the right of the pane octok runs in, and gives
    /// the focus back to it. When one cannot be opened, the ones before it are closed.
    pub fn open_panes(&self, specs: &[PaneSpec]) -> Result<Vec<Pane>> {
        match self {
            Self::WezTerm { pane } => open_wezterm_panes(pane, specs),
            Self::Ghostty { tty } => open_ghostty_panes(tty, specs),
        }
    }

    /// Closes a pane. One that is already gone, closed by hand, is not an error.
    pub fn close(&self, pane: &Pane) {
        let _ = match self {
            Self::WezTerm { .. } => close_wezterm_pane(pane),
            Self::Ghostty { .. } => {
                run_checked_with_input("osascript", Place::here(), &["-", &pane.0], GHOSTTY_CLOSE)
            }
        };
    }
}

impl Pane {
    pub fn id(&self) -> &str {
        &self.0
    }
}

fn open_wezterm_panes(origin: &str, specs: &[PaneSpec]) -> Result<Vec<Pane>> {
    let mut panes = Vec::new();
    let opened = split_wezterm_column(origin, specs, &mut panes)
        .and_then(|()| wezterm(&["cli", "activate-pane", "--pane-id", origin]).map(drop));
    if let Err(error) = opened {
        for pane in &panes {
            let _ = close_wezterm_pane(pane);
        }
        return Err(error);
    }
    Ok(panes)
}

/// The first pane takes the right of `origin`, and each next one the bottom of the one before,
/// with the share that leaves every pane the same height.
fn split_wezterm_column(origin: &str, specs: &[PaneSpec], panes: &mut Vec<Pane>) -> Result<()> {
    for (index, spec) in specs.iter().enumerate() {
        let (target, side, percent) = match panes.last() {
            None => (origin, "--right", COLUMN_PERCENT),
            Some(Pane(previous)) => {
                // The new pane takes the share of the panes still to open, itself included.
                let left = specs.len() - index;
                let percent = (100 * left).div_ceil(left + 1);
                (previous.as_str(), "--bottom", percent)
            }
        };
        let percent = percent.to_string();
        let mut args = vec![
            "cli",
            "split-pane",
            "--pane-id",
            target,
            side,
            "--percent",
            &percent,
            "--",
        ];
        let program = pane_program(spec);
        args.extend(&program);
        let id = wezterm(&args)?;
        panes.push(Pane(id.trim().to_string()));
    }
    Ok(())
}

fn close_wezterm_pane(pane: &Pane) -> Result<String> {
    wezterm(&["cli", "kill-pane", "--pane-id", &pane.0])
}

fn wezterm(args: &[&str]) -> Result<String> {
    run_checked("wezterm", Place::here(), args)
}

/// Ghostty runs the command of a terminal through a shell, so each word is quoted for it.
fn open_ghostty_panes(tty: &str, specs: &[PaneSpec]) -> Result<Vec<Pane>> {
    let commands: Vec<String> = specs
        .iter()
        .map(|spec| {
            pane_program(spec)
                .into_iter()
                .map(shell_quote)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    let mut args = vec!["-", tty];
    args.extend(commands.iter().map(String::as_str));
    let ids = run_checked_with_input("osascript", Place::here(), &args, GHOSTTY_SPLIT)?;
    Ok(ids.lines().map(|id| Pane(id.to_string())).collect())
}

/// The title is an argument of its own, never part of a shell string built here.
fn pane_program<'a>(spec: &PaneSpec<'a>) -> Vec<&'a str> {
    let mut words = vec!["sh", "-c", SHOW_TITLE, "sh", spec.title];
    words.extend(spec.program);
    words
}

/// The terminal device stdout writes to, as `tty` names it.
fn stdout_tty() -> Option<String> {
    let stdout = io::stdout().as_fd().try_clone_to_owned().ok()?;
    let output = Command::new("tty")
        .stdin(Stdio::from(stdout))
        .output()
        .ok()?;
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    output.status.success().then_some(name)
}
