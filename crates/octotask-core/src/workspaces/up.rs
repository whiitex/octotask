use std::collections::HashMap;
use std::io::{BufRead, BufReader, PipeReader};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use serde::Serialize;
use serde::ser::{SerializeMap, Serializer};

use super::logs::{Outcome, RepoStart, RunLog};
use super::workspace::{Member, chosen_keys, members_of_existing, only_chosen};
use crate::adapters::{Commands, Lifeline, Supervised, supervise};
use crate::{Error, Home, Project, Result};

/// What the commands of a workspace do while `Running::wait` follows them.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum UpEvent<'a> {
    /// One line shown for a repo: a command octok runs, after `$ `, or what it wrote to
    /// stdout or stderr.
    Output { repo: &'a str, line: &'a str },
    Exited {
        repo: &'a str,
        #[serde(flatten, serialize_with = "code_and_signal")]
        status: ExitStatus,
        outcome: Outcome,
    },
    /// The run folder could not be written: the commands go on, and it is not written again.
    Warning { message: &'a str },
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
    /// Set at the first write error of `log`, after which it is not written again.
    log_failed: bool,
}

/// Asks the commands of a workspace to stop, from any thread.
pub struct Stopper(Sender<Message>);

struct Service {
    repo: String,
    /// `None` once the commands were asked to stop, or have ended.
    lifeline: Option<Lifeline>,
}

enum Message {
    Output { service: usize, line: String },
    Exited { service: usize, status: ExitStatus },
    Stop,
}

/// Starts the repos of the workspace in their checkouts, each with its `run` command
/// after the setup that is due. `repos` are keys or aliases: none means every repo that
/// has a `run` command. Nothing is started unless every one of them can be.
pub fn start_workspace(
    home: &Home,
    project: &Project,
    workspace: &str,
    repos: &[&str],
) -> Result<Running> {
    let to_run = repos_to_run(home, project, workspace, repos)?;
    let log = RunLog::create(home, &project.name, workspace, &repo_starts(&to_run)?)?;
    let (sender, messages) = mpsc::channel();
    let mut services = Vec::new();
    for (member, commands) in &to_run {
        let supervised = supervise(&member.location, &member.worktree, commands)?;
        let lifeline = follow(services.len(), supervised, sender.clone());
        services.push(Service {
            repo: member.key.to_string(),
            lifeline: Some(lifeline),
        });
    }
    Ok(Running {
        services,
        messages,
        sender,
        log,
        log_failed: false,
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
                Message::Exited { service, status } => {
                    running -= 1;
                    all_succeeded &= status.success();
                    self.services[service].lifeline = None;
                    let outcome = Outcome::of(status, stopping);
                    on_event(UpEvent::Exited {
                        repo: &self.services[service].repo,
                        status,
                        outcome,
                    });
                    self.record(&mut on_event, |log| log.exited(service, status, outcome));
                }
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

    /// Writes to the run folder, reporting its first failure as a warning and trying no write after it.
    fn record(
        &mut self,
        on_event: &mut impl FnMut(UpEvent),
        write: impl FnOnce(&mut RunLog) -> Result<()>,
    ) {
        if self.log_failed {
            return;
        }
        if let Err(error) = write(&mut self.log) {
            self.log_failed = true;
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

/// The repos to start with their commands, once it is sure that each one has a checkout.
fn repos_to_run<'a>(
    home: &Home,
    project: &'a Project,
    workspace: &str,
    repos: &[&str],
) -> Result<Vec<(Member<'a>, Commands<'a>)>> {
    let members = members_of_existing(home, project, workspace)?;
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
        member.require_worktree(workspace)?;
        let setup = member.repo.setup.as_deref();
        let env = project.resolved_env(member.key, workspace)?;
        to_run.push((member, Commands { run, setup, env }));
    }
    if to_run.is_empty() {
        return Err(Error::NothingToRun(workspace.to_string()));
    }
    Ok(to_run)
}

/// What the run folder says about each repo to run, read before anything starts.
fn repo_starts<'a>(to_run: &'a [(Member, Commands)]) -> Result<Vec<RepoStart<'a>>> {
    to_run
        .iter()
        .map(|(member, _)| {
            let git = member.git();
            Ok(RepoStart {
                key: member.key,
                alias: member.repo.alias.as_deref(),
                host: member.location.host(),
                branch: git.current_branch()?,
                commit: git.full_hash("HEAD")?,
            })
        })
        .collect()
}

/// Reports the output and the end of the commands of a repo, from a thread of its own.
/// Returns what stops them when dropped.
fn follow(service: usize, supervised: Supervised, sender: Sender<Message>) -> Lifeline {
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
        let _ = sender.send(Message::Exited { service, status });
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
