use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Display;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use indexmap::IndexMap;
use octotask_core::{
    Checkout, CheckoutOutcome, Commit, DevChanges, Error, ErrorKind, FetchOutcome, NewWorkspace,
    Opened, Outcome, Placement, Project, PullOutcome, Registry, Repo, RepoResult, RepoRun, Result,
    Run, RunState, Status, UpEvent, WorkspaceRepo, WorkspaceStatus, plain_text, resolve_location,
    workspace_name,
};
use serde::Serialize;
use serde_json::json;

/// How a location on this machine is written.
pub(crate) const LOCAL: &str = "local";

/// Version of the JSON documents: it changes only when a field is removed or changes meaning.
const SCHEMA: u32 = 1;

/// Exit code of a command that octok cannot read, as clap gives it.
const USAGE: u8 = 2;
/// Exit code of a command that failed for some repos and went well for the others.
const SOME_REPOS_FAILED: u8 = 6;
/// The exit code of a command stopped by Ctrl-C, as a shell reports a SIGINT.
const INTERRUPTED: u8 = 130;

/// How a command says what it did: text for people, or JSON documents on stdout.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Output {
    json: bool,
}

impl Output {
    pub(crate) fn new(json: bool) -> Self {
        Self { json }
    }

    /// Whether octok may ask a question: only a person at a terminal answers one, and sees
    /// it on stderr, and who asks for JSON is not one.
    pub(crate) fn may_ask(self) -> bool {
        !self.json && io::stdin().is_terminal() && io::stderr().is_terminal()
    }

    /// Whether octok prints text to a person at a terminal, who can watch panes.
    pub(crate) fn shows_text_at_terminal(self) -> bool {
        !self.json && io::stdout().is_terminal()
    }

    /// Refuses, with `--json`, a `command` that only works by asking at the terminal.
    pub(crate) fn needs_terminal(self, command: &'static str) -> Result<()> {
        if self.json {
            Err(Error::NeedsTerminal(command))
        } else {
            Ok(())
        }
    }

    /// Says what a command did: `value` as a document with `--json`, else what `text` prints.
    pub(crate) fn result<T: Serialize>(self, value: &T, text: impl FnOnce(&T)) {
        if self.json {
            print_document(value);
        } else {
            text(value);
        }
    }

    /// A line for people, said as soon as a step of a command is done. With `--json`
    /// the document at the end says it all.
    pub(crate) fn note(self, line: impl Display) {
        if !self.json {
            println!("{line}");
        }
    }

    /// Says why a command failed. Returns the exit code of that class of failure.
    pub(crate) fn failure(self, error: &Error) -> ExitCode {
        if self.json {
            print_document(&json!({"error": error}));
        } else if error.kind() != ErrorKind::Interrupted {
            eprintln!("error: {error}");
        }
        ExitCode::from(match error.kind() {
            ErrorKind::Other => 1,
            ErrorKind::Usage => USAGE,
            ErrorKind::NotFound => 3,
            ErrorKind::WorkAtRisk => 4,
            ErrorKind::Conflict => 5,
            ErrorKind::Unreachable => 7,
            ErrorKind::Interrupted => INTERRUPTED,
        })
    }
}

/// Says as a document why clap refused the command line. `message` is what clap prints.
pub(crate) fn print_usage_failure(message: &str) -> ExitCode {
    let message = message
        .strip_prefix("error: ")
        .unwrap_or(message)
        .trim_end();
    print_document(&json!({"error": {"code": "usage", "message": message}}));
    ExitCode::from(USAGE)
}

/// Fails if any repo failed.
pub(crate) fn report_exit_code<T>(report: &[RepoResult<T>]) -> ExitCode {
    if report.iter().any(|repo| repo.result.is_err()) {
        ExitCode::from(SOME_REPOS_FAILED)
    } else {
        ExitCode::SUCCESS
    }
}

/// What a command did for each repo of a project, or of one of its workspaces.
#[derive(Serialize)]
pub(crate) struct Report<'a, T> {
    pub(crate) project: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) workspace: Option<&'a str>,
    pub(crate) repos: Vec<RepoResult<T>>,
}

