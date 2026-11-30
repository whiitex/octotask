use std::fs;
use std::path::Path;

use super::ssh;
use super::utils::{Place, run_checked, run_checked_with_input};
use crate::{Error, Location, Result};

const PROGRAM: &str = "rsync";

/// The status of rsync when a file was deleted while it copied it: nothing left to copy.
const VANISHED: i32 = 24;

/// `--copy-links` copies a log path that is a link to a file as that file, not as a link.
const OPTIONS: [&str; 4] = ["-a", "--copy-links", "--from0", "--files-from=-"];

/// Fails with `ToolNotFound("rsync")` when this machine has no `rsync`.
pub fn require_rsync() -> Result<()> {
    run_checked(PROGRAM, Place::here(), &["--version"]).map(drop)
}

/// Copies `files`, paths relative to `from` on the machine of `location` each ended by a NUL, into `to` on this machine.
pub fn copy_files(location: &Location, from: &Path, files: &str, to: &Path) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(to).map_err(|source| Error::Io {
        path: to.to_path_buf(),
        source,
    })?;
    let to = format!("{}/", to.display());
    let specific = match location.host() {
        None => local_args(from, &to),
        Some(host) => remote_args(host, from, &to),
    };
    let mut args = OPTIONS.to_vec();
    args.extend(specific.iter().map(String::as_str));
    match run_checked_with_input(PROGRAM, Place::here().unattended(), &args, files) {
        Err(Error::CommandFailed { status, .. }) if status.code() == Some(VANISHED) => Ok(()),
        result => result.map(drop),
    }
}

fn local_args(from: &Path, to: &str) -> Vec<String> {
    vec![format!("{}/", from.display()), to.into()]
}

/// The source is `.` where the remote rsync starts: rsync 3 and openrsync quote an rsync path differently.
fn remote_args(host: &str, from: &Path, to: &str) -> Vec<String> {
    vec![
        "-e".into(),
        ssh::rsync_shell(),
        format!("--rsync-path=cd {} && rsync", escape_unquoted(from)),
        format!("{host}:."),
        to.into(),
    ]
}

/// `path` for the remote shell without quotes: openrsync splits `--rsync-path` on them, and ssh joins the words.
fn escape_unquoted(path: &Path) -> String {
    let escape = |c: char| match c {
        '\'' => r"$(printf \\047)".to_string(),
        '"' => r"$(printf \\042)".to_string(),
        c if ssh::is_plain(c) || !c.is_ascii() => c.to_string(),
        c => format!("\\{c}"),
    };
    path.to_string_lossy().chars().map(escape).collect()
}
