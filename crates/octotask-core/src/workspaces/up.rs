use std::collections::HashMap;
use std::io::{BufRead, BufReader, PipeReader};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::Serialize;
use serde::ser::{SerializeMap, Serializer};

use indexmap::IndexMap;

use super::log_files::LogFiles;
use super::ports::choose_ports;
use super::runs::{Outcome, RepoStart, RunLog, plain_text};
use super::workspace::{
    Member, chosen_keys, members_of_existing, only_chosen, shown_branch, workspace_name,
};
use crate::adapters::{Commands, Lifeline, Step, Supervised, require_rsync, supervise};
use crate::{Error, Home, Project, Repo, Result};

/// How often the log files of a running repo are copied.
const COPY_INTERVAL: Duration = Duration::from_secs(5);

/// What the commands of a workspace do while `Running::wait` follows them.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum UpEvent<'a> {
    /// One line shown for a repo: a command octok runs, after `$ `, or what it wrote to
    /// stdout or stderr, colors included. A document has it without them.
    Output {
        repo: &'a str,
        #[serde(serialize_with = "without_colors")]
        line: &'a str,
    },
    Exited {
        repo: &'a str,
        #[serde(flatten, serialize_with = "code_and_signal")]
        status: ExitStatus,
        outcome: Outcome,
    },
    /// Something about the logs failed: the commands go on.
    Warning { message: &'a str },
}

fn without_colors<S: Serializer>(
    line: &&str,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(&plain_text(line))
}

/// `code` is `null` for a command ended by a signal, and `signal` is `null` otherwise.
fn code_and_signal<S: Serializer>(
    status: &ExitStatus,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(Some(2))?;
    map.serialize_entry("code", &status.code())?;
    map.serialize_entry("signal", &status.signal())?;
    map.end()
}

/// The commands of a workspace, started. Dropping it stops them.
pub struct Running {
    services: Vec<Service>,
    messages: Receiver<Message>,
    sender: Sender<Message>,
    log: RunLog,
    /// Set at the first write error of `log`: only that one is reported.
    warned: bool,
}

/// Where the output of a started repo is written.
pub(crate) struct TerminalLog<'a> {
    pub(crate) repo: &'a str,
    /// The alias, or the key, not padded.
    pub(crate) label: &'a str,
    pub(crate) path: &'a Path,
}

/// Asks the commands of a workspace to stop, from any thread.
pub struct Stopper(Sender<Message>);

struct Service {
    repo: String,
    /// `None` once the commands were asked to stop, or have ended.
    lifeline: Option<Lifeline>,
    /// How the commands ended, decided then and reported after the last copy of the log files.
    end: Option<(ExitStatus, Outcome)>,
}

enum Message {
    Output {
        service: usize,
        line: String,
    },
    /// The commands ended.
    Ended {
        service: usize,
        status: ExitStatus,
    },
    /// The last copy of the log files after `Ended` is done.
    Exited {
        service: usize,
    },
    Warning {
        message: String,
    },
    Stop,
}

/// Copies the log files of a repo every few seconds, from a thread of its own.
struct Copier {
    /// Dropped when the commands have ended, for the last copy.
    running: Sender<()>,
    thread: JoinHandle<()>,
}

/// Steps that run even when they look up to date.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Force {
    pub setup: bool,
    pub build: bool,
}

/// Starts the repos of the workspace of `branch` in their checkouts, each with its `run` command
/// after the setup and the build that are due. `repos` are keys or aliases: none means every
/// repo that has a `run` command. Nothing is started unless every one of them can be.
pub fn start_workspace(
    home: &Home,
    project: &Project,
    branch: &str,
    repos: &[&str],
    force: Force,
) -> Result<Running> {
    let mut to_run = repos_to_run(home, project, branch, repos, force)?;
    let workspace = &workspace_name(branch);
    let readers: Vec<_> = to_run
        .iter()
        .map(|(member, _)| (member.key, &member.location))
        .collect();
    let chosen = choose_ports(home, project, workspace, &readers)?;
    for (member, commands) in &mut to_run {
        commands.env = project.resolved_env(member.key, workspace, &chosen.ports)?;
    }
    let log_files = start_log_files(&to_run)?;
    let starts = repo_starts(&to_run)?;
    let checked_out = starts.iter().filter_map(|start| start.branch.clone());
    let branch = shown_branch(Some(project), branch, checked_out);
    let log = RunLog::create(home, &project.name, &branch, &starts, &chosen.ports)?;
    // The run folder now says which ports are taken.
    drop(chosen);
    let (sender, messages) = mpsc::channel();
    let mut services = Vec::new();
    for ((member, commands), log_files) in to_run.iter().zip(log_files) {
        let supervised = supervise(&member.location, &member.worktree, commands)?;
        let copier = log_files.map(|files| {
            Copier::start(member.key, files, log.files_dir(member.key), sender.clone())
        });
        let lifeline = follow(services.len(), supervised, copier, sender.clone());
        services.push(Service {
            repo: member.key.to_string(),
            lifeline: Some(lifeline),
            end: None,
        });
    }
    Ok(Running {
        services,
        messages,
        sender,
        log,
        warned: false,
    })
}