/// A project as its settings leave it.
#[derive(Serialize)]
pub(crate) struct ProjectDocument {
    project: String,
    base: String,
    location: String,
    ports: IndexMap<String, String>,
    file: PathBuf,
    /// The repos cloned again where the project moved, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) repos: Option<Vec<RepoResult<FetchOutcome>>>,
}

impl ProjectDocument {
    pub(crate) fn read(registry: &Registry, name: &str) -> Result<Self> {
        let project = registry.load_project(name)?;
        let location = project.location.as_ref();
        Ok(Self {
            location: location.map_or_else(|| LOCAL.to_string(), ToString::to_string),
            file: registry.home().project_file(name),
            project: project.name,
            base: project.base,
            ports: project.ports,
            repos: None,
        })
    }
}

/// A repo as its settings leave it, in the project or in one `workspace` only.
/// Its commands are never shown: they may hold secrets.
#[derive(Serialize)]
pub(crate) struct RepoDocument<'a> {
    project: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace: Option<&'a str>,
    repo: RepoRow<'a>,
}

impl<'a> RepoDocument<'a> {
    pub(crate) fn new(project: &'a Project, workspace: Option<&'a str>, key: &'a str) -> Self {
        Self {
            project: &project.name,
            workspace,
            repo: repo_row(project, key),
        }
    }
}

/// The settings of a project, as saved in its file: commands and env values included.
#[derive(Serialize)]
pub(crate) struct ProjectConfig {
    file: PathBuf,
    config: Project,
}

impl ProjectConfig {
    pub(crate) fn read(registry: &Registry, name: &str) -> Result<Self> {
        Ok(Self {
            file: registry.home().project_file(name),
            config: registry.load_project(name)?,
        })
    }
}

/// The settings of a repo, and those it has in each workspace that has any.
#[derive(Serialize)]
pub(crate) struct RepoConfig<'a> {
    project: &'a str,
    key: &'a str,
    config: &'a Repo,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    workspaces: BTreeMap<&'a str, &'a WorkspaceRepo>,
}

impl<'a> RepoConfig<'a> {
    /// `repo` is a key or an alias.
    pub(crate) fn new(project: &'a Project, repo: &str) -> Result<Self> {
        let key = project.resolve_repo(repo)?;
        let workspaces = project
            .workspaces
            .iter()
            .filter_map(|(name, settings)| Some((name.as_str(), settings.repos.get(key)?)))
            .collect();
        Ok(Self {
            project: &project.name,
            key,
            config: &project.repos[key],
            workspaces,
        })
    }
}

/// `api=9100 web=23411`.
pub(crate) fn ports_text(ports: &IndexMap<String, u16>) -> String {
    let pairs = ports.iter().map(|(name, port)| format!("{name}={port}"));
    pairs.collect::<Vec<_>>().join(" ")
}

/// Prints a document as YAML, for people: the format of the project file, each value on
/// one line.
pub(crate) fn print_yaml<T: Serialize>(document: &T) {
    let options = serde_saphyr::ser_options! { prefer_block_scalars: false };
    let yaml = serde_saphyr::to_string_with_options(document, options);
    print!("{}", yaml.expect("a document always serializes"));
}

pub(crate) fn print_projects(out: Output, projects: &[String], default: Option<&str>) {
    let document = json!({"default": default, "projects": projects});
    out.result(&document, |_| {
        if projects.is_empty() {
            println!("no projects yet: create one with `octok project init <name>`");
        }
        for name in projects {
            let marker = if default == Some(name.as_str()) {
                "*"
            } else {
                " "
            };
            println!("{marker} {name}");
        }
    });
}

pub(crate) fn print_repos(out: Output, project: &Project) {
    let rows: Vec<RepoRow> = project
        .repos
        .keys()
        .map(|key| repo_row(project, key))
        .collect();
    let document = json!({"project": project.name, "repos": rows});
    out.result(&document, |_| {
        if rows.is_empty() {
            println!(
                "no repos in {}: add one with `octok repo add <url>`",
                project.name
            );
        } else {
            print_repos_table(&rows);
        }
    });
}

pub(crate) fn print_fetch_report(project: &Project, report: &[RepoResult<FetchOutcome>]) {
    print_report(project, report, |_| "fetched".to_string());
}

