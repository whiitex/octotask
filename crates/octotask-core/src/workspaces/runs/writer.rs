//! Writes the run folder while `octok up` runs.

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use indexmap::IndexMap;
use jiff::ZonedDateTime;
use serde::Serialize;

use super::{
    LATEST, LOCK_FILE, Outcome, RepoRun, RunDir, RunSummary, SUMMARY_FILE, TIMELINE_FILE,
    files_path, is_live, list_runs, plain_text, terminal_path,
};
use crate::utils::{create_parent, lock_exclusive, write_atomic_in_existing_dir};
use crate::workspaces::workspace::workspace_name;
use crate::{Error, Home, Result};

/// Runs kept per workspace, the new one included.
const KEPT_RUNS: usize = 10;
const SCHEMA: u32 = 1;

/// One repo about to start.
pub(crate) struct RepoStart<'a> {
    pub(crate) key: &'a str,
    pub(crate) alias: Option<&'a str>,
    pub(crate) location: String,
    pub(crate) branch: Option<String>,
    pub(crate) port: Option<u16>,
    pub(crate) head: String,
    pub(crate) logs: &'a [String],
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

impl RunLog {
    /// Prunes old runs, then creates the folder, its lock, the empty terminal logs, `run.json` and `latest`.
    pub(crate) fn create(
        home: &Home,
        project: &str,
        branch: &str,
        repos: &[RepoStart],
        ports: &IndexMap<String, u16>,
    ) -> Result<Self> {
        let runs_dir = home.workspace_logs_dir(project, &workspace_name(branch));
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
        let mut summary = RunSummary::new(&id, project, branch, &started, repos);
        summary.ports = ports.clone();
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

    /// Where the log files of the repo `key` are copied.
    pub(crate) fn files_dir(&self, key: &str) -> PathBuf {
        files_path(&self.dir, key)
    }

    /// Label of the repo at `index`: alias or key, padded to the widest.
    pub(crate) fn label(&self, index: usize) -> &str {
        &self.labels[index]
    }

    /// Label of the repo at `index`, not padded.
    pub(crate) fn ports(&self) -> &IndexMap<String, u16> {
        &self.summary.ports
    }

    pub(crate) fn plain_label(&self, index: usize) -> &str {
        self.summary.repos[index].label()
    }

    pub(crate) fn terminal_log(&self, index: usize) -> &Path {
        &self.terminals[index].path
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
        let entry = format!("{time} {} | {}\n", self.labels[index], plain_text(line));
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
    fn new(
        id: &str,
        project: &str,
        branch: &str,
        started: &ZonedDateTime,
        repos: &[RepoStart],
    ) -> Self {
        Self {
            run: id.to_string(),
            project: project.to_string(),
            workspace: workspace_name(branch),
            branch: Some(branch.to_string()),
            started: rfc3339(started),
            stopped: None,
            ended: None,
            ports: IndexMap::new(),
            repos: repos.iter().map(RepoRun::new).collect(),
        }
    }
}

impl RepoRun {
    fn new(repo: &RepoStart) -> Self {
        Self {
            key: repo.key.to_string(),
            alias: repo.alias.map(str::to_string),
            location: repo.location.clone(),
            branch: repo.branch.clone(),
            port: repo.port,
            head: repo.head.clone(),
            logs: repo.logs.to_vec(),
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

/// A log file, with its path for the errors.
struct LogFile {
    file: File,
    path: PathBuf,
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
