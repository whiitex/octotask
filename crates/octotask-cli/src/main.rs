mod controls;
mod docs;
mod prompts;
mod theme;
mod utils;
mod widgets;

use std::cell::Cell;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::{ArgGroup, Args, CommandFactory, Parser, Subcommand};
use octotask_core::{
    Editor, Error, Force, Gh, Git, Home, Location, NewRepo, NewWorkspace, OriginBranches, Outcome,
    Panes, Placement, Project, PullRequest, Registry, RepoChanges, Result, Running,
    SessionWorkspace, Ssh, Terminal, UpEvent, WorkspaceRepoChanges, check_remote_branch,
    checkout_workspace, create_workspace, dev_changes, fetch_repos, find_run, live_runs,
    live_runs_of, open_panes, open_workspace, pull_workspace, register_repo, remember_session,
    remove_project, remove_workspace, remove_workspace_and_logs, resolve_location,
    review_workspace, save_dev_changes, session_workspace, set_project_location, start_workspace,
    status, unregister_repo, update_repo, update_workspace_repo, validate_branch, workspace_name,
    workspace_path,
};
use serde::Deserialize;
use serde_json::json;

use controls::{Controls, Keys, Request};
use prompts::{
    DEFAULT_BASE, RepoSettings, ask_location, ask_placement, ask_project_base, ask_repo_base,
    ask_repo_settings, ask_what_to_review,
};
use theme::keys_line;
use utils::{
    Output, ProjectConfig, ProjectDocument, RepoConfig, RepoDocument, Report, parse_placement,
    placement_from, ports_text, print_dev_changes, print_fetch_report, print_open_report,
    print_projects, print_pull_report, print_repos, print_run, print_service_addresses,
    print_services, print_status, print_up_event, print_usage_failure, print_workspace, print_yaml,
    repo_label, report_exit_code, run_document, service_rows,
};
use widgets::Spinner;

/// Exit code of a command ended by Ctrl-C, as shells report it.
const INTERRUPTED: u8 = 130;

/// octotask: multi-repo workspaces: one command for branches, PRs and services across repos.
#[derive(Parser)]
#[command(name = "octok", version)]
struct Cli {
    /// Project to act on (defaults to the one set with `octok project use`)
    #[arg(short, long, global = true)]
    project: Option<String>,

    /// Print one JSON document on stdout instead of text, and never ask a question
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Manage projects (groups of repos)
    #[command(subcommand)]
    Project(ProjectCommand),
    /// Manage the repos registered in a project
    #[command(subcommand)]
    Repo(RepoCommand),
    /// Fetch every repo of the project, cloning the ones not cached yet
    Fetch,
    /// Create a workspace: one worktree per repo, on a new branch from the up-to-date base
    ///
    /// On a workspace that already exists, adds the worktrees it lacks: this completes an
    /// interrupted creation and brings in the repos registered later. Refuses a branch
    /// that is already on a remote: `octok checkout <branch>` is for that.
    Branch {
        /// Name of the new branch
        name: String,
        /// Machine where the workspace lives, whatever the repos and the project say: `local`,
        /// `<host>` or `<host>:<path>`. Give `<repo>=<location>` for one repo alone; repeatable
        #[arg(long)]
        location: Vec<String>,
        /// Create the workspace even if some dev changes no longer apply: the files they
        /// are for are left as they are in git
        #[arg(long)]
        allow_stale_dev: bool,
    },
    /// Delete a workspace: its worktrees, its folder and the local branches
    Rm {
        /// Also discard uncommitted changes and unpushed commits
        #[arg(long)]
        force: bool,
        /// Also delete the logs of its runs, which stay otherwise
        #[arg(long)]
        logs: bool,
        /// Branch of the workspace
        branch: String,
    },
    /// Print the path of the workspace of a branch, creating it when the branch is on a remote
    ///
    /// Use it as `cd "$(octok checkout feat/login)"`. When the workspace is not there
    /// yet, a repo that has the branch on its remote gets it, and any other repo gets a
    /// new branch from its base. On a workspace that lacks some worktrees, adds them.
    Checkout {
        /// Create a new branch, like `octok branch`
        #[arg(short = 'b')]
        create: bool,
        /// Branch of the workspace
        branch: String,
        /// Machine where the workspace lives, whatever the repos and the project say: `local`,
        /// `<host>` or `<host>:<path>`. Give `<repo>=<location>` for one repo alone; repeatable
        #[arg(long)]
        location: Vec<String>,
        /// Create the workspace even if some dev changes no longer apply: the files they
        /// are for are left as they are in git
        #[arg(long)]
        allow_stale_dev: bool,
    },
    /// Fetch, then fast-forward each worktree of a workspace to its remote branch
    Pull {
        /// Branch of the workspace (defaults to the workspace of the current directory)
        branch: Option<String>,
    },
    /// Start the repos of a workspace, each with its `run` command, until Ctrl-C
    ///
    /// In WezTerm and Ghostty each repo is shown in a pane of its own. Elsewhere every line
    /// a repo prints is shown with the name of the repo in front. A repo without a `run`
    /// command is not started. At a terminal, `r` stops them all and starts them again,
    /// and `s` shows where each one runs.
    Up {
        /// Keys or aliases of the repos to start (defaults to every repo with a `run` command)
        repos: Vec<String>,
        /// Branch of the workspace (defaults to the workspace of the current directory)
        #[arg(short, long)]
        branch: Option<String>,
        /// Show the output of every repo here, also in a terminal where octok opens a pane per repo
        #[arg(long)]
        inline: bool,
        /// Run the `setup` command of the repos even when it is up to date
        #[arg(long)]
        setup: bool,
        /// Run the `build` command of the repos even when it is up to date
        #[arg(long)]
        build: bool,
    },
    /// Show the last run of a workspace: how each repo ended and where its output is
    Logs {
        /// Key or alias of the repo whose output to print
        repo: Option<String>,
        /// Branch of the workspace (defaults to the workspace of the current directory)
        #[arg(short, long)]
        branch: Option<String>,
        /// Run to show, as its folder is named (defaults to the last one)
        #[arg(long, value_name = "ID")]
        run: Option<String>,
    },
    /// Open each repo of a workspace in a window of an editor, on the machine where it lives
    ///
    /// A repo on another machine is opened through the editor's Remote-SSH.
    Open {
        /// Editor to open the repos in
        #[arg(value_parser = editor_parser())]
        editor: Editor,
        /// Keys or aliases of the repos to open (defaults to every repo)
        repos: Vec<String>,
        /// Branch of the workspace (defaults to the workspace of the current directory)
        #[arg(short, long)]
        branch: Option<String>,
    },
    /// Manage the dev changes: what every new workspace gets and no commit contains
    #[command(subcommand)]
    Dev(DevCommand),
    /// Work with pull requests
    #[command(subcommand)]
    Pr(PrCommand),
    /// Show the project, its repos and the checkouts of every workspace
    Status {
        /// Show instead every `octok up` running now, of every project: its repos, where
        /// they run and its ports
        #[arg(long)]
        services: bool,
    },
    /// Print the workspace of a Claude Code session, as a command for its status line
    ///
    /// Reads on stdin the JSON that Claude Code gives to a status line. Prints the branch of
    /// the workspace the session opened or started last, else of the one that contains its
    /// folder, then a line per repo that `octok up` runs there, and nothing when there is no
    /// workspace. Needs no project.
    Statusline,
    /// Type the passphrase of an ssh key once: `ssh-add` asks for it and keeps it
    SetSshPassphrase {
        /// Machine whose key to unlock (defaults to every other machine of the project)
        host: Option<String>,
    },
    /// Print the documentation of this version of octok: the list of its pages, or one page
    ///
    /// Without a topic, lists every page with its topic, title and summary. With a topic,
    /// prints that page as Markdown. Needs no project.
    Docs {
        /// Page to print, as `octok docs` lists it, e.g. `commands/project`
        topic: Option<String>,
    },
}