pub(crate) fn print_open_report(project: &Project, report: &[RepoResult<Opened>]) {
    print_report(project, report, |opened| format!("opened {}", opened.path));
}

pub(crate) fn print_pull_report(project: &Project, report: &[RepoResult<PullOutcome>]) {
    print_report(project, report, |outcome| {
        pull_message(*outcome).to_string()
    });
}

/// Says what opening the workspace of `branch` did. As text, only the path goes to
/// stdout, so `cd "$(octok branch <name>)"` works.
pub(crate) fn print_workspace(
    out: Output,
    project_name: &str,
    branch: &str,
    workspace: &NewWorkspace,
) {
    #[derive(Serialize)]
    struct Document<'a> {
        project: &'a str,
        workspace: String,
        #[serde(flatten)]
        opened: &'a NewWorkspace,
    }
    let document = Document {
        project: project_name,
        workspace: workspace_name(branch),
        opened: workspace,
    };
    out.result(&document, |_| {
        print_new_workspace(project_name, branch, workspace);
        println!("{}", workspace.path.display());
    });
}

/// Says on stderr what creating or completing a workspace did. Silent when the workspace
/// was already complete.
fn print_new_workspace(project_name: &str, branch: &str, workspace: &NewWorkspace) {
    let created = workspace.repos_with(CheckoutOutcome::Created);
    let tracked = workspace.repos_with(CheckoutOutcome::Tracked);
    let restored = workspace.repos_with(CheckoutOutcome::Restored);
    let kept = workspace.repos_with(CheckoutOutcome::Kept);
    if created.is_empty() && tracked.is_empty() && restored.is_empty() {
        return;
    }
    if kept.is_empty() && restored.is_empty() {
        eprintln!("created workspace `{branch}` in {project_name}");
    } else {
        eprintln!("completed workspace `{branch}` in {project_name}");
    }
    if !restored.is_empty() {
        eprintln!("  branch restored from the cache: {}", restored.join(", "));
    }
    if !tracked.is_empty() {
        eprintln!("  branch from the remote: {}", tracked.join(", "));
    }
    let only_new_branches = kept.is_empty() && tracked.is_empty() && restored.is_empty();
    if !created.is_empty() && !only_new_branches {
        eprintln!("  new branch from the base: {}", created.join(", "));
    }
    for repo in workspace
        .repos
        .iter()
        .filter(|repo| repo.on_another_machine)
    {
        eprintln!("  {}: {}", repo.key, repo.path.display());
    }
}

/// Prints one line per repo on stdout and the errors on stderr.
fn print_report<T>(project: &Project, report: &[RepoResult<T>], describe: impl Fn(&T) -> String) {
    let labels: Vec<String> = report
        .iter()
        .map(|repo| project_repo_label(project, &repo.key))
        .collect();
    let label_width = max_width(labels.iter().map(String::as_str));
    for (repo, label) in report.iter().zip(labels) {
        match &repo.result {
            Ok(outcome) => println!("{label:label_width$}  {}", describe(outcome)),
            Err(error) => {
                println!("{label:label_width$}  failed");
                eprintln!("error: {label}: {error}");
            }
        }
    }
}

/// Reads `--location` values, `<location>` or `<repo>=<location>`, and reaches their machines.
pub(crate) fn placement_from(project: &Project, values: &[impl AsRef<str>]) -> Result<Placement> {
    let flags = parse_placement(project, values)?;
    Ok(Placement {
        workspace: flags.workspace.map(resolve_location).transpose()?,
        repos: flags
            .repos
            .into_iter()
            .map(|(key, location)| Ok((key.to_string(), resolve_location(location)?)))
            .collect::<Result<_>>()?,
    })
}

/// Checks `--location` values without reaching any machine: the repos, and no target given twice.
pub(crate) fn parse_placement<'a>(
    project: &'a Project,
    values: &'a [impl AsRef<str>],
) -> Result<PlacementFlags<'a>> {
    let mut whole: Option<&str> = None;
    let mut repos: Vec<(&str, &str)> = Vec::new();
    for value in values {
        match split_repo_location(value.as_ref()) {
            Some((repo, location)) => {
                let key = project.resolve_repo(repo)?;
                if repos.iter().any(|(given, _)| *given == key) {
                    return Err(Error::LocationGivenTwice(Some(key.to_string())));
                }
                repos.push((key, location));
            }
            None if whole.is_some() => return Err(Error::LocationGivenTwice(None)),
            None => whole = Some(value.as_ref()),
        }
    }
    Ok(PlacementFlags {
        workspace: whole,
        repos,
    })
}

