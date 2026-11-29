//! The run folder of `octok up`: what each repo printed and how the run went.

use std::ffi::OsStr;
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use jiff::ZonedDateTime;
use serde::{Deserialize, Serialize};

use super::workspace::members_of_existing;
use crate::utils::{create_parent, lock_exclusive, write_atomic_in_existing_dir};
use crate::{Error, Home, Project, Result};

/// Runs kept per workspace, the new one included.
const KEPT_RUNS: usize = 10;
const SCHEMA: u32 = 1;
const SIGKILL: i32 = 9;
const LATEST: &str = "latest";
const LOCK_FILE: &str = "run.lock";
const SUMMARY_FILE: &str = "run.json";
const TIMELINE_FILE: &str = "timeline.log";
const TERMINAL_FILE: &str = "terminal.log";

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
    pub started: String,
    pub stopped: Option<String>,
    pub ended: Option<String>,
    pub repos: Vec<RepoRun>,
}

/// What `run.json` says about one repo of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoRun {
    pub key: String,
    pub alias: Option<String>,
    /// `local`, or `<host>:<path>`, as in every document.
    pub location: String,
    pub branch: Option<String>,
    /// The full hash of `HEAD` at the start.
    pub head: String,
    pub ended: Option<String>,
    pub outcome: Option<Outcome>,
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    Ended,
    /// Not ended and no `octok up` holds it: octok was killed.
    Interrupted,
}

/// A run folder, as `octok logs` reads it.
#[derive(Debug)]
pub struct Run {
    pub path: PathBuf,
    pub state: RunState,
    pub summary: RunSummary,
}

impl Run {
    pub fn terminal_log(&self, key: &str) -> PathBuf {
        terminal_path(&self.path, key)
    }

    fn with_state(path: PathBuf, summary: RunSummary) -> Result<Self> {
        let state = if summary.ended.is_some() {
            RunState::Ended
        } else if is_live(&path)? {
            RunState::Running
        } else {
            RunState::Interrupted
        };
        Ok(Self {
            path,
            state,
            summary,
        })
    }
}

/// The run `id` of the workspace, or its last one; with `repo`, a key, the last one that started it.
pub fn find_run(
    home: &Home,
    project: &Project,
    workspace: &str,
    id: Option<&str>,
    repo: Option<&str>,
) -> Result<Run> {
    let runs = list_runs(&home.workspace_logs_dir(&project.name, workspace))?;
    match id {
        Some(id) => run_by_id(runs, workspace, id, repo),
        None => last_run(home, project, runs, workspace, repo),
    }
}

/// One repo about to start.
pub(crate) struct RepoStart<'a> {
    pub(crate) key: &'a str,
    pub(crate) alias: Option<&'a str>,
    pub(crate) location: String,
    pub(crate) branch: Option<String>,
    pub(crate) head: String,
}

/// The run folder being written. It stays live, so never pruned, until it is dropped.
pub(crate) struct RunLog {
    dir: PathBuf,
    summary: RunSummary,
    labels: Vec<String>,
    terminals: Vec<LogFile>,
    timeline: LogFile,
    _lock: File,
}

/// A log file, with its path for the errors.
struct LogFile {
    file: File,
    path: PathBuf,
}