#[derive(Subcommand)]
enum ProjectCommand {
    /// Create a new project and make it the default
    Init {
        /// Name of the new project
        name: String,
        /// Default base branch for the project's repos [default: staging]
        #[arg(long)]
        base: Option<String>,
        /// Machine where the project's repos live: `local` (the default), `<host>` or `<host>:<path>`
        #[arg(long)]
        location: Option<String>,
    },
    /// List projects
    Ls,
    /// Print the settings of the project, as saved: commands and env values included
    Show,
    /// Set the default project
    Use {
        /// Project to make the default
        name: String,
    },
    /// Change the settings of the project
    Set {
        #[command(flatten)]
        changes: ProjectSetArgs,
    },
    /// Delete a project, its list of repos and their clones
    Rm {
        /// Also delete its workspaces, with their uncommitted changes and unpushed commits
        #[arg(long)]
        force: bool,
        /// Project to delete
        name: String,
    },
}

#[derive(Subcommand)]
enum DevCommand {
    /// Save the dev changes of a workspace: what its checkouts have and git does not
    ///
    /// For each repo: every change that is not committed, and every file git does not
    /// track. What was saved before for the repo is replaced.
    Save {
        /// Keys or aliases of the repos (defaults to every repo of the workspace)
        repos: Vec<String>,
        /// A file that git ignores, to save all the same, e.g. `.env`: can be repeated
        #[arg(long = "file", value_name = "PATH")]
        files: Vec<String>,
        /// Branch of the workspace (defaults to the workspace of the current directory)
        #[arg(short, long)]
        branch: Option<String>,
    },
    /// Show the dev changes saved for the repos
    Show {
        /// Keys or aliases of the repos (defaults to every repo of the project)
        repos: Vec<String>,
    },
}

#[derive(Subcommand)]
enum PrCommand {
    /// Create a workspace to try pull requests, with each repo on the branch you choose
    ///
    /// A repo given with `--pr` gets the branch of that pull request, one given with
    /// `--branch` gets that branch, and any other repo gets a new branch from its base.
    /// Without `--pr` and `--branch`, asks at a terminal what to take for each repo.
    /// Prints the path of the workspace.
    ///
    /// Pull requests are read with `gh`, which must be signed in. One that comes from a
    /// fork is refused. What the workspace reviews is remembered until `octok rm`.
    Review(ReviewArgs),
}

#[derive(Args)]
struct ReviewArgs {
    /// A pull request to review, as the key or alias of its repo and its number, e.g.
    /// `backend=12`: can be repeated
    #[arg(long = "pr", value_name = "REPO=NUMBER", value_parser = repo_and_number)]
    pull_requests: Vec<(String, u64)>,
    /// A branch to review, as the key or alias of its repo and its name, e.g.
    /// `agent=fix/prompt`: can be repeated
    #[arg(long = "branch", value_name = "REPO=BRANCH", value_parser = repo_and_branch)]
    branches: Vec<(String, String)>,
    /// Name of the workspace, and of the branch of the repos left on their base (defaults
    /// to `pr-<repo>-<number>` of the first pull request, else to the first branch, in
    /// the order of the repos of the project)
    #[arg(long)]
    name: Option<String>,
    /// Machine where the workspace lives, whatever the repos and the project say: `local`,
    /// `<host>` or `<host>:<path>`. Give `<repo>=<location>` for one repo alone; repeatable
    #[arg(long)]
    location: Vec<String>,
    /// Create the workspace even if some dev changes no longer apply: the files they
    /// are for are left as they are in git
    #[arg(long)]
    allow_stale_dev: bool,
}

/// One of the editor names, as `octok open` takes it.
fn editor_parser() -> impl TypedValueParser<Value = Editor> {
    let names = Editor::ALL.iter().map(|editor| editor.name());
    PossibleValuesParser::new(names).map(|name| Editor::named(&name).expect("a listed editor"))
}

/// `<repo>=<number>`, as `--pr` takes it.
fn repo_and_number(input: &str) -> std::result::Result<(String, u64), String> {
    let expected = "expected `<repo>=<number>`, e.g. `backend=12`";
    let (repo, number) = repo_and_value(input).ok_or(expected)?;
    let number = pull_request_number(number).ok_or(expected)?;
    Ok((repo.to_string(), number))
}

/// `<name>=<value>`, as `--env` takes it. The value is everything after the first `=`.
fn name_and_value(input: &str) -> std::result::Result<(String, String), String> {
    let (name, value) = input
        .split_once('=')
        .filter(|(name, _)| !name.is_empty())
        .ok_or("expected `<name>=<value>`, e.g. `PORT=9008`")?;
    Ok((name.to_string(), value.to_string()))
}

/// `<repo>=<branch>`, as `--branch` takes it.
fn repo_and_branch(input: &str) -> std::result::Result<(String, String), String> {
    let (repo, branch) =
        repo_and_value(input).ok_or("expected `<repo>=<branch>`, e.g. `agent=fix/prompt`")?;
    Ok((repo.to_string(), branch.to_string()))
}

fn repo_and_value(input: &str) -> Option<(&str, &str)> {
    input
        .split_once('=')
        .filter(|(repo, value)| !repo.is_empty() && !value.is_empty())
}

/// `12` or `#12`.
fn pull_request_number(text: &str) -> Option<u64> {
    text.strip_prefix('#').unwrap_or(text).parse().ok()
}

#[derive(Subcommand)]
enum RepoCommand {
    /// Register a git repo in the project and clone it
    Add {
        /// Git url of the repo, as `git clone` takes it
        url: String,
        /// Key for the repo, also its folder name (defaults to the url's last path segment)
        #[arg(long)]
        name: Option<String>,
        /// Short name accepted wherever the key is, e.g. `frontend`
        #[arg(long)]
        alias: Option<String>,
        /// Base branch for this repo, overriding the project's
        #[arg(long)]
        base: Option<String>,
        /// Machine where this repo lives, overriding the project's: `local`, `<host>` or `<host>:<path>`
        #[arg(long)]
        location: Option<String>,
    },
    /// List the project's repos
    Ls,
    /// Print the settings of a repo, and those it has in each workspace: commands and env
    /// values included
    Show {
        /// Key or alias of the repo
        repo: String,
    },
    /// Change the alias, the base branch, the url, the location, the commands, the env values or
    /// the log paths of a repo
    Set {
        /// Key or alias of the repo
        repo: String,
        #[command(flatten)]
        changes: Box<RepoSetArgs>,
    },
    /// Unregister a repo, given by key or alias, and delete its clone
    Rm {
        /// Key or alias of the repo
        key: String,
    },
}