/// `--location` values checked but not resolved: the whole workspace's, then each repo's by key.
pub(crate) struct PlacementFlags<'a> {
    workspace: Option<&'a str>,
    repos: Vec<(&'a str, &'a str)>,
}

/// `<repo>=<location>`: keys, aliases and hosts have neither `=` nor `:`, and a path may.
fn split_repo_location(value: &str) -> Option<(&str, &str)> {
    let (repo, location) = value.split_once('=')?;
    (!repo.contains(':')).then_some((repo, location))
}

/// The output of the repos goes to stdout, and what octok says about them to stderr.
pub(crate) fn print_up_event(labels: &HashMap<String, String>, event: UpEvent) {
    match event {
        UpEvent::Output { repo, line } => println!("{} | {}", labels[repo], for_stdout(line)),
        UpEvent::Exited {
            repo,
            status,
            outcome,
        } => eprintln!("{} | {}", labels[repo], outcome.describe(status)),
        UpEvent::Warning { message } => eprintln!("warning: {message}"),
    }
}

/// As text, how each repo ended, or what the repo `key` printed; the document never holds a log.
pub(crate) fn print_run(out: Output, run: &Run, key: Option<&str>) -> Result<()> {
    match key {
        Some(key) if !out.json => copy_to_stdout(&run.terminal_log(key)),
        _ => {
            out.result(&run_document(run, key), |_| print_run_rows(run));
            Ok(())
        }
    }
}

/// Lists what is saved of the dev changes of each repo, as text with the diff of the
/// tracked files when `with_diff`. The files git does not track are only named, in the
/// document too: they hold secrets.
pub(crate) fn print_dev_changes(
    out: Output,
    project: &Project,
    repos: &[DevChanges],
    with_diff: bool,
) {
    let rows: Vec<_> = repos
        .iter()
        .map(|changes| {
            json!({
                "key": changes.repo,
                "alias": repo_alias(project, &changes.repo),
                "changed": changes.changed,
                "new": changes.new,
                "diff": changes.diff,
            })
        })
        .collect();
    let document = json!({"project": project.name, "repos": rows});
    out.result(&document, |_| {
        print_dev_changes_text(project, repos, with_diff);
    });
}

fn print_dev_changes_text(project: &Project, repos: &[DevChanges], with_diff: bool) {
    for changes in repos {
        println!("{}", project_repo_label(project, &changes.repo));
        if changes.changed.is_empty() && changes.new.is_empty() {
            println!("  no dev changes");
        }
        for path in &changes.changed {
            println!("  changed  {path}");
        }
        for path in &changes.new {
            println!("  new      {path}");
        }
        if with_diff && !changes.diff.is_empty() {
            println!("\n{}\n", changes.diff);
        }
    }
}

/// How a repo is shown: its key, followed by the alias when it has one.
pub(crate) fn repo_label(key: &str, alias: Option<&str>) -> String {
    match alias {
        Some(alias) => format!("{key} ({alias})"),
        None => key.to_string(),
    }
}

pub(crate) fn print_status(status: &Status) {
    println!("project: {}\n", status.project);
    print_status_repos(status);
    println!();
    print_status_workspaces(status);
    print_orphan_caches(status);
}

/// `run.json` with the state and the paths of the run and of each repo, `key` only when given.
pub(crate) fn run_document(run: &Run, key: Option<&str>) -> serde_json::Value {
    let repos: Vec<serde_json::Value> = run
        .summary
        .repos
        .iter()
        .filter(|repo| key.is_none_or(|key| repo.key == key))
        .map(|repo| {
            let mut document = json!(repo);
            document["terminal"] = json!(run.terminal_log(&repo.key));
            let has_logs = !repo.logs.is_empty();
            document["files"] = json!(has_logs.then(|| run.files_dir(&repo.key)));
            document
        })
        .collect();
    let mut document = json!(run.summary);
    document["repos"] = json!(repos);
    document["state"] = json!(run.state);
    document["path"] = json!(run.path);
    document
}

