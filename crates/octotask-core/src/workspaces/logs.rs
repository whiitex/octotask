//! The run folder of `octok up`: what each repo printed and how the run went.

use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use jiff::ZonedDateTime;
use serde::{Deserialize, Serialize};

use crate::utils::{lock_exclusive, write_atomic_in_existing_dir};
use crate::{Error, Home, Result};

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

/// One repo about to start.
pub(crate) struct RepoStart<'a> {
    pub(crate) key: &'a str,
    pub(crate) alias: Option<&'a str>,
    pub(crate) host: Option<&'a str>,
    pub(crate) branch: Option<String>,
    pub(crate) commit: String,
}

/// What `run.json` says about a run.
#[derive(Debug, Serialize)]
pub(crate) struct RunSummary {
    run: String,
    project: String,
    workspace: String,
    started: String,
    stopped: Option<String>,
    ended: Option<String>,
    repos: Vec<RepoRun>,
}

/// What `run.json` says about one repo of a run.
#[derive(Debug, Serialize)]
pub(crate) struct RepoRun {
    key: String,
    alias: Option<String>,
    location: Option<String>,
    branch: Option<String>,
    commit: String,
    ended: Option<String>,
    outcome: Option<Outcome>,
    code: Option<i32>,
    signal: Option<i32>,
}

/// The run folder being written. It stays live, so never pruned, until it is dropped.
pub(crate) struct RunLog {
    dir: PathBuf,
    summary: RunSummary,
    labels: Vec<String>,
    terminals: Vec<File>,
    timeline: File,
    _lock: File,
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
        let runs = runs(&runs_dir)?;
        prune_old_runs(&runs)?;
        let started = ZonedDateTime::now();
        let (id, dir) = create_run_dir(&runs_dir, &started, &runs)?;
        let lock = lock_exclusive(&dir.join(LOCK_FILE))?;
        let terminals = repos
            .iter()
            .map(|repo| create_file(&terminal_path(&dir, repo.key)))
            .collect::<Result<_>>()?;
        let timeline = create_file(&dir.join(TIMELINE_FILE))?;
        let log = Self {
            summary: RunSummary::new(&id, project, workspace, &started, repos),
            labels: labels(repos),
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

    pub(crate) fn exited(
        &mut self,
        index: usize,
        status: ExitStatus,
        outcome: Outcome,
    ) -> Result<()> {
        self.write_line(index, &outcome.describe(status))?;
        self.summary.repos[index].end(status, outcome);
        self.write_summary()
    }

    pub(crate) fn finish(&mut self) -> Result<()> {
        self.summary.ended = Some(rfc3339(&ZonedDateTime::now()));
        self.write_summary()
    }

    /// One `write_all` per line and no buffer, so a reader of the files never waits for a flush.
    fn write_line(&mut self, index: usize, line: &str) -> Result<()> {
        let terminal = terminal_path(&self.dir, &self.summary.repos[index].key);
        write_all(&mut self.terminals[index], &terminal, &format!("{line}\n"))?;
        let time = ZonedDateTime::now().strftime("%H:%M:%S%.3f");
        let entry = format!("{time} {} | {line}\n", self.labels[index]);
        write_all(&mut self.timeline, &self.dir.join(TIMELINE_FILE), &entry)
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
    fn new(repo: &RepoStart) -> Self {
        Self {
            key: repo.key.to_string(),
            alias: repo.alias.map(str::to_string),
            location: repo.host.map(str::to_string),
            branch: repo.branch.clone(),
            commit: repo.commit.clone(),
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
fn prune_old_runs(runs: &[(RunOrder, PathBuf)]) -> Result<()> {
    let mut finished = Vec::new();
    for (order, dir) in runs {
        if !is_live(dir)? {
            finished.push((order, dir));
        }
    }
    finished.sort_by(|(a, _), (b, _)| b.cmp(a));
    for (_, dir) in finished.into_iter().skip(KEPT_RUNS - 1) {
        match fs::remove_dir_all(dir) {
            // A folder not found was pruned first by another `octok up`.
            Err(source) if source.kind() != io::ErrorKind::NotFound => {
                return Err(Error::Io {
                    path: dir.clone(),
                    source,
                });
            }
            _ => {}
        }
    }
    Ok(())
}

/// The run folders, each with the key that orders it. Anything else is left alone.
fn runs(runs_dir: &Path) -> Result<Vec<(RunOrder, PathBuf)>> {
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
        let is_dir = entry.file_type().map_err(io_error)?.is_dir();
        let order = entry.file_name().to_str().and_then(run_order);
        if let (true, Some(order)) = (is_dir, order) {
            runs.push((order, entry.path()));
        }
    }
    Ok(runs)
}

/// The time of a run, then its `-N` suffix as a number: `20261129-145742-10` comes after `-9`.
type RunOrder = (String, u32);

fn run_order(id: &str) -> Option<RunOrder> {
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
    is_time.then(|| (time.to_string(), suffix))
}

/// Whether another `RunLog` holds the lock of the run.
fn is_live(dir: &Path) -> Result<bool> {
    let path = dir.join(LOCK_FILE);
    let lock = match File::open(&path) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(false),
        lock => lock.map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })?,
    };
    match lock.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(source)) => Err(Error::Io { path, source }),
    }
}

/// Creates the folder of a new run, named after `started`. The `-N` suffix is above the one of
/// every run of that second, pruned ones included, so the new run is always the most recent.
fn create_run_dir(
    runs_dir: &Path,
    started: &ZonedDateTime,
    runs: &[(RunOrder, PathBuf)],
) -> Result<(String, PathBuf)> {
    fs::create_dir_all(runs_dir).map_err(|source| Error::Io {
        path: runs_dir.to_path_buf(),
        source,
    })?;
    let time = started.strftime("%Y%m%d-%H%M%S").to_string();
    let same_second = runs.iter().filter(|((run_time, _), _)| *run_time == time);
    let mut suffix = same_second
        .map(|((_, suffix), _)| suffix + 1)
        .max()
        .unwrap_or(1);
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

fn labels(repos: &[RepoStart]) -> Vec<String> {
    let names: Vec<&str> = repos
        .iter()
        .map(|repo| repo.alias.unwrap_or(repo.key))
        .collect();
    let width = names.iter().map(|name| name.len()).max().unwrap_or(0);
    names.iter().map(|name| format!("{name:<width$}")).collect()
}

fn terminal_path(dir: &Path, key: &str) -> PathBuf {
    dir.join("repos").join(key).join(TERMINAL_FILE)
}

fn create_file(path: &Path) -> Result<File> {
    let io_error = |source| Error::Io {
        path: path.to_path_buf(),
        source,
    };
    let dir = path.parent().expect("log paths always have a parent");
    fs::create_dir_all(dir).map_err(io_error)?;
    File::create(path).map_err(io_error)
}

fn write_all(file: &mut File, path: &Path, text: &str) -> Result<()> {
    file.write_all(text.as_bytes()).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// RFC 3339 with the local offset, in seconds: `2026-11-29T14:57:42+01:00`.
fn rfc3339(time: &ZonedDateTime) -> String {
    time.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
}