#[derive(Args)]
#[group(required = true, multiple = true)]
struct ProjectSetArgs {
    /// Default base branch for the project's repos
    #[arg(long)]
    base: Option<String>,
    /// Machine where the project's repos live: `local`, `<host>` or `<host>:<path>`
    #[arg(long, conflicts_with = "no_location")]
    location: Option<String>,
    /// Go back to this machine
    #[arg(long)]
    no_location: bool,
    /// Port that `octok up` chooses, read as `{{ports.<name>}}`, with the ports it may take,
    /// e.g. `backend=9005,9100-9110`, or `<name>` alone for any port: can be repeated
    #[arg(long, value_name = "NAME[=PORTS]")]
    port: Vec<String>,
    /// Remove a port: can be repeated
    #[arg(long, value_name = "NAME")]
    no_port: Vec<String>,
}

#[derive(Args)]
#[group(required = true, multiple = true)]
#[command(group(
    ArgGroup::new("workspace_change")
        .multiple(true)
        .args(["run", "no_run", "env", "no_env"])
))]
struct RepoSetArgs {
    /// Short name accepted wherever the key is, e.g. `frontend`
    #[arg(long, conflicts_with = "no_alias")]
    alias: Option<String>,
    /// Remove the alias
    #[arg(long)]
    no_alias: bool,
    /// Base branch for this repo, overriding the project's
    #[arg(long, conflicts_with = "no_base")]
    base: Option<String>,
    /// Go back to the project's base branch
    #[arg(long)]
    no_base: bool,
    /// New git url: the clone is fetched from it
    #[arg(long)]
    url: Option<String>,
    /// Machine where this repo lives, overriding the project's: `local`, `<host>` or `<host>:<path>`
    #[arg(long, conflicts_with = "no_location")]
    location: Option<String>,
    /// Go back to the project's location
    #[arg(long)]
    no_location: bool,
    /// Shell command that `octok up` runs in a checkout before its first run, e.g. `npm ci`
    #[arg(long, conflicts_with = "no_setup")]
    setup: Option<String>,
    /// Remove the setup command, its inputs and its check
    #[arg(long)]
    no_setup: bool,
    /// Paths whose content decides whether setup is due, comma separated, relative to the
    /// checkout: `.` is the whole checkout. Replaces the paths set before
    #[arg(
        long,
        value_name = "PATHS",
        allow_hyphen_values = true,
        conflicts_with_all = ["no_setup_inputs", "no_setup"]
    )]
    setup_inputs: Option<String>,
    /// Remove the setup inputs
    #[arg(long)]
    no_setup_inputs: bool,
    /// Command run when setup looks up to date: a non-zero exit makes it due
    #[arg(long, value_name = "COMMAND", conflicts_with_all = ["no_setup_check", "no_setup"])]
    setup_check: Option<String>,
    /// Remove the setup check
    #[arg(long)]
    no_setup_check: bool,
    /// Shell command that `octok up` runs after setup and before run, e.g. `npm run build`
    #[arg(long, conflicts_with = "no_build")]
    build: Option<String>,
    /// Remove the build command, its inputs and its check
    #[arg(long)]
    no_build: bool,
    /// Paths whose content decides whether build is due, comma separated, relative to the
    /// checkout: `.` is the whole checkout. Replaces the paths set before
    #[arg(
        long,
        value_name = "PATHS",
        allow_hyphen_values = true,
        conflicts_with_all = ["no_build_inputs", "no_build"]
    )]
    build_inputs: Option<String>,
    /// Remove the build inputs
    #[arg(long)]
    no_build_inputs: bool,
    /// Command run when build looks up to date: a non-zero exit makes it due
    #[arg(long, value_name = "COMMAND", conflicts_with_all = ["no_build_check", "no_build"])]
    build_check: Option<String>,
    /// Remove the build check
    #[arg(long)]
    no_build_check: bool,
    /// Shell command that `octok up` runs in the checkout to start the repo
    #[arg(long, conflicts_with = "no_run")]
    run: Option<String>,
    /// Remove the run command
    #[arg(long)]
    no_run: bool,
    /// Env value of the setup, build, check and run commands, e.g. `PORT=9008`: can be repeated.
    /// A value can read others, e.g. `{{repos.backend.env.PORT}}`
    #[arg(long, value_name = "NAME=VALUE", value_parser = name_and_value)]
    env: Vec<(String, String)>,
    /// Remove an env value: can be repeated
    #[arg(long, value_name = "NAME")]
    no_env: Vec<String>,
    /// File or folder the code of the repo writes its logs to, relative to the checkout: octok up
    /// copies what changes there. Can be repeated
    #[arg(long, value_name = "PATH", allow_hyphen_values = true)]
    log: Vec<String>,
    /// Stop copying a log path: can be repeated
    #[arg(long, value_name = "PATH", allow_hyphen_values = true)]
    no_log: Vec<String>,
    /// Change the run command and the env values in the workspace of this branch only
    #[arg(
        long,
        requires = "workspace_change",
        conflicts_with_all = [
            "alias", "no_alias", "base", "no_base", "url", "location", "no_location", "setup",
            "no_setup", "setup_inputs", "no_setup_inputs", "setup_check", "no_setup_check",
            "build", "no_build", "build_inputs", "no_build_inputs", "build_check",
            "no_build_check", "log", "no_log",
        ]
    )]
    branch: Option<String>,
}

impl RepoSetArgs {
    /// `location` is `--location` once resolved, `inputs` are the paths of
    /// `--setup-inputs` and `--build-inputs` once split.
    /// `env` is [`Self::env_changes`], `logs` is [`Self::log_changes`].
    fn changes<'a>(
        &'a self,
        location: Option<&'a Location>,
        inputs: &'a InputPaths<'a>,
        env: &'a [(&'a str, Option<&'a str>)],
        logs: &'a [(&'a str, bool)],
    ) -> RepoChanges<'a> {
        RepoChanges {
            alias: optional_change(self.alias.as_deref(), self.no_alias),
            base: optional_change(self.base.as_deref(), self.no_base),
            url: self.url.as_deref(),
            location: optional_change(location, self.no_location),
            setup: optional_change(self.setup.as_deref(), self.no_setup),
            setup_inputs: optional_change(inputs.setup.as_deref(), self.no_setup_inputs),
            setup_check: optional_change(self.setup_check.as_deref(), self.no_setup_check),
            build: optional_change(self.build.as_deref(), self.no_build),
            build_inputs: optional_change(inputs.build.as_deref(), self.no_build_inputs),
            build_check: optional_change(self.build_check.as_deref(), self.no_build_check),
            run: optional_change(self.run.as_deref(), self.no_run),
            env,
            logs,
        }
    }

    /// `--setup-inputs` and `--build-inputs`, split at the commas.
    fn input_paths(&self) -> InputPaths<'_> {
        InputPaths {
            setup: comma_list(self.setup_inputs.as_deref()),
            build: comma_list(self.build_inputs.as_deref()),
        }
    }

    /// `--env` and `--no-env`, as the core takes them: `None` removes a value.
    fn env_changes(&self) -> Vec<(&str, Option<&str>)> {
        let set = self
            .env
            .iter()
            .map(|(name, value)| (name.as_str(), Some(value.as_str())));
        let removed = self.no_env.iter().map(|name| (name.as_str(), None));
        set.chain(removed).collect()
    }

    /// `--log` and `--no-log`, as the core takes them: `true` adds a path.
    fn log_changes(&self) -> Vec<(&str, bool)> {
        let added = self.log.iter().map(|path| (path.as_str(), true));
        let removed = self.no_log.iter().map(|path| (path.as_str(), false));
        added.chain(removed).collect()
    }
}

