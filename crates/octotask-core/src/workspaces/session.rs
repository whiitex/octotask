use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::workspace::{locate_workspace, shown_branch, workspace_name};
use crate::adapters::Files;
use crate::utils::write_atomic;
use crate::{Error, Git, Home, Location, Registry, Result};

/// The workspace a session of a coding agent works in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionWorkspace {
    pub project: String,
    /// What `--branch` takes for this workspace.
    pub branch: String,
}

/// Saves that `session` works in `workspace`, over the one it had.
pub fn remember_session(home: &Home, session: &str, workspace: &SessionWorkspace) -> Result<()> {
    let document = serde_json::to_string(workspace).expect("a session is plain data");
    write_atomic(&home.session_file(session), &document)
}

/// The workspace saved for `session`, else the one that contains `dir`.
/// Never reaches another machine.
pub fn session_workspace(
    home: &Home,
    session: Option<&str>,
    dir: Option<&Path>,
) -> Result<Option<SessionWorkspace>> {
    let saved = match session {
        Some(session) => read_session(&home.session_file(session))?,
        None => None,
    };
    match (saved, dir) {
        (None, Some(dir)) => workspace_of_dir(home, dir),
        (saved, _) => Ok(saved),
    }
}

/// Forgets the sessions of one workspace of the project, or of all of them.
pub(super) fn forget_sessions(home: &Home, project: &str, workspace: Option<&str>) -> Result<()> {
    let dir = home.sessions_dir();
    for entry in Files::new(&Location::Local).entries(&dir)? {
        let path = dir.join(entry.name);
        // One that cannot be read is of no known workspace.
        let Ok(Some(saved)) = read_session(&path) else {
            continue;
        };
        let is_of_workspace = workspace.is_none_or(|name| workspace_name(&saved.branch) == name);
        if saved.project == project && is_of_workspace {
            fs::remove_file(&path).map_err(|source| Error::Io { path, source })?;
        }
    }
    Ok(())
}

/// The branch is the one saved for a review, else the one of the checkouts that names the
/// workspace, else the name itself.
fn workspace_of_dir(home: &Home, dir: &Path) -> Result<Option<SessionWorkspace>> {
    let Some((project, name)) = locate_workspace(home, dir) else {
        return Ok(None);
    };
    let folder = home.workspace_dir(&project, &name);
    let checked_out = Files::new(&Location::Local)
        .entries(&folder)?
        .into_iter()
        .filter(|entry| entry.is_dir)
        .filter_map(|entry| {
            let git = Git::at(&Location::Local, folder.join(entry.name));
            git.current_branch().ok().flatten()
        });
    // A project file that cannot be read still leaves the checkouts to look at.
    let settings = Registry::new(home.clone()).load_project(&project).ok();
    let branch = shown_branch(settings.as_ref(), &name, checked_out);
    Ok(Some(SessionWorkspace { project, branch }))
}

fn read_session(path: &Path) -> Result<Option<SessionWorkspace>> {
    let text = match fs::read_to_string(path) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        text => text.map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?,
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|error| Error::Parse {
            path: path.to_path_buf(),
            message: error.to_string(),
        })
}