impl Running {
    /// Keys of the repos that were started.
    pub fn started(&self) -> impl Iterator<Item = &str> {
        self.services.iter().map(|service| service.repo.as_str())
    }

    pub fn stopper(&self) -> Stopper {
        Stopper(self.sender.clone())
    }

    /// The ports chosen for this run, by name.
    pub fn ports(&self) -> &IndexMap<String, u16> {
        self.log.ports()
    }

    /// Folder of this run's logs.
    pub fn logs(&self) -> &Path {
        self.log.dir()
    }

    /// Label of every started repo, by key: alias or key, padded to the widest.
    pub fn labels(&self) -> HashMap<String, String> {
        let labels = self
            .services
            .iter()
            .enumerate()
            .map(|(index, service)| (service.repo.clone(), self.log.label(index).to_string()));
        labels.collect()
    }

    /// Key, label and terminal log of every started repo, in the order they started.
    pub(crate) fn terminal_logs(&self) -> Vec<TerminalLog<'_>> {
        let logs = self
            .services
            .iter()
            .enumerate()
            .map(|(index, service)| TerminalLog {
                repo: &service.repo,
                label: self.log.plain_label(index),
                path: self.log.terminal_log(index),
            });
        logs.collect()
    }

    /// Follows the commands until all of them have ended, reporting what they print and
    /// how they end. Returns whether every repo ended well.
    pub fn wait(mut self, mut on_event: impl FnMut(UpEvent)) -> bool {
        let mut running = self.services.len();
        let mut all_succeeded = true;
        let mut stopping = false;
        while running > 0 {
            // Never fails: this `Running` holds a sender.
            let Ok(message) = self.messages.recv() else {
                break;
            };
            match message {
                Message::Output { service, line } => {
                    on_event(UpEvent::Output {
                        repo: &self.services[service].repo,
                        line: &line,
                    });
                    self.record(&mut on_event, |log| log.output(service, &line));
                }
                Message::Ended { service, status } => {
                    all_succeeded &= status.success();
                    let outcome = Outcome::of(status, stopping);
                    self.services[service].lifeline = None;
                    self.services[service].end = Some((status, outcome));
                    self.record(&mut on_event, |log| log.exited(service, status, outcome));
                }
                Message::Exited { service } => {
                    running -= 1;
                    let (status, outcome) = self.services[service].end.expect("ended before");
                    on_event(UpEvent::Exited {
                        repo: &self.services[service].repo,
                        status,
                        outcome,
                    });
                }
                Message::Warning { message } => on_event(UpEvent::Warning { message: &message }),
                Message::Stop => {
                    stopping = true;
                    for service in &mut self.services {
                        service.lifeline = None;
                    }
                    self.record(&mut on_event, RunLog::stop_requested);
                }
            }
        }
        self.record(&mut on_event, RunLog::finish);
        all_succeeded
    }

    /// Writes to the run folder, reporting only its first failure as a warning: every later
    /// write is still tried.
    fn record(
        &mut self,
        on_event: &mut impl FnMut(UpEvent),
        write: impl FnOnce(&mut RunLog) -> Result<()>,
    ) {
        if let Err(error) = write(&mut self.log)
            && !self.warned
        {
            self.warned = true;
            on_event(UpEvent::Warning {
                message: &error.to_string(),
            });
        }
    }
}

impl Stopper {
    pub fn stop(&self) {
        // Nobody listens once the commands have ended.
        let _ = self.0.send(Message::Stop);
    }
}

/// The repos to start with their commands, env not resolved yet, once it is sure that each
/// one has a checkout.
fn repos_to_run<'a>(
    home: &Home,
    project: &'a Project,
    branch: &str,
    repos: &[&str],
    force: Force,
) -> Result<Vec<(Member<'a>, Commands<'a>)>> {
    let members = members_of_existing(home, project, branch)?;
    let workspace = &workspace_name(branch);
    let chosen = chosen_keys(project, repos)?;
    for key in chosen.iter().flatten() {
        if project.effective_run(key, workspace).is_none() {
            return Err(Error::NoRunCommand(key.to_string()));
        }
    }
    let mut to_run = Vec::new();
    for member in only_chosen(members, chosen.as_deref()) {
        let Some(run) = project.effective_run(member.key, workspace) else {
            continue;
        };
        member.require_worktree(branch)?;
        let commands = Commands {
            run,
            setup: setup_step(member.repo, force.setup),
            build: build_step(member.repo, force.build),
            env: Vec::new(),
        };
        to_run.push((member, commands));
    }
    if to_run.is_empty() {
        return Err(Error::NothingToRun(branch.to_string()));
    }
    refuse_nothing_to_force(branch, &to_run, force)?;
    Ok(to_run)
}