/// `<label>  <how it ended>  <terminal log>` for each repo, then the run folder.
fn print_run_rows(run: &Run) {
    let repos = &run.summary.repos;
    let labels: Vec<&str> = repos.iter().map(RepoRun::label).collect();
    let ends: Vec<String> = repos
        .iter()
        .map(|repo| how_it_ended(repo, run.state))
        .collect();
    let label_width = max_width(labels.iter().copied());
    let end_width = max_width(ends.iter().map(String::as_str));
    for ((repo, label), end) in repos.iter().zip(labels).zip(ends) {
        let terminal = run.terminal_log(&repo.key);
        println!(
            "{label:label_width$}  {end:end_width$}  {}",
            terminal.display()
        );
    }
    println!("{}", run.path.display());
}

/// Every live run: a line with its project and branch, then a row per repo with its address.
pub(crate) fn print_services(out: Output, runs: &[Run]) {
    let runs_documents: Vec<_> = runs.iter().map(|run| run_document(run, None)).collect();
    out.result(&json!({"runs": runs_documents}), |_| {
        if runs.is_empty() {
            println!("no `octok up` is running");
        }
        for run in runs {
            print!("{}", service_rows(run));
        }
    });
}

/// The line of a run with its project and branch, then a row per repo with its address.
pub(crate) fn service_rows(run: &Run) -> String {
    let summary = &run.summary;
    let mut other_ports = summary.ports.clone();
    other_ports.retain(|_, port| !summary.repos.iter().any(|repo| repo.port == Some(*port)));
    let mut rows = format!("[{}]  {}", summary.project, summary.shown_branch());
    if !other_ports.is_empty() {
        rows += &format!("  ports: {}", ports_text(&other_ports));
    }
    rows.push('\n');
    let labels: Vec<&str> = summary.repos.iter().map(RepoRun::label).collect();
    let states: Vec<String> = summary
        .repos
        .iter()
        .map(|repo| how_it_ended(repo, run.state))
        .collect();
    let label_width = max_width(labels.iter().copied());
    let location_width = max_width(summary.repos.iter().map(|repo| repo.location.as_str()));
    let state_width = max_width(states.iter().map(String::as_str));
    for ((repo, label), state) in summary.repos.iter().zip(labels).zip(states) {
        let location = &repo.location;
        rows += &match address_of(repo) {
            Some(address) => format!(
                "  {label:label_width$}  {location:location_width$}  {state:state_width$}  {address}\n"
            ),
            None => format!("  {label:label_width$}  {location:location_width$}  {state}\n"),
        };
    }
    rows
}

/// `<label>: <state>` for each repo of the runs of a workspace, `runs` being newest first:
/// only the last start of a repo is shown.
pub(crate) fn print_service_addresses(runs: &[Run]) {
    let mut shown = HashSet::new();
    for run in runs {
        for repo in &run.summary.repos {
            if !shown.insert(&repo.key) {
                continue;
            }
            let state = how_it_ended(repo, run.state);
            match address_of(repo) {
                Some(address) => println!("{}: {state} at {address}", repo.label()),
                None => println!("{}: {state}", repo.label()),
            }
        }
    }
}

/// `<host>:<port>` of a repo that has a port and has not ended.
fn address_of(repo: &RepoRun) -> Option<String> {
    let port = repo.port.filter(|_| repo.outcome.is_none())?;
    Some(format!("{}:{port}", host_of(repo)))
}

/// The machine of the repo, without the user that `ssh` takes before it.
fn host_of(repo: &RepoRun) -> &str {
    match repo.location.split_once(':') {
        Some((host, _)) => host.rsplit('@').next().unwrap_or(host),
        None => "localhost",
    }
}

/// A repo without an outcome is still running, or was when octok was killed.
fn how_it_ended(repo: &RepoRun, state: RunState) -> String {
    match repo.outcome {
        None if state == RunState::Running => "running".into(),
        None => "interrupted".into(),
        Some(Outcome::Succeeded) => "succeeded".into(),
        Some(Outcome::Failed) => match (repo.code, repo.signal) {
            (Some(code), _) => format!("failed (exit code {code})"),
            (None, Some(signal)) => format!("failed (signal {signal})"),
            (None, None) => "failed".into(),
        },
        Some(Outcome::Stopped) => "stopped".into(),
        Some(Outcome::Killed) => "killed".into(),
    }
}

