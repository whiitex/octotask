//! Reads the run folders for `octok logs`.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::Serialize;

use super::{RunDir, RunSummary, SUMMARY_FILE, files_path, is_live, list_runs, terminal_path};
use crate::workspaces::workspace::{members_of_existing, workspace_name};
use crate::{Error, Home, Project, Result};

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

    /// Where the log files of the repo are copied, whether it has any or not.
    pub fn files_dir(&self, key: &str) -> PathBuf {
        files_path(&self.path, key)
    }

    /// A lock that cannot be probed is taken as nobody's, as pruning does.
    fn with_state(path: PathBuf, summary: RunSummary) -> Self {
        let state = if summary.ended.is_some() {
            RunState::Ended
        } else if matches!(is_live(&path), Ok(true)) {
            RunState::Running
        } else {
            RunState::Interrupted
        };
        Self {
            path,
            state,
            summary,
        }
    }
}

/// The run `id` of the workspace of `branch`, or its last one; with `repo`, a key, the last one that started it.
pub fn find_run(
    home: &Home,
    project: &Project,
    branch: &str,
    id: Option<&str>,
    repo: Option<&str>,
) -> Result<Run> {
    let runs = list_runs(&home.workspace_logs_dir(&project.name, &workspace_name(branch)))?;
    match id {
        Some(id) => run_by_id(runs, branch, id, repo),
        None => last_run(home, project, runs, branch, repo),
    }
}

/// The runs that an `octok up` holds now, of every project and workspace.
pub fn live_runs(home: &Home) -> Result<Vec<Run>> {
    let mut live = Vec::new();
    for project in sub_dirs(&home.logs_root())? {
        for workspace in sub_dirs(&project)? {
            live.extend(live_runs_in(&workspace)?);
        }
    }
    Ok(live)
}

/// The runs of one workspace that an `octok up` holds now, newest first.
pub fn live_runs_of(home: &Home, project: &str, workspace: &str) -> Result<Vec<Run>> {
    live_runs_in(&home.workspace_logs_dir(project, workspace))
}

/// The port chosen for each name by the last run of the workspace that chose one.
pub(crate) fn last_ports(
    home: &Home,
    project: &str,
    workspace: &str,
) -> Result<IndexMap<String, u16>> {
    let mut ports = IndexMap::new();
    for run in list_runs(&home.workspace_logs_dir(project, workspace))? {
        for (name, port) in read_summary(&run.path)?
            .map(|s| s.ports)
            .unwrap_or_default()
        {
            ports.entry(name).or_insert(port);
        }
    }
    Ok(ports)
}

fn live_runs_in(runs_dir: &Path) -> Result<Vec<Run>> {
    let mut live = Vec::new();
    for run in list_runs(runs_dir)? {
        if is_live(&run.path)?
            && let Some(summary) = read_summary(&run.path)?
        {
            live.push(Run::with_state(run.path, summary));
        }
    }
    Ok(live)
}

/// The folders in `dir`, none when it does not exist.
fn sub_dirs(dir: &Path) -> Result<Vec<PathBuf>> {
    let io_error = |source| Error::Io {
        path: dir.to_path_buf(),
        source,
    };
    let entries = match fs::read_dir(dir) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(io_error)?,
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_error)?;
        if entry.file_type().map_err(io_error)?.is_dir() {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    Ok(dirs)
}

impl RunSummary {
    fn started_repo(&self, key: &str) -> bool {
        self.repos.iter().any(|repo| repo.key == key)
    }
}

/// The run folder named `id`, compared with the names only so that `id` never leads elsewhere.
fn run_by_id(runs: Vec<RunDir>, branch: &str, id: &str, repo: Option<&str>) -> Result<Run> {
    let not_found = |repo: Option<&str>| Error::RunNotFound {
        workspace: branch.to_string(),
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
    Ok(Run::with_state(dir, summary))
}

/// The last run, or the last one that started `repo`.
fn last_run(
    home: &Home,
    project: &Project,
    runs: Vec<RunDir>,
    branch: &str,
    repo: Option<&str>,
) -> Result<Run> {
    for run in runs {
        match read_summary(&run.path)? {
            Some(summary) if repo.is_none_or(|key| summary.started_repo(key)) => {
                return Ok(Run::with_state(run.path, summary));
            }
            _ => {}
        }
    }
    // Only now, so that reading a run never reaches another machine.
    members_of_existing(home, project, branch)?;
    Err(Error::NoRuns {
        workspace: branch.to_string(),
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