fn setup_step(repo: &Repo, forced: bool) -> Option<Step<'_>> {
    Some(Step {
        command: repo.setup.as_deref()?,
        inputs: &repo.setup_inputs,
        check: repo.setup_check.as_deref(),
        forced,
    })
}

/// A build with neither inputs nor a check cannot tell it is up to date: it runs at every start.
fn build_step(repo: &Repo, forced: bool) -> Option<Step<'_>> {
    let plain = repo.build_inputs.is_empty() && repo.build_check.is_none();
    Some(Step {
        command: repo.build.as_deref()?,
        inputs: &repo.build_inputs,
        check: repo.build_check.as_deref(),
        forced: forced || plain,
    })
}

/// `--setup` and `--build` need a repo to start with that command.
fn refuse_nothing_to_force(
    branch: &str,
    to_run: &[(Member, Commands)],
    force: Force,
) -> Result<()> {
    let has = |step: fn(&Commands) -> bool| to_run.iter().any(|(_, commands)| step(commands));
    let steps = [
        (
            "setup",
            force.setup,
            has(|commands| commands.setup.is_some()),
        ),
        (
            "build",
            force.build,
            has(|commands| commands.build.is_some()),
        ),
    ];
    match steps.into_iter().find(|(_, forced, has)| *forced && !has) {
        Some((step, ..)) => Err(Error::NothingToForce {
            workspace: branch.to_string(),
            step,
        }),
        None => Ok(()),
    }
}

/// What the run folder says about each repo to run, read before anything starts.
fn repo_starts<'a>(to_run: &'a [(Member, Commands)]) -> Result<Vec<RepoStart<'a>>> {
    to_run
        .iter()
        .map(|(member, commands)| {
            let git = member.git();
            Ok(RepoStart {
                key: member.key,
                alias: member.repo.alias.as_deref(),
                location: member.location.to_string(),
                branch: git.current_branch()?,
                port: port_in(&commands.env),
                head: git.full_hash("HEAD")?,
                logs: &member.repo.logs,
            })
        })
        .collect()
}

fn port_in(env: &[(String, String)]) -> Option<u16> {
    let (_, value) = env.iter().find(|(name, _)| name == "PORT")?;
    value.parse().ok()
}

/// Marks the start of the logs of each repo that has log paths, once `rsync` is there to copy them.
fn start_log_files(to_run: &[(Member, Commands)]) -> Result<Vec<Option<LogFiles>>> {
    if to_run
        .iter()
        .any(|(member, _)| !member.repo.logs.is_empty())
    {
        require_rsync()?;
    }
    to_run
        .iter()
        .map(|(member, _)| {
            if member.repo.logs.is_empty() {
                return Ok(None);
            }
            LogFiles::start(&member.location, &member.worktree, &member.repo.logs).map(Some)
        })
        .collect()
}

impl Copier {
    /// Reports only the first failed copy of the repo `key`: every later round still tries.
    fn start(key: &str, files: LogFiles, to: PathBuf, sender: Sender<Message>) -> Self {
        let (running, ended) = mpsc::channel();
        let key = key.to_string();
        let thread = thread::spawn(move || {
            let mut warned = false;
            loop {
                let last = ended.recv_timeout(COPY_INTERVAL) != Err(RecvTimeoutError::Timeout);
                if let Err(error) = files.copy(&to)
                    && !warned
                {
                    warned = true;
                    let message = format!("cannot copy the logs of `{key}`: {error}");
                    let _ = sender.send(Message::Warning { message });
                }
                if last {
                    break;
                }
            }
        });
        Self { running, thread }
    }

    /// Makes the last copy and waits for it.
    fn finish(self) {
        drop(self.running);
        // A copier that panicked has nothing left to copy.
        let _ = self.thread.join();
    }
}

/// Reports the output and the end of the commands of a repo, from a thread of its own,
/// the end only after the last copy of its log files. Returns what stops them when dropped.
fn follow(
    service: usize,
    supervised: Supervised,
    copier: Option<Copier>,
    sender: Sender<Message>,
) -> Lifeline {
    let Supervised {
        lifeline,
        output,
        mut process,
    } = supervised;
    thread::spawn(move || {
        // Sending fails once nobody follows the commands: their output is still read to
        // its end, so they never block on it.
        read_lines(output, |line| {
            let _ = sender.send(Message::Output { service, line });
        });
        let status = process.wait().expect("the command is waited for once");
        let _ = sender.send(Message::Ended { service, status });
        if let Some(copier) = copier {
            copier.finish();
        }
        let _ = sender.send(Message::Exited { service });
    });
    lifeline
}

fn read_lines(output: PipeReader, mut on_line: impl FnMut(String)) {
    let mut output = BufReader::new(output);
    let mut bytes = Vec::new();
    while output
        .read_until(b'\n', &mut bytes)
        .is_ok_and(|read| read > 0)
    {
        let line = String::from_utf8_lossy(&bytes);
        on_line(line.trim_end_matches(['\n', '\r']).to_string());
        bytes.clear();
    }
}