fn copy_to_stdout(path: &Path) -> Result<()> {
    let io_error = |source| Error::Io {
        path: path.to_path_buf(),
        source,
    };
    let text = fs::read_to_string(path).map_err(io_error)?;
    io::stdout()
        .lock()
        .write_all(for_stdout(&text).as_bytes())
        .map_err(io_error)
}

/// `text` as stdout shows it: with its colors only at a terminal.
fn for_stdout(text: &str) -> std::borrow::Cow<'_, str> {
    if io::stdout().is_terminal() {
        text.into()
    } else {
        plain_text(text)
    }
}

/// One JSON document on one line of stdout: `value` with the version of the documents.
fn print_document<T: Serialize>(value: &T) {
    #[derive(Serialize)]
    struct Document<'a, T> {
        schema: u32,
        #[serde(flatten)]
        body: &'a T,
    }
    let document = Document {
        schema: SCHEMA,
        body: value,
    };
    let line = serde_json::to_string(&document).expect("a document is plain data");
    println!("{line}");
}

#[derive(Serialize)]
struct RepoRow<'a> {
    key: &'a str,
    alias: Option<&'a str>,
    url: &'a str,
    /// The base branch in effect: the repo's own, else the project's.
    base: &'a str,
    location: String,
    logs: &'a [String],
}

fn repo_row<'a>(project: &'a Project, key: &'a str) -> RepoRow<'a> {
    let repo = &project.repos[key];
    RepoRow {
        key,
        alias: repo.alias.as_deref(),
        url: &repo.url,
        base: project.effective_base(repo),
        location: project.effective_location(key, None).to_string(),
        logs: &repo.logs,
    }
}

fn print_repos_table(rows: &[RepoRow]) {
    let labels: Vec<String> = rows
        .iter()
        .map(|row| repo_label(row.key, row.alias))
        .collect();
    let label_width = max_width(labels.iter().map(String::as_str));
    let base_width = max_width(rows.iter().map(|row| row.base));
    // A project that lives on this machine only keeps the table it always had.
    let all_local = rows.iter().all(|row| row.location == LOCAL);
    let url_width = max_width(rows.iter().map(|row| row.url));
    for (row, label) in rows.iter().zip(labels) {
        if all_local {
            println!(
                "{label:label_width$}  {:base_width$}  {}",
                row.base, row.url
            );
        } else {
            println!(
                "{label:label_width$}  {:base_width$}  {:url_width$}  {}",
                row.base, row.url, row.location
            );
        }
    }
}

fn pull_message(outcome: PullOutcome) -> &'static str {
    match outcome {
        PullOutcome::Updated => "updated",
        PullOutcome::UpToDate => "up to date",
        PullOutcome::NoRemoteBranch => "skipped: branch is not on the remote yet",
        PullOutcome::Diverged => "skipped: diverged from the remote branch",
        PullOutcome::Detached => "skipped: detached HEAD",
        PullOutcome::NoWorktree => "skipped: no worktree in this workspace",
    }
}

fn print_status_repos(status: &Status) {
    if status.repos.is_empty() {
        println!("repos: none (add one with `octok repo add <url>`)");
        return;
    }
    println!("repos:");
    let labels: Vec<String> = status
        .repos
        .iter()
        .map(|repo| repo_label(&repo.key, repo.alias.as_deref()))
        .collect();
    let label_width = max_width(labels.iter().map(String::as_str));
    let base_width = max_width(status.repos.iter().map(|repo| repo.base.as_str()));
    let sha_width = sha_width(status.repos.iter().filter_map(|repo| repo.commit.as_ref()));
    for (repo, label) in status.repos.iter().zip(labels) {
        let commit = match &repo.commit {
            Some(commit) => commit_line(commit, sha_width),
            None if repo.cached => format!("branch `{}` is not on the remote", repo.base),
            None => "not fetched (run `octok fetch`)".to_string(),
        };
        let place = if repo.location == LOCAL {
            String::new()
        } else {
            format!("  [{}]", repo.location)
        };
        println!(
            "  {label:label_width$}  {:base_width$}  {commit}{place}",
            repo.base
        );
    }
}