impl RunLog {
    /// Prunes old runs, then creates the folder, its lock, the empty terminal logs, `run.json` and `latest`.
    pub(crate) fn create(
        home: &Home,
        project: &str,
        workspace: &str,
        repos: &[RepoStart],
    ) -> Result<Self> {
        let runs_dir = home.workspace_logs_dir(project, workspace);
        let runs = list_runs(&runs_dir)?;
        prune_old_runs(&runs);
        let started = ZonedDateTime::now();
        let (id, dir) = create_run_dir(&runs_dir, &started, &runs)?;
        let lock = lock_exclusive(&dir.join(LOCK_FILE))?;
        let terminals = repos
            .iter()
            .map(|repo| LogFile::create(terminal_path(&dir, repo.key)))
            .collect::<Result<_>>()?;
        let timeline = LogFile::create(dir.join(TIMELINE_FILE))?;
        let summary = RunSummary::new(&id, project, workspace, &started, repos);
        let log = Self {
            labels: labels(&summary.repos),
            summary,
            terminals,
            timeline,
            dir,
            _lock: lock,
        };
        log.write_summary()?;
        point_latest_at(&runs_dir, &id)?;
        Ok(log)
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Label of the repo at `index`: alias or key, padded to the widest.
    pub(crate) fn label(&self, index: usize) -> &str {
        &self.labels[index]
    }

    pub(crate) fn output(&mut self, index: usize, line: &str) -> Result<()> {
        self.write_line(index, line)
    }

    pub(crate) fn stop_requested(&mut self) -> Result<()> {
        if self.summary.stopped.is_some() {
            return Ok(());
        }
        self.summary.stopped = Some(rfc3339(&ZonedDateTime::now()));
        self.write_summary()
    }

    /// Records the end first, so a later `run.json` has it even if this write fails.
    pub(crate) fn exited(
        &mut self,
        index: usize,
        status: ExitStatus,
        outcome: Outcome,
    ) -> Result<()> {
        self.summary.repos[index].end(status, outcome);
        let line = self.write_line(index, &outcome.describe(status));
        let summary = self.write_summary();
        line.and(summary)
    }

    pub(crate) fn finish(&mut self) -> Result<()> {
        self.summary.ended = Some(rfc3339(&ZonedDateTime::now()));
        self.write_summary()
    }

    /// Tries both files, returning the first error.
    fn write_line(&mut self, index: usize, line: &str) -> Result<()> {
        let terminal = self.terminals[index].write(&format!("{line}\n"));
        let time = ZonedDateTime::now().strftime("%H:%M:%S%.3f");
        let entry = format!("{time} {} | {line}\n", self.labels[index]);
        let timeline = self.timeline.write(&entry);
        terminal.and(timeline)
    }

    fn write_summary(&self) -> Result<()> {
        #[derive(Serialize)]
        struct Document<'a> {
            schema: u32,
            #[serde(flatten)]
            summary: &'a RunSummary,
        }
        let document = Document {
            schema: SCHEMA,
            summary: &self.summary,
        };
        let line = serde_json::to_string(&document).expect("a summary is plain data");
        write_atomic_in_existing_dir(&self.dir.join(SUMMARY_FILE), &format!("{line}\n"))
    }
}

impl RunSummary {
    fn started_repo(&self, key: &str) -> bool {
        self.repos.iter().any(|repo| repo.key == key)
    }

    fn new(
        id: &str,
        project: &str,
        workspace: &str,
        started: &ZonedDateTime,
        repos: &[RepoStart],
    ) -> Self {
        Self {
            run: id.to_string(),
            project: project.to_string(),
            workspace: workspace.to_string(),
            started: rfc3339(started),
            stopped: None,
            ended: None,
            repos: repos.iter().map(RepoRun::new).collect(),
        }
    }
}

impl RepoRun {
    /// The alias, or the key.
    pub fn label(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.key)
    }

    fn new(repo: &RepoStart) -> Self {
        Self {
            key: repo.key.to_string(),
            alias: repo.alias.map(str::to_string),
            location: repo.location.clone(),
            branch: repo.branch.clone(),
            head: repo.head.clone(),
            ended: None,
            outcome: None,
            code: None,
            signal: None,
        }
    }

    fn end(&mut self, status: ExitStatus, outcome: Outcome) {
        self.ended = Some(rfc3339(&ZonedDateTime::now()));
        self.outcome = Some(outcome);
        self.code = status.code();
        self.signal = status.signal();
    }
}