/// The paths of `--setup-inputs` and `--build-inputs`, when given.
struct InputPaths<'a> {
    setup: Option<Vec<&'a str>>,
    build: Option<Vec<&'a str>>,
}

fn comma_list(text: Option<&str>) -> Option<Vec<&str>> {
    Some(text?.split(',').collect())
}

/// `--x <value>` sets, `--no-x` clears, neither leaves the setting alone.
fn optional_change<T>(value: Option<T>, clear: bool) -> Option<Option<T>> {
    match (value, clear) {
        (Some(value), _) => Some(Some(value)),
        (None, true) => Some(None),
        (None, false) => None,
    }
}

fn main() -> ExitCode {
    end_quietly_when_the_reader_goes_away();
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(refusal) => return refuse_command_line(&refusal),
    };
    let out = Output::new(cli.json);
    if cli.json {
        Ssh::never_ask();
    }
    run(cli, out).unwrap_or_else(|error| out.failure(&error))
}

/// Rust ignores SIGPIPE, so printing to a pipe that was closed panics. With the default
/// action octok ends as any command does in `octok status | head -1`.
fn end_quietly_when_the_reader_goes_away() {
    // SAFETY: the first thing `main` does, before any thread exists, and restoring the
    // default action of a signal has no other effect on the process.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// clap refuses a command line before `--json` is read, so the arguments are searched
/// for it. Help and the version are not failures: they stay text.
fn refuse_command_line(refusal: &clap::Error) -> ExitCode {
    let wants_json = std::env::args()
        .skip(1)
        .take_while(|argument| argument != "--")
        .any(|argument| argument == "--json" || argument.starts_with("--json="));
    if wants_json && refusal.use_stderr() {
        print_usage_failure(&refusal.render().to_string())
    } else {
        refusal.exit()
    }
}

fn run(cli: Cli, out: Output) -> Result<ExitCode> {
    if let Command::Docs { topic } = &cli.command {
        // Everything it prints is built in: it reads no home and no project.
        docs::show(topic.as_deref(), &Cli::command(), out)?;
        return Ok(ExitCode::SUCCESS);
    }
    let registry = Registry::new(Home::from_env()?);
    let explicit_project = cli.project.as_deref();
    let resolve_project = || registry.resolve_project(explicit_project);
    match cli.command {
        Command::Project(ProjectCommand::Set { changes }) => {
            return set_project(&registry, &resolve_project()?, &changes, out);
        }
        Command::Project(ProjectCommand::Show) => {
            let config = ProjectConfig::read(&registry, &resolve_project()?)?;
            out.result(&config, print_yaml);
        }
        Command::SetSshPassphrase { host } => {
            out.needs_terminal("octok set-ssh-passphrase")?;
            set_ssh_passphrase(&registry, host, resolve_project)?;
        }
        Command::Project(cmd) => project(&registry, cmd, out)?,
        Command::Repo(cmd) => repo(&registry, &resolve_project()?, cmd, out)?,
        Command::Fetch => return fetch(&registry, &resolve_project()?, out),
        Command::Branch {
            name: branch,
            location,
            allow_stale_dev,
        } => {
            let workspace = WorkspaceRequest {
                branch: &branch,
                location: &location,
                allow_stale_dev,
                open: create_workspace,
            };
            open(&registry, &resolve_project()?, &workspace, out)?
        }
        Command::Checkout {
            create,
            branch,
            location,
            allow_stale_dev,
        } => {
            let workspace = WorkspaceRequest {
                branch: &branch,
                location: &location,
                allow_stale_dev,
                open: if create {
                    create_workspace
                } else {
                    checkout_workspace
                },
            };
            open(&registry, &resolve_project()?, &workspace, out)?
        }
        Command::Rm {
            force,
            logs,
            branch,
        } => {
            let project_name = resolve_project()?;
            let remove = if logs {
                remove_workspace_and_logs
            } else {
                remove_workspace
            };
            let name = remove(&registry, &project_name, &branch, force)?;
            let document = json!({"project": project_name, "removed": name});
            out.result(&document, |_| {
                println!("removed workspace `{branch}` from {project_name}");
            });
        }
        Command::Pr(PrCommand::Review(args)) => review(&registry, &resolve_project()?, &args, out)?,
        Command::Pull { branch } => {
            return pull(&registry, explicit_project, branch.as_deref(), out);
        }
        Command::Dev(DevCommand::Save {
            repos,
            files,
            branch,
        }) => {
            let usage = "octok dev save --branch <branch>";
            let (project_name, branch) =
                target_workspace(&registry, explicit_project, branch.as_deref(), usage)?;
            let project = registry.load_project(&project_name)?;
            let (repos, files) = (as_strs(&repos), as_strs(&files));
            let saved = save_dev_changes(registry.home(), &project, &branch, &repos, &files)?;
            print_dev_changes(out, &project, &saved, false);
        }
        Command::Dev(DevCommand::Show { repos }) => {
            let project = registry.load_project(&resolve_project()?)?;
            let saved = dev_changes(registry.home(), &project, &as_strs(&repos))?;
            print_dev_changes(out, &project, &saved, true);
        }
        Command::Up {
            repos,
            branch,
            inline,
            setup,
            build,
        } => {
            return up(
                &registry,
                explicit_project,
                branch.as_deref(),
                &repos,
                Force { setup, build },
                inline,
                out,
            );
        }
        Command::Logs { repo, branch, run } => {
            logs(
                &registry,
                explicit_project,
                branch.as_deref(),
                repo.as_deref(),
                run.as_deref(),
                out,
            )?;
        }
        Command::Open {
            editor,
            repos,
            branch,
        } => {
            return open_editor(
                &registry,
                explicit_project,
                branch.as_deref(),
                editor,
                &repos,
                out,
            );
        }
        Command::Status { services: true } => print_services(out, &live_runs(registry.home())?),
        Command::Status { services: false } => {
            let project = registry.load_project(&resolve_project()?)?;
            out.result(&status(registry.home(), &project)?, print_status);
        }
        Command::Statusline => statusline(registry.home(), out)?,
        Command::Docs { .. } => unreachable!("handled before the home is read"),
    }
    Ok(ExitCode::SUCCESS)
}

fn project(registry: &Registry, cmd: ProjectCommand, out: Output) -> Result<()> {
    match cmd {
        ProjectCommand::Init {
            name,
            base,
            location,
        } => {
            refuse_unusable_project_name(registry, &name)?;
            let mut location = resolve_optional_location(location.as_deref())?;
            let mut base = base;
            if out.may_ask() {
                if base.is_none() {
                    base = Some(ask_project_base(&name)?);
                }
                if location.is_none() {
                    location = ask_location("Location", &Location::Local, "default")?;
                }
            }
            let base = base.unwrap_or_else(|| DEFAULT_BASE.to_string());
            registry.init_project(&name, &base)?;
            out.note(format_args!(
                "created project `{name}` (base: {base}) at {}",
                registry.home().project_file(&name).display()
            ));
            if let Some(location) = location {
                out.note(format_args!("its repos live at {location}"));
                registry.update_project(&name, |project| {
                    project.set_location(Some(location));
                    Ok(())
                })?;
            }
            out.result(&ProjectDocument::read(registry, &name)?, |_| {
                println!("`{name}` is now the default project");
            });
        }
        ProjectCommand::Ls => {
            let projects = registry.list_projects()?;
            let default = registry.default_project()?;
            print_projects(out, &projects, default.as_deref());
        }
        ProjectCommand::Use { name } => {
            registry.set_default_project(&name)?;
            out.result(&json!({"default": name}), |_| {
                println!("default project: {name}");
            });
        }
        ProjectCommand::Set { .. } | ProjectCommand::Show => {
            unreachable!("handled by `run`, which knows the project")
        }
        ProjectCommand::Rm { force, name } => {
            remove_project(registry, &name, force)?;
            let default = registry.default_project()?;
            out.result(&json!({"removed": name, "default": default}), |_| {
                println!("removed project `{name}`");
                if default.is_none() {
                    println!("no default project: choose one with `octok project use <name>`");
                }
            });
        }
    }
    Ok(())
}

fn repo(registry: &Registry, project_name: &str, cmd: RepoCommand, out: Output) -> Result<()> {
    match cmd {
        RepoCommand::Add {
            url,
            name,
            alias,
            base,
            location,
        } => {
            let mut settings = RepoSettings {
                key: name,
                alias,
                base,
                location: resolve_optional_location(location.as_deref())?,
            };
            let key = add_repo(registry, project_name, &url, &mut settings, out)?;
            let project = registry.load_project(project_name)?;
            out.result(&RepoDocument::new(&project, None, &key), |_| {
                let label = repo_label(&key, settings.alias.as_deref());
                println!("added `{label}` to {project_name}: {url}");
                let location = project.effective_location(&key, None);
                if *location != Location::Local {
                    println!("cloned at {location}");
                }
            });
        }
        RepoCommand::Ls => print_repos(out, &registry.load_project(project_name)?),
        RepoCommand::Show { repo } => {
            let project = registry.load_project(project_name)?;
            out.result(&RepoConfig::new(&project, &repo)?, print_yaml);
        }
        RepoCommand::Set { repo, changes } => {
            if let Some(branch) = &changes.branch {
                let env = changes.env_changes();
                let workspace_changes = WorkspaceRepoChanges {
                    run: optional_change(changes.run.as_deref(), changes.no_run),
                    env: &env,
                };
                let key = update_workspace_repo(
                    registry,
                    project_name,
                    &repo,
                    branch,
                    &workspace_changes,
                )?;
                let workspace = workspace_name(branch);
                let project = registry.load_project(project_name)?;
                let document = RepoDocument::new(&project, Some(&workspace), &key);
                out.result(&document, |_| {
                    println!("updated `{key}` in workspace `{branch}` of {project_name}");
                });
                return Ok(());
            }
            let location = resolve_optional_location(changes.location.as_deref())?;
            let key = update_repo(
                registry,
                project_name,
                &repo,
                &changes.changes(
                    location.as_ref(),
                    &changes.input_paths(),
                    &changes.env_changes(),
                    &changes.log_changes(),
                ),
                confirm_missing_base(out),
            )?;
            let project = registry.load_project(project_name)?;
            out.result(&RepoDocument::new(&project, None, &key), |_| {
                let label = repo_label(&key, project.repos[&key].alias.as_deref());
                println!("updated `{label}` in {project_name}");
            });
        }
        RepoCommand::Rm { key } => {
            let key = unregister_repo(registry, project_name, &key)?;
            out.result(&json!({"project": project_name, "removed": key}), |_| {
                println!("removed `{key}` from {project_name}");
            });
        }
    }
    Ok(())
}

/// Registers the repo of `url`. At a terminal it asks for what `settings` leave out, and
/// shows a spinner instead of git's progress while it clones.
fn add_repo(
    registry: &Registry,
    project_name: &str,
    url: &str,
    settings: &mut RepoSettings,
    out: Output,
) -> Result<String> {
    let project = registry.load_project(project_name)?;
    let may_ask = out.may_ask();
    let cloning = if may_ask {
        let key = ask_repo_settings(&project, url, settings)?;
        Some(Cloning::start(&key))
    } else {
        None
    };
    // A question ends the spinner first: it would redraw over the question.
    let cloned = || cloning.iter().for_each(Cloning::done);
    let allow_missing_base = |repo: &str, base: &str| {
        cloned();
        confirm_missing_base(out)(repo, base)
    };
    // Asked once the repo is cloned, when its branches and their dates are known.
    let choose_base = |_key: &str, branches: &OriginBranches| {
        if !may_ask {
            return Ok(None);
        }
        cloned();
        ask_repo_base(&project, branches)
    };
    let repo = NewRepo {
        url,
        key: settings.key.as_deref(),
        base: settings.base.as_deref(),
        alias: settings.alias.as_deref(),
        location: settings.location.as_ref(),
    };
    let registered = register_repo(
        registry,
        project_name,
        &repo,
        allow_missing_base,
        choose_base,
    );
    if let Some(cloning) = &cloning {
        cloning.end(registered.as_ref().err());
    }
    registered
}

fn set_project(
    registry: &Registry,
    project_name: &str,
    changes: &ProjectSetArgs,
    out: Output,
) -> Result<ExitCode> {
    if let Some(base) = &changes.base {
        set_project_base(registry, project_name, base)?;
        out.note(format_args!("base of `{project_name}` is now `{base}`"));
    }
    let mut cloned_again = None;
    if changes.location.is_some() || changes.no_location {
        let location = resolve_optional_location(changes.location.as_deref())?;
        let shown = location.clone().unwrap_or(Location::Local);
        set_project_location(registry, project_name, location)?;
        out.note(format_args!(
            "repos of `{project_name}` now live at {shown}"
        ));
        // The caches of the repos that moved are gone: clone them where they live now.
        let project = registry.load_project(project_name)?;
        cloned_again = Some(fetch_repos(registry.home(), &project));
    }
    set_project_ports(registry, project_name, changes, out)?;
    let mut document = ProjectDocument::read(registry, project_name)?;
    document.repos = cloned_again;
    let report = document.repos.as_deref().unwrap_or_default();
    let project = registry.load_project(project_name)?;
    out.result(&document, |_| print_fetch_report(&project, report));
    Ok(report_exit_code(report))
}

/// Warns on stderr about the repos whose remote lacks the new base.
/// `--port` and `--no-port`, all saved or none.
fn set_project_ports(
    registry: &Registry,
    project_name: &str,
    changes: &ProjectSetArgs,
    out: Output,
) -> Result<()> {
    let set = changes.port.iter().map(|port| match port.split_once('=') {
        Some((name, allowed)) => (name, Some(allowed)),
        None => (port.as_str(), Some("any")),
    });
    let removed = changes.no_port.iter().map(|name| (name.as_str(), None));
    let ports: Vec<_> = set.chain(removed).collect();
    if ports.is_empty() {
        return Ok(());
    }
    registry.update_project(project_name, |project| {
        ports
            .iter()
            .try_for_each(|(name, allowed)| project.set_port(name, *allowed))
    })?;
    for (name, allowed) in ports {
        match allowed {
            Some(allowed) => out.note(format_args!(
                "port `{name}` of {project_name}: {}",
                allowed.trim()
            )),
            None => out.note(format_args!("removed port `{name}` from {project_name}")),
        }
    }
    Ok(())
}

fn set_project_base(registry: &Registry, project_name: &str, base: &str) -> Result<()> {
    let project = registry.update_project(project_name, |project| {
        project.set_base(base)?;
        Ok(project.clone())
    })?;
    // From the last fetch, without the network: enough for a hint.
    let without_base: Vec<String> = status(registry.home(), &project)?
        .repos
        .into_iter()
        .filter(|repo| repo.cached && repo.commit.is_none())
        .map(|repo| repo.key)
        .collect();
    if !without_base.is_empty() {
        eprintln!(
            "warning: branch `{base}` is not on the remote of: {}",
            without_base.join(", ")
        );
    }
    Ok(())
}

fn fetch(registry: &Registry, project_name: &str, out: Output) -> Result<ExitCode> {
    let project = registry.load_project(project_name)?;
    let report = Report {
        project: &project.name,
        workspace: None,
        repos: fetch_repos(registry.home(), &project),
    };
    out.result(&report, |report| {
        print_fetch_report(&project, &report.repos)
    });
    Ok(report_exit_code(&report.repos))
}

/// What `octok branch` and `octok checkout` ask for.
struct WorkspaceRequest<'a> {
    branch: &'a str,
    location: &'a [String],
    allow_stale_dev: bool,
    open: OpenWorkspace,
}

