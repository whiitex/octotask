//! The run folder of `octok up`: what each repo printed and how the run went.
//! This module holds the format that the writer and the reader agree on.

mod reader;
mod writer;

use std::borrow::Cow;
use std::fs::{self, File, TryLockError};
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::str::Chars;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use super::workspace::workspace_name;
use crate::{Error, Result};

pub(crate) use reader::last_ports;
pub use reader::{Run, RunState, find_run, live_runs, live_runs_of};
pub(crate) use writer::{RepoStart, RunLog};

const SIGKILL: i32 = 9;
const LATEST: &str = "latest";
const LOCK_FILE: &str = "run.lock";
const SUMMARY_FILE: &str = "run.json";
const TIMELINE_FILE: &str = "timeline.log";
const TERMINAL_FILE: &str = "terminal.log";
const FILES_DIR: &str = "files";

/// `text` without the escape sequences of a terminal, such as its colors.
pub fn plain_text(text: &str) -> Cow<'_, str> {
    if !text.contains('\x1b') {
        return Cow::Borrowed(text);
    }
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => skip_escape_sequence(&mut chars),
            _ => plain.push(c),
        }
    }
    Cow::Owned(plain)
}

/// How the commands of a repo ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Succeeded,
    Failed,
    Stopped,
    Killed,
}

impl Outcome {
    /// `stopping` says that the commands were asked to stop before they ended.
    pub(crate) fn of(status: ExitStatus, stopping: bool) -> Self {
        match (stopping, status.signal()) {
            (true, Some(SIGKILL)) => Self::Killed,
            (true, _) => Self::Stopped,
            (false, _) if status.success() => Self::Succeeded,
            (false, _) => Self::Failed,
        }
    }

    /// What octok says about the end: `stopped`, `ended (exit status: 1)`.
    pub fn describe(self, status: ExitStatus) -> String {
        match self {
            Self::Killed => "killed: it was still running 10 seconds after the stop".into(),
            Self::Stopped => "stopped".into(),
            Self::Succeeded | Self::Failed => format!("ended ({status})"),
        }
    }
}

/// What `run.json` says about a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub run: String,
    pub project: String,
    pub workspace: String,
    /// The branch that names the workspace. Runs of older versions lack it.
    #[serde(default)]
    pub branch: Option<String>,
    pub started: String,
    pub stopped: Option<String>,
    pub ended: Option<String>,
    /// The ports chosen for the run, by name.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub ports: IndexMap<String, u16>,
    pub repos: Vec<RepoRun>,
}

impl RunSummary {
    /// The branch to show for the workspace: for a run that lacks it, the one of its repos
    /// that names the workspace, else the name.
    pub fn shown_branch(&self) -> &str {
        let of_repos = self.repos.iter().map(|repo| &repo.branch);
        std::iter::once(&self.branch)
            .chain(of_repos)
            .filter_map(Option::as_deref)
            .find(|branch| workspace_name(branch) == self.workspace)
            .unwrap_or(&self.workspace)
    }
}

/// What `run.json` says about one repo of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoRun {
    pub key: String,
    pub alias: Option<String>,
    /// `local`, or `<host>:<path>`, as in every document.
    pub location: String,
    pub branch: Option<String>,
    /// The env value `PORT` of the repo, when it is a port.
    #[serde(default)]
    pub port: Option<u16>,
    /// The full hash of `HEAD` at the start.
    pub head: String,
    /// The log paths of the repo, whose changed files are copied to `files_dir`.
    #[serde(default)]
    pub logs: Vec<String>,
    pub ended: Option<String>,
    pub outcome: Option<Outcome>,
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

impl RepoRun {
    /// The alias, or the key.
    pub fn label(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.key)
    }
}

/// The run folders, newest first. Anything else is left alone.
fn list_runs(runs_dir: &Path) -> Result<Vec<RunDir>> {
    let io_error = |source| Error::Io {
        path: runs_dir.to_path_buf(),
        source,
    };
    let entries = match fs::read_dir(runs_dir) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(io_error)?,
    };
    let mut runs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_error)?;
        if entry.file_type().map_err(io_error)?.is_dir()
            && let Some(run) = RunDir::parse(entry.path())
        {
            runs.push(run);
        }
    }
    runs.sort_by(|a, b| b.cmp(a));
    Ok(runs)
}

/// A run folder. They sort in the order of their start: the time, then the `-N` suffix as a
/// number, so `20261129-145742-10` comes after `-9`.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RunDir {
    time: String,
    suffix: u32,
    path: PathBuf,
}

impl RunDir {
    /// `None` when the name of `path` is not a run id.
    fn parse(path: PathBuf) -> Option<Self> {
        let id = path.file_name()?.to_str()?;
        let time = id.get(..15)?;
        let suffix = match &id[15..] {
            "" => 1,
            rest => {
                let digits = rest.strip_prefix('-')?;
                if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                digits.parse().ok().filter(|suffix| *suffix >= 2)?
            }
        };
        let is_time = time.char_indices().all(|(index, char)| match index {
            8 => char == '-',
            _ => char.is_ascii_digit(),
        });
        let time = is_time.then(|| time.to_string())?;
        Some(Self { time, suffix, path })
    }
}

/// Whether a `RunLog` holds the lock of the run. The probe is shared, so two probes never see
/// each other as the `RunLog`.
fn is_live(dir: &Path) -> Result<bool> {
    let path = dir.join(LOCK_FILE);
    let lock = match File::open(&path) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(false),
        lock => lock.map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })?,
    };
    match lock.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(source)) => Err(Error::Io { path, source }),
    }
}

fn terminal_path(dir: &Path, key: &str) -> PathBuf {
    repo_dir(dir, key).join(TERMINAL_FILE)
}

fn files_path(dir: &Path, key: &str) -> PathBuf {
    repo_dir(dir, key).join(FILES_DIR)
}

fn repo_dir(dir: &Path, key: &str) -> PathBuf {
    dir.join("repos").join(key)
}

/// Skips the rest of a sequence that starts with an escape character, as ECMA-48 defines them.
fn skip_escape_sequence(chars: &mut Chars) {
    match chars.next() {
        Some('[') => skip_through(chars, '\x40'..='\x7e'),
        Some(']' | 'P' | 'X' | '^' | '_') => skip_control_string(chars),
        Some(' '..='/') => skip_through(chars, '0'..='~'),
        _ => {}
    }
}

/// Skips up to the first character in `last`, included.
fn skip_through(chars: &mut Chars, last: std::ops::RangeInclusive<char>) {
    for c in chars.by_ref() {
        if last.contains(&c) {
            break;
        }
    }
}

/// Skips a control string, such as the link of a terminal, up to its end: BEL, or ESC `\`.
fn skip_control_string(chars: &mut Chars) {
    while let Some(c) = chars.next() {
        match c {
            '\x07' => break,
            '\x1b' => {
                chars.next();
                break;
            }
            _ => {}
        }
    }
}