/// Among the runs that are not live, keeps the most recent ones, leaving room for a new run.
/// A run that cannot be probed or deleted is left for the next start to try again.
fn prune_old_runs(runs: &[RunDir]) {
    let finished = runs
        .iter()
        .map(|run| &run.path)
        .filter(|dir| matches!(is_live(dir), Ok(false)));
    for dir in finished.skip(KEPT_RUNS - 1) {
        let _ = fs::remove_dir_all(dir);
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

/// The run folder named `id`, compared with the names only so that `id` never leads elsewhere.
fn run_by_id(runs: Vec<RunDir>, workspace: &str, id: &str, repo: Option<&str>) -> Result<Run> {
    let not_found = |repo: Option<&str>| Error::RunNotFound {
        workspace: workspace.to_string(),
        run: id.to_string(),
        repo: repo.map(str::to_string),
    };
    let dir = runs
        .into_iter()
        .map(|run| run.path)
        .find(|path| path.file_name() == Some(OsStr::new(id)))
        .ok_or_else(|| not_found(None))?;
    let summary = read_summary(&dir)?.ok_or_else(|| not_found(None))?;
    if repo.is_some_and(|key| !summary.started_repo(key)) {
        return Err(not_found(repo));
    }
    Run::with_state(dir, summary)
}

/// The last run, or the last one that started `repo`.
fn last_run(
    home: &Home,
    project: &Project,
    runs: Vec<RunDir>,
    workspace: &str,
    repo: Option<&str>,
) -> Result<Run> {
    for run in runs {
        match read_summary(&run.path)? {
            Some(summary) if repo.is_none_or(|key| summary.started_repo(key)) => {
                return Run::with_state(run.path, summary);
            }
            _ => {}
        }
    }
    // Only now, so that reading a run never reaches another machine.
    members_of_existing(home, project, workspace)?;
    Err(Error::NoRuns {
        workspace: workspace.to_string(),
        repo: repo.map(str::to_string),
    })
}

/// `None` for a folder without `run.json`: one that `octok up` is still creating, or failed to.
fn read_summary(dir: &Path) -> Result<Option<RunSummary>> {
    let path = dir.join(SUMMARY_FILE);
    let text = match fs::read_to_string(&path) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        text => text.map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })?,
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|error| Error::Parse {
            path,
            message: error.to_string(),
        })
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

/// Creates the folder of a new run, with a suffix above every run of its second, pruned ones included.
fn create_run_dir(
    runs_dir: &Path,
    started: &ZonedDateTime,
    runs: &[RunDir],
) -> Result<(String, PathBuf)> {
    fs::create_dir_all(runs_dir).map_err(|source| Error::Io {
        path: runs_dir.to_path_buf(),
        source,
    })?;
    let time = started.strftime("%Y%m%d-%H%M%S").to_string();
    let same_second = runs.iter().filter(|run| run.time == time);
    let mut suffix = same_second.map(|run| run.suffix + 1).max().unwrap_or(1);
    loop {
        let id = match suffix {
            1 => time.clone(),
            _ => format!("{time}-{suffix}"),
        };
        let dir = runs_dir.join(&id);
        match fs::create_dir(&dir) {
            Ok(()) => return Ok((id, dir)),
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => suffix += 1,
            Err(source) => return Err(Error::Io { path: dir, source }),
        }
    }
}

/// Replaces `latest` in one step, so a reader never finds it missing.
fn point_latest_at(runs_dir: &Path, id: &str) -> Result<()> {
    let latest = runs_dir.join(LATEST);
    let temp = runs_dir.join(format!(".{LATEST}.tmp-{}", std::process::id()));
    let _ = fs::remove_file(&temp);
    symlink(id, &temp).map_err(|source| Error::Io {
        path: temp.clone(),
        source,
    })?;
    fs::rename(&temp, &latest).map_err(|source| {
        let _ = fs::remove_file(&temp);
        Error::Io {
            path: latest,
            source,
        }
    })
}

fn labels(repos: &[RepoRun]) -> Vec<String> {
    let names: Vec<&str> = repos.iter().map(RepoRun::label).collect();
    let width = names.iter().map(|name| name.len()).max().unwrap_or(0);
    names.iter().map(|name| format!("{name:<width$}")).collect()
}

fn terminal_path(dir: &Path, key: &str) -> PathBuf {
    dir.join("repos").join(key).join(TERMINAL_FILE)
}

impl LogFile {
    fn create(path: PathBuf) -> Result<Self> {
        create_parent(&path)?;
        let file = File::options().append(true).create_new(true).open(&path);
        match file {
            Ok(file) => Ok(Self { file, path }),
            Err(source) => Err(Error::Io { path, source }),
        }
    }

    /// One `write_all` per line and no buffer, so a reader of the file never waits for a flush.
    fn write(&mut self, text: &str) -> Result<()> {
        self.file
            .write_all(text.as_bytes())
            .map_err(|source| Error::Io {
                path: self.path.clone(),
                source,
            })
    }
}

/// RFC 3339 with the local offset, in seconds: `2026-11-29T14:57:42+01:00`.
fn rfc3339(time: &ZonedDateTime) -> String {
    time.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
}