/// `create_workspace` for a new branch, `checkout_workspace` for one that exists.
type OpenWorkspace = fn(&Registry, &str, &str, &Placement, bool) -> Result<NewWorkspace>;

fn open(
    registry: &Registry,
    project_name: &str,
    request: &WorkspaceRequest,
    out: Output,
) -> Result<()> {
    let project = registry.load_project(project_name)?;
    let placement = chosen_placement(registry, &project, request.branch, request.location, out)?;
    let workspace = (request.open)(
        registry,
        project_name,
        request.branch,
        &placement,
        request.allow_stale_dev,
    )?;
    remember_claude_session(registry.home(), project_name, request.branch);
    print_workspace(out, project_name, request.branch, &workspace);
    Ok(())
}

/// Where the repos of the workspace live: by the flags, else asked for a new one across machines.
fn chosen_placement(
    registry: &Registry,
    project: &Project,
    branch: &str,
    flags: &[String],
    out: Output,
) -> Result<Placement> {
    validate_branch(branch)?;
    if flags.is_empty() && out.may_ask() && spans_machines(project, branch) {
        let is_new = matches!(
            workspace_path(registry.home(), project, branch),
            Err(Error::WorkspaceNotFound(_))
        );
        if is_new {
            return ask_placement(project, &workspace_name(branch));
        }
    }
    placement_from(project, flags)
}

