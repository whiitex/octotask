//! Core library for `octok`: project configuration, the on-disk registry and the git and gh adapters.

mod adapters;
mod config;
mod error;
mod home;
mod utils;
mod workspaces;

pub use adapters::{
    Commit, Editor, Gh, Git, OriginBranches, Pane, PaneSpec, PullRequest, Ssh, SshSettings,
    Terminal, copy_files, require_rsync, resolve_location, ssh_config_hosts,
};
pub use config::{
    Allowed, Location, Project, Registry, Repo, WorkspaceRepo, WorkspaceSettings,
    repo_key_from_url, validate_branch,
};
pub use error::{Error, ErrorKind, Result};
pub use home::Home;
pub use workspaces::{
    Checkout, CheckoutOutcome, DevChanges, FetchOutcome, Force, NewCheckout, NewRepo, NewWorkspace,
    Opened, Outcome, Panes, Placement, PullOutcome, RepoChanges, RepoResult, RepoRun, RepoStatus,
    Run, RunState, RunSummary, Running, SessionWorkspace, Status, Stopper, UpEvent,
    WorkspaceRepoChanges, WorkspaceStatus, check_remote_branch, checkout_workspace,
    create_workspace, dev_changes, fetch_repos, find_run, live_runs, live_runs_of,
    locate_workspace, open_panes, open_workspace, plain_text, pull_workspace, register_repo,
    remember_session, remove_project, remove_workspace, remove_workspace_and_logs,
    review_workspace, save_dev_changes, session_workspace, set_project_location, start_workspace,
    status, unregister_repo, update_repo, update_workspace_repo, workspace_name, workspace_path,
};