fn print_status_workspaces(status: &Status) {
    if status.workspaces.is_empty() {
        println!("workspaces: none (create one with `octok branch <name>`)");
        return;
    }
    println!("workspaces:");
    for workspace in &status.workspaces {
        let branch = workspace.own_branch().unwrap_or(&workspace.name);
        println!("  {branch}  {}", workspace.path.display());
        print_checkouts(status, workspace);
    }
}

/// One row per repo of the project, so a repo without a worktree stands out.
fn print_checkouts(status: &Status, workspace: &WorkspaceStatus) {
    let checkout_of = |key: &str| workspace.checkouts.iter().find(|c| c.repo == key);
    let readable = || workspace.checkouts.iter().filter(|c| c.commit.is_some());
    let labels: Vec<String> = status
        .repos
        .iter()
        .map(|repo| repo_label(&repo.key, repo.alias.as_deref()))
        .collect();
    let label_width = max_width(labels.iter().map(String::as_str));
    let branch_width = max_width(readable().map(branch_label));
    let sha_width = sha_width(readable().filter_map(|c| c.commit.as_ref()));
    let workspace_branch = workspace.own_branch().unwrap_or("<branch>");
    for (repo, label) in status.repos.iter().zip(labels) {
        let detail = match checkout_of(&repo.key) {
            None => format!("no worktree: add it with `octok checkout {workspace_branch}`"),
            Some(checkout) => match &checkout.commit {
                Some(commit) => format!(
                    "{:branch_width$}  {}{}{}",
                    branch_label(checkout),
                    commit_line(commit, sha_width),
                    unpublished(checkout),
                    place_elsewhere(workspace, checkout)
                ),
                None => format!(
                    "cannot be read: {}",
                    last_line(
                        &checkout
                            .error
                            .as_ref()
                            .map(ToString::to_string)
                            .unwrap_or_default()
                    )
                ),
            },
        };
        println!("    {label:label_width$}  {detail}");
    }
}

/// The path of a worktree that is not under the folder shown for its workspace:
/// it lives on another machine.
fn place_elsewhere(workspace: &WorkspaceStatus, checkout: &Checkout) -> String {
    if checkout.path.starts_with(&workspace.path) {
        String::new()
    } else {
        format!("  [{}]", checkout.path.display())
    }
}

/// Marks a branch that the remote does not have: a new one, not pushed yet.
fn unpublished(checkout: &Checkout) -> &'static str {
    if checkout.branch.is_some() && !checkout.on_remote {
        "  [not on the remote]"
    } else {
        ""
    }
}

fn branch_label(checkout: &Checkout) -> &str {
    checkout.branch.as_deref().unwrap_or("(detached)")
}

fn print_orphan_caches(status: &Status) {
    if status.orphan_caches.is_empty() {
        return;
    }
    println!("\norphan caches (not in the project file):");
    for path in &status.orphan_caches {
        println!("  {}", path.display());
    }
}

fn project_repo_label(project: &Project, key: &str) -> String {
    repo_label(key, repo_alias(project, key))
}

fn repo_alias<'a>(project: &'a Project, key: &str) -> Option<&'a str> {
    project
        .repos
        .get(key)
        .and_then(|repo| repo.alias.as_deref())
}

/// The tool's own message: octok's summary of the failed command comes before it.
fn last_line(error: &str) -> &str {
    error.lines().last().unwrap_or_default()
}

/// git abbreviates hashes to different lengths depending on the repo.
fn commit_line(commit: &Commit, sha_width: usize) -> String {
    format!(
        "{:sha_width$}  {} ({})",
        commit.sha, commit.subject, commit.age
    )
}

fn sha_width<'a>(commits: impl Iterator<Item = &'a Commit>) -> usize {
    max_width(commits.map(|commit| commit.sha.as_str()))
}

pub(crate) fn max_width<'a>(values: impl Iterator<Item = &'a str>) -> usize {
    values.map(str::len).max().unwrap_or(0)
}