/// Whether the repos of the workspace of `branch` would live on more than one machine.
fn spans_machines(project: &Project, branch: &str) -> bool {
    let name = workspace_name(branch);
    let mut locations = project
        .repos
        .keys()
        .map(|key| project.effective_location(key, Some(&name)));
    let first = locations.next();
    locations.any(|location| Some(location) != first)
}

/// What to review in one repo, as asked.
enum Pick<'a> {
    PullRequest(u64),
    Branch(&'a str),
}

/// A branch to review in one repo, and the pull request it comes from, if any.
struct Reviewed {
    repo: String,
    branch: String,
    pull_request: Option<u64>,
}

fn review(registry: &Registry, project_name: &str, args: &ReviewArgs, out: Output) -> Result<()> {
    let project = registry.load_project(project_name)?;
    if project.repos.is_empty() {
        return Err(Error::NoRepos(project.name));
    }
    if let Some(name) = &args.name {
        // A workspace is named after a branch, so the name must be one.
        Project::new(&project.name, name)?;
    }
    // Checked before `gh` and the questions, which a wrong flag would waste.
    parse_placement(&project, &args.location)?;
    let gh = Gh::new(registry.home().root());
    let picks = picks_from_flags(&project, args)?;
    let reviewed = if !picks.is_empty() {
        picks
            .into_iter()
            .map(|(key, pick)| {
                let reviewed = reviewed_pick(&gh, &project, key, &pick)?;
                if let Some(line) = pull_request_branch(&project, &reviewed) {
                    eprintln!("{line}");
                }
                Ok(reviewed)
            })
            .collect::<Result<_>>()?
    } else if out.may_ask() {
        reviewed_from_terminal(registry.home(), &project, &gh)?
    } else {
        Vec::new()
    };
    let Some(branch) = args
        .name
        .clone()
        .or_else(|| review_name(&project, &reviewed))
    else {
        return Err(Error::NothingToReview);
    };
    let chosen: HashMap<String, String> = reviewed
        .into_iter()
        .map(|reviewed| (reviewed.repo, reviewed.branch))
        .collect();
    let placement = chosen_placement(registry, &project, &branch, &args.location, out)?;
    let workspace = review_workspace(
        registry,
        project_name,
        &branch,
        &chosen,
        &placement,
        args.allow_stale_dev,
    )?;
    remember_claude_session(registry.home(), project_name, &branch);
    print_workspace(out, project_name, &branch, &workspace);
    Ok(())
}

/// What `--pr` and `--branch` ask for, by repo key, in the order of the repos of the
/// project. Checked before `gh` is called for any of them.
fn picks_from_flags<'a>(
    project: &'a Project,
    args: &'a ReviewArgs,
) -> Result<Vec<(&'a str, Pick<'a>)>> {
    let pull_requests = args
        .pull_requests
        .iter()
        .map(|(repo, number)| (repo, Pick::PullRequest(*number)));
    let branches = args
        .branches
        .iter()
        .map(|(repo, branch)| (repo, Pick::Branch(branch)));
    let mut picks: HashMap<&str, Pick> = HashMap::new();
    for (repo, pick) in pull_requests.chain(branches) {
        let key = project.resolve_repo(repo)?;
        if picks.insert(key, pick).is_some() {
            return Err(Error::RepoChosenTwice(key.to_string()));
        }
    }
    let in_project_order = project
        .repos
        .keys()
        .filter_map(|key| picks.remove_entry(key.as_str()))
        .collect();
    Ok(in_project_order)
}

/// Asks, for each repo, which pull request or branch to review, again after a refused answer.
fn reviewed_from_terminal(home: &Home, project: &Project, gh: &Gh) -> Result<Vec<Reviewed>> {
    let mut reviewed = Vec::new();
    for (key, repo) in &project.repos {
        let label = repo_label(key, repo.alias.as_deref());
        let open = read_pull_requests(gh, &repo.url, &label);
        let base = project.effective_base(repo);
        let answer = ask_what_to_review(&label, base, open.as_deref(), |answer| {
            let pick = match pull_request_number(answer) {
                Some(number) => Pick::PullRequest(number),
                None => Pick::Branch(answer),
            };
            let reviewed = reviewed_pick(gh, project, key, &pick)?;
            check_remote_branch(home, project, key, &reviewed.branch)?;
            Ok(reviewed)
        })?;
        if let Some(line) = answer
            .as_ref()
            .and_then(|picked| pull_request_branch(project, picked))
        {
            widgets::info(&line);
        }
        reviewed.extend(answer);
    }
    Ok(reviewed)
}

/// The open pull requests of the repo at `url`, read under a spinner: `None` when `gh` fails.
fn read_pull_requests(gh: &Gh, url: &str, label: &str) -> Option<Vec<PullRequest>> {
    let spinner = Spinner::start(&format!(
        "Reading the pull requests of {label}{}",
        theme::ELLIPSIS
    ));
    match gh.open_pull_requests(url) {
        Ok(open) => {
            let counted = match open.len() {
                0 => "No open pull requests".to_string(),
                1 => "1 open pull request".to_string(),
                count => format!("{count} open pull requests"),
            };
            spinner.done(&format!("{counted} of {label}"));
            Some(open)
        }
        Err(error) => {
            spinner.failed(&format!("Cannot list the pull requests of {label}"));
            eprintln!("{error}");
            None
        }
    }
}

/// The line that says which branch the pull request of `reviewed` is, if it is one.
fn pull_request_branch(project: &Project, reviewed: &Reviewed) -> Option<String> {
    let number = reviewed.pull_request?;
    let alias = project.repos[&reviewed.repo].alias.as_deref();
    Some(format!(
        "{}: pull request #{number} is the branch `{}`",
        repo_label(&reviewed.repo, alias),
        reviewed.branch
    ))
}

/// The branch that `pick` means for the repo `key`. Reads a pull request with `gh`.
fn reviewed_pick(gh: &Gh, project: &Project, key: &str, pick: &Pick) -> Result<Reviewed> {
    let repo = &project.repos[key];
    let (branch, pull_request) = match *pick {
        Pick::Branch(branch) => (branch.to_string(), None),
        Pick::PullRequest(number) => {
            let pull_request = gh.pull_request(&repo.url, number)?;
            if pull_request.from_fork {
                return Err(Error::ForkPullRequest {
                    repo: key.to_string(),
                    number,
                });
            }
            (pull_request.head_branch, Some(number))
        }
    };
    Ok(Reviewed {
        repo: key.to_string(),
        branch,
        pull_request,
    })
}

/// `pr-<repo>-<number>` of the first pull request, else the first branch.
/// `None` when nothing is reviewed.
fn review_name(project: &Project, reviewed: &[Reviewed]) -> Option<String> {
    let of_pull_request = reviewed.iter().find_map(|reviewed| {
        let number = reviewed.pull_request?;
        let repo = &project.repos[&reviewed.repo];
        let repo_name = repo.alias.as_deref().unwrap_or(&reviewed.repo);
        Some(format!("pr-{repo_name}-{number}"))
    });
    of_pull_request.or_else(|| reviewed.first().map(|reviewed| reviewed.branch.clone()))
}

fn pull(
    registry: &Registry,
    explicit_project: Option<&str>,
    branch: Option<&str>,
    out: Output,
) -> Result<ExitCode> {
    let (project_name, branch) =
        target_workspace(registry, explicit_project, branch, "octok pull <branch>")?;
    let project = registry.load_project(&project_name)?;
    let report = Report {
        project: &project.name,
        workspace: Some(&workspace_name(&branch)),
        repos: pull_workspace(registry.home(), &project, &branch)?,
    };
    out.result(&report, |report| print_pull_report(&project, &report.repos));
    Ok(report_exit_code(&report.repos))
}

/// Stays attached until every command has ended. Ctrl-C stops them all, and at a terminal `r`
/// stops them and starts them again, as the same command line would.
fn up(
    registry: &Registry,
    explicit_project: Option<&str>,
    branch: Option<&str>,
    repos: &[String],
    force: Force,
    inline: bool,
    out: Output,
) -> Result<ExitCode> {
    let usage = "octok up --branch <branch>";
    let (project_name, branch) = target_workspace(registry, explicit_project, branch, usage)?;
    let start = || {
        let project = registry.load_project(&project_name)?;
        start_workspace(registry.home(), &project, &branch, &as_strs(repos), force)
    };
    let mut running = start()?;
    let controls = Controls::listen_to_signals();
    remember_claude_session(registry.home(), &project_name, &branch);
    loop {
        let home = registry.home();
        let ended = follow_run(
            home,
            running,
            &project_name,
            &branch,
            &controls,
            inline,
            out,
        );
        if let Some(exit_code) = ended {
            return Ok(exit_code);
        }
        running = match start() {
            // The Ctrl-C that asked for the stop also reached the commands of the start.
            Err(_) if controls.take_request() == Some(Request::Stop) => {
                return Ok(ExitCode::from(INTERRUPTED));
            }
            started => started?,
        };
    }
}

/// Shows a run until its commands have ended, and returns the exit code of octok, or `None`
/// when the user asked for a restart.
///
/// With `--json` every event is a document on its own line, after one that says what started.
/// With panes, this terminal shows only what octok says about the repos.
fn follow_run(
    home: &Home,
    running: Running,
    project_name: &str,
    branch: &str,
    controls: &Controls,
    inline: bool,
    out: Output,
) -> Option<ExitCode> {
    controls.follow(running.stopper());
    let labels = running.labels();
    // First, so the lines below are printed at the width the panes leave: WezTerm loses text
    // when it rewraps the lines of a pane that shrinks.
    let panes = if inline {
        None
    } else {
        open_panes_here(&running, out)
    };
    let started = json!({
        "event": "started",
        "project": project_name,
        "workspace": workspace_name(branch),
        "repos": running.started().collect::<Vec<_>>(),
        "ports": running.ports(),
        "logs": running.logs(),
    });
    out.result(&started, |_| {
        eprintln!("logs: {}", running.logs().display());
        if !running.ports().is_empty() {
            eprintln!("ports: {}", ports_text(running.ports()));
        }
    });
    let show_status = {
        let (home, workspace) = (home.clone(), workspace_name(branch));
        let (project, logs) = (project_name.to_string(), running.logs().to_path_buf());
        move || print_run_status(&home, &project, &workspace, &logs)
    };
    let keys = out
        .may_ask()
        .then(|| Keys::listen(controls, show_status))
        .flatten();
    if keys.is_some() {
        eprint!("{}", keys_line(&["r restart", "s status"]));
    }
    let mut failed = Vec::new();
    let all_succeeded = running.wait(|event| {
        if let UpEvent::Exited {
            repo,
            outcome: Outcome::Failed,
            ..
        } = event
        {
            failed.push(repo.to_string());
        }
        if panes.is_none() || !matches!(event, UpEvent::Output { .. }) {
            out.result(&event, |event| print_up_event(&labels, *event));
        }
    });
    drop(keys);
    let request = controls.take_request();
    if let Some(panes) = panes {
        // After a stop nothing is left to read: the panes of the failed repos stay only otherwise.
        let keep_open: Vec<&str> = match request {
            Some(_) => Vec::new(),
            None => failed.iter().map(String::as_str).collect(),
        };
        panes.close(&keep_open);
    }
    match request {
        Some(Request::Restart) => None,
        Some(Request::Stop) => Some(ExitCode::from(INTERRUPTED)),
        None if all_succeeded => Some(ExitCode::SUCCESS),
        None => Some(ExitCode::FAILURE),
    }
}

/// Says on stderr where each repo of the run in the folder `logs` runs, or how it ended.
fn print_run_status(home: &Home, project: &str, workspace: &str, logs: &Path) {
    let runs = live_runs_of(home, project, workspace);
    match runs.map(|runs| runs.into_iter().find(|run| run.path == logs)) {
        // In one write, so that no line of a repo comes between the rows.
        Ok(Some(run)) => eprint!("{}", service_rows(&run)),
        Ok(None) => eprintln!("warning: the run folder {} is gone", logs.display()),
        Err(error) => eprintln!("warning: {error}"),
    }
}

/// A pane per repo, when octok shows text in a terminal that can open them.
/// When one cannot be opened, a warning says why and the output stays merged here.
fn open_panes_here(running: &Running, out: Output) -> Option<Panes> {
    if !out.shows_text_at_terminal() {
        return None;
    }
    let terminal = Terminal::detect()?;
    match open_panes(terminal, running) {
        Ok(panes) => Some(panes),
        Err(error) => {
            eprintln!("warning: cannot open a pane per repo: {error}");
            None
        }
    }
}

/// Shows the run `run` of the workspace, or its last one; with `repo`, what that repo printed.
fn logs(
    registry: &Registry,
    explicit_project: Option<&str>,
    branch: Option<&str>,
    repo: Option<&str>,
    run: Option<&str>,
    out: Output,
) -> Result<()> {
    let usage = "octok logs --branch <branch>";
    let (project_name, branch) = target_workspace(registry, explicit_project, branch, usage)?;
    let project = registry.load_project(&project_name)?;
    let key = repo.map(|repo| project.resolve_repo(repo)).transpose()?;
    let run = find_run(registry.home(), &project, &branch, run, key)?;
    print_run(out, &run, key)
}

fn open_editor(
    registry: &Registry,
    explicit_project: Option<&str>,
    branch: Option<&str>,
    editor: Editor,
    repos: &[String],
    out: Output,
) -> Result<ExitCode> {
    let usage = "octok open <editor> --branch <branch>";
    let (project_name, branch) = target_workspace(registry, explicit_project, branch, usage)?;
    let project = registry.load_project(&project_name)?;
    let repos = open_workspace(registry.home(), &project, &branch, editor, &as_strs(repos))?;
    let report = Report {
        project: &project.name,
        workspace: Some(&workspace_name(&branch)),
        repos,
    };
    out.result(&report, |report| print_open_report(&project, &report.repos));
    Ok(report_exit_code(&report.repos))
}

/// The part octok reads of what Claude Code gives to a status line.
#[derive(Deserialize)]
struct StatusLineInput {
    session_id: Option<String>,
    cwd: Option<PathBuf>,
}

fn statusline(home: &Home, out: Output) -> Result<()> {
    let input: StatusLineInput =
        serde_json::from_reader(io::stdin()).map_err(|error| Error::Parse {
            path: "stdin".into(),
            message: error.to_string(),
        })?;
    let workspace = session_workspace(home, input.session_id.as_deref(), input.cwd.as_deref())?;
    let runs = match &workspace {
        Some(workspace) => {
            live_runs_of(home, &workspace.project, &workspace_name(&workspace.branch))?
        }
        None => Vec::new(),
    };
    let document = json!({
        "project": workspace.as_ref().map(|workspace| &workspace.project),
        "branch": workspace.as_ref().map(|workspace| &workspace.branch),
        "runs": runs.iter().map(|run| run_document(run, None)).collect::<Vec<_>>(),
    });
    out.result(&document, |_| {
        if let Some(workspace) = &workspace {
            // Claude Code shows the colors, but reads them from a pipe.
            let branch = console::style(&workspace.branch).cyan().force_styling(true);
            println!("octok: {branch}");
            print_service_addresses(&runs);
        }
    });
    Ok(())
}

/// Project and branch of the workspace a command acts on: `branch`, else the one of the
/// workspace that contains the current directory. `usage` shows how to pass the branch.
fn target_workspace(
    registry: &Registry,
    explicit_project: Option<&str>,
    branch: Option<&str>,
    usage: &'static str,
) -> Result<(String, String)> {
    if let Some(branch) = branch {
        let project_name = registry.resolve_project(explicit_project)?;
        return Ok((project_name, branch.to_string()));
    }
    let dir = std::env::current_dir().ok();
    let workspace = session_workspace(registry.home(), None, dir.as_deref())?
        .ok_or(Error::NotInWorkspace(usage))?;
    Ok((workspace.project, workspace.branch))
}

/// Saves the workspace for `octok statusline` when Claude Code runs this command.
fn remember_claude_session(home: &Home, project_name: &str, branch: &str) {
    let Some(session) = std::env::var("CLAUDE_CODE_SESSION_ID")
        .ok()
        .filter(|session| !session.is_empty())
    else {
        return;
    };
    let workspace = SessionWorkspace {
        project: project_name.to_string(),
        branch: branch.to_string(),
    };
    if let Err(error) = remember_session(home, &session, &workspace) {
        eprintln!("warning: the status line will not show `{branch}`: {error}");
    }
}

fn as_strs(values: &[String]) -> Vec<&str> {
    values.iter().map(String::as_str).collect()
}

/// `--location` connects to the machine once, to find the octok home there.
/// Fails before any question is asked and before another machine is reached.
fn refuse_unusable_project_name(registry: &Registry, name: &str) -> Result<()> {
    Project::new(name, DEFAULT_BASE)?;
    if registry.list_projects()?.iter().any(|known| known == name) {
        return Err(Error::ProjectExists(name.to_string()));
    }
    Ok(())
}

fn resolve_optional_location(input: Option<&str>) -> Result<Option<Location>> {
    input.map(resolve_location).transpose()
}

/// The other machines of a project, each one once.
fn remote_hosts(project: &Project) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    for location in project.locations() {
        if let Some(host) = location.host()
            && !hosts.iter().any(|known| known == host)
        {
            hosts.push(host.to_string());
        }
    }
    hosts
}

/// Unlocks the key of `host`, or of every other machine of the project.
fn set_ssh_passphrase(
    registry: &Registry,
    host: Option<String>,
    resolve_project: impl FnOnce() -> Result<String>,
) -> Result<()> {
    let hosts = match host {
        Some(host) => vec![host],
        None => {
            let project = registry.load_project(&resolve_project()?)?;
            let hosts = remote_hosts(&project);
            if hosts.is_empty() {
                println!("project `{}` has no repo on another machine", project.name);
            }
            hosts
        }
    };
    remember_passphrases(&hosts)
}

/// `ssh-add` asks for each passphrase at the terminal: octok never sees it.
fn remember_passphrases(hosts: &[String]) -> Result<()> {
    for host in hosts {
        let keys = Ssh::new(host)?.remember_passphrase()?;
        if keys.is_empty() {
            println!("{host}: ssh uses no key file for this machine");
        }
        for key in keys {
            println!("{host}: added {} to the ssh agent", key.display());
        }
    }
    Ok(())
}

/// Asks only a person at a terminal: scripts and agents get the error instead of a
/// question nobody answers.
fn confirm_missing_base(out: Output) -> impl FnOnce(&str, &str) -> Result<bool> {
    move |repo, base| {
        if !out.may_ask() {
            return Ok(false);
        }
        widgets::confirm(&format!(
            "branch `{base}` is not on the remote of `{repo}`. Use it as base anyway?"
        ))
    }
}

/// The spinner of a clone, ended once by whatever comes first: a question or the end.
struct Cloning {
    key: String,
    spinner: Cell<Option<Spinner>>,
}

impl Cloning {
    fn start(key: &str) -> Self {
        Git::never_show_progress();
        let spinner = Spinner::start(&format!("Cloning {key}{}", theme::ELLIPSIS));
        Self {
            key: key.to_string(),
            spinner: Cell::new(Some(spinner)),
        }
    }

    fn done(&self) {
        self.end(None);
    }

    /// The flags were checked before the clone, so only an error of git or ssh is the clone's.
    fn end(&self, error: Option<&Error>) {
        let Some(spinner) = self.spinner.take() else {
            return;
        };
        match error {
            None => spinner.done(&format!("Cloned {}", self.key)),
            Some(
                Error::CommandFailed { .. }
                | Error::Ssh { .. }
                | Error::Spawn { .. }
                | Error::ToolNotFound(_)
                | Error::UnexpectedOutput { .. },
            ) => spinner.failed(&format!("Could not clone {}", self.key)),
            Some(_) => spinner.clear(),
        }
    }
}
