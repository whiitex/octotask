use std::io::{PipeReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use super::utils::{Place, run_checked, run_partial, spawn_piped};
use crate::{Error, Location, Result};

/// Runs the commands of a repo in the directory `$1`: the setup `$3` if it is due, then
/// `$2`. It stops them when stdin closes: that is how octok asks for a stop, and what
/// happens by itself when octok dies.
///
/// Stdin starts with the env of the commands, as `NAME=value` lines and an empty one: not argv.
///
/// Each command runs at a terminal of its own, made by `script`, so that it prints in
/// color: the output that octok reads is what that terminal shows. Without `script`, the
/// commands write to octok directly.
///
/// A stop is SIGTERM to the commands, and SIGKILL ten seconds later to what is still there.
/// The commands get the same treatment when they end by themselves, so nothing they started
/// outlives them. At a terminal the commands have a process group of their own, kept in
/// `$scratch/group`, and `script` stays out of the stop: a signaled `script` kills its
/// command without letting it finish, and prints about it.
///
/// With `$4`, a number of seconds, octok also writes to stdin every few seconds, and that
/// long a silence is a stop too: a connection that died without closing never closes stdin.
///
/// The setup is due until it succeeds, and again when its text changes: the text of the
/// last one that succeeded is kept in the git directory of the checkout.
///
/// The signals go to group `0`, the one of this shell: it must have a group of its own.
const SUPERVISOR: &str = r#"
dir=$1 run=$2 setup=$3 silence=$4
set --
while IFS= read -r assignment && [ -n "$assignment" ]; do
    set -- "$@" "$assignment"
done
cd "$dir" || exit
exec 3<&0
trap 'stopping=1' TERM

# The `script` of util-linux takes the command with `-c`, the one of BSD after the file.
terminal=
if script -qec true /dev/null </dev/null >/dev/null 2>&1; then
    terminal=util-linux
elif script -q /dev/null true </dev/null >/dev/null 2>&1; then
    terminal=bsd
fi
[ -z "$terminal" ] || scratch=$(mktemp -d) || terminal=

# Run by `sh` at the terminal: records its group, then runs the command `$OCTOK_COMMAND`
# unless a stop came before the group was there to be signaled.
# The terminal has no size until it is given one. Without the trap, `script` of BSD would
# report a command that a signal ended as the signal number, not as 128 plus it; this
# shell's own stderr is dropped, where it would write `Terminated` for it. The subshell
# keeps that so in `dash`, which holds a command's redirections while it waits for it.
at_terminal='printf %s "$$" >"$OCTOK_GROUP"
[ ! -e "$OCTOK_STOPPED" ] || exit 143
stty cols 80 rows 24 2>/dev/null
case $TERM in "" | dumb) export TERM=xterm-256color ;; esac
if [ -n "$OCTOK_SHELL" ]; then SHELL=$OCTOK_SHELL; else unset SHELL; fi
command=$OCTOK_COMMAND
unset OCTOK_COMMAND OCTOK_GROUP OCTOK_STOPPED OCTOK_SHELL
trap : TERM
exec 3>&2 2>/dev/null
(exec sh -c "$command" 2>&3 3>&-)
exit "$?"'

# Sends the signal `$1` to the process group of the last command at a terminal. The mark comes
# first: a command whose group is not recorded yet sees it once it records its group.
signal_terminal() {
    [ -n "$terminal" ] || return 0
    : >"$scratch/stopped"
    group=$(cat "$scratch/group" 2>/dev/null)
    [ -z "$group" ] || kill -"$1" -"$group" 2>/dev/null
}

# Returns when octok asks for a stop, or when this shell is signaled.
await_stop() {
    beats=
    [ -z "$silence" ] || beats=$(mktemp) || beats=
    if [ -z "$beats" ]; then
        cat <&3
        return
    fi
    # Each heartbeat makes the file grow, and the end of stdin deletes it.
    { cat <&3 >>"$beats"; rm -f "$beats"; } &
    quiet=0
    seen=
    while [ -z "$signaled" ] && [ "$quiet" -lt "$silence" ]; do
        sleep 1
        now=$(wc -c <"$beats") || break
        if [ "$now" = "$seen" ]; then quiet=$((quiet + 1)); else quiet=0; fi
        seen=$now
    done
    rm -f "$beats"
}

{
    trap 'signaled=1' TERM
    await_stop
    exec 3<&-
    if [ -z "$signaled" ]; then
        signal_terminal TERM
        if [ -n "$terminal" ]; then kill -TERM "$$"; else kill -TERM 0; fi
    fi
    sleep 10
    group=
    [ -z "$terminal" ] || group=$(cat "$scratch/group" 2>/dev/null)
    [ -z "$terminal" ] || rm -rf "$scratch"
    # One call: this shell must still be there for the second group, and the commands
    # must die before the main shell sees them end and exits by itself.
    kill -KILL ${group:+"-$group"} 0
} >/dev/null 2>&1 &
exec 3<&-

# Runs the command `$1` at a terminal whose input stays open and empty: `script` of BSD
# echoes `^D` when its input ends, and fails on a FIFO. `cat` ends with the writer of the
# FIFO, once `script` has ended.
run_at_terminal() {
    rm -f "$scratch/input"
    mkfifo "$scratch/input" || exec sh -c "$1"
    cat "$scratch/input" 2>/dev/null | {
        exec 4>"$scratch/input"
        export OCTOK_COMMAND="$1" OCTOK_GROUP="$scratch/group" OCTOK_STOPPED="$scratch/stopped"
        export OCTOK_SHELL="${SHELL-}"
        if [ "$terminal" = util-linux ]; then
            SHELL=/bin/sh script -qec "$at_terminal" /dev/null 4>&-
        else
            script -q /dev/null sh -c "$at_terminal" 4>&-
        fi
    }
}

# Runs the command `$1` to its end, with the environment `$2...`, and leaves its exit status
# in `$status`. A trapped signal ends `wait` early, with the command still running.
# `dash` writes `Terminated` for a command that a signal ended: octok reports that itself.
# Exported in a subshell, not given to `env`, whose argv `ps` shows; the command stays last.
supervised() {
    printf '$ %s\n' "$1"
    (
        set -- "$@" "$1"
        shift
        while [ "$#" -gt 1 ]; do
            export "$1"
            shift
        done
        if [ -n "$terminal" ]; then run_at_terminal "$1"; else exec sh -c "$1"; fi
    ) </dev/null &
    command=$!
    wait "$command" 2>/dev/null
    status=$?
    while kill -0 "$command" 2>/dev/null; do
        wait "$command" 2>/dev/null
        status=$?
    done
}

status=0
if [ -n "$setup" ]; then
    marker=$(git rev-parse --git-dir)/octok-setup || exit
    if [ "$(cat "$marker" 2>/dev/null)" != "$(printf '%s' "$setup")" ]; then
        supervised "$setup" "$@"
        [ "$status" -ne 0 ] || printf '%s\n' "$setup" >"$marker"
    fi
fi
if [ "$status" -eq 0 ] && [ -z "$stopping" ]; then
    supervised "$run" "$@"
fi
if [ -z "$stopping" ]; then
    signal_terminal TERM
    kill -TERM 0
fi
exit "$status"
"#;

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);

/// Seconds without a heartbeat after which a command on another machine stops by itself.
const SILENCE_LIMIT: &str = "30";

/// The shell commands of one repo.
pub(crate) struct Commands<'a> {
    pub(crate) run: &'a str,
    /// Run before `run` until it succeeds once, and again when it changes.
    pub(crate) setup: Option<&'a str>,
    /// The environment of both, by name. No name or value holds a newline.
    pub(crate) env: Vec<(String, String)>,
}

/// Shell commands left running on the machine of a location.
pub(crate) struct Supervised {
    pub(crate) lifeline: Lifeline,
    /// What the commands write to stdout and stderr.
    pub(crate) output: PipeReader,
    pub(crate) process: Child,
}

/// Keeps supervised commands running: dropping it stops them.
pub(crate) struct Lifeline {
    stdin: Arc<Mutex<Option<ChildStdin>>>,
}

/// Starts the commands with `sh` in `dir`, on the machine of `location`.
pub(crate) fn supervise(
    location: &Location,
    dir: &Path,
    commands: &Commands,
) -> Result<Supervised> {
    let is_remote = location.host().is_some();
    let dir = dir.to_string_lossy();
    let setup = commands.setup.unwrap_or_default();
    let silence = if is_remote { SILENCE_LIMIT } else { "" };
    let args = ["-c", SUPERVISOR, "sh", &dir, commands.run, setup, silence];
    let (mut process, output) = spawn_piped("sh", Place::machine(location), &args)?;
    let mut stdin = process.stdin.take().expect("stdin is piped");
    // A supervisor that died already closed its end: its exit is what octok then reports.
    let _ = stdin.write_all(env_block(&commands.env).as_bytes());
    let lifeline = Lifeline {
        stdin: Arc::new(Mutex::new(Some(stdin))),
    };
    if is_remote {
        send_heartbeats(Arc::clone(&lifeline.stdin));
    }
    Ok(Supervised {
        lifeline,
        output,
        process,
    })
}

/// Runs a `sh` script on the machine of `location` and returns what it printed.
/// `name` stands for the text of the script in an error.
pub(crate) fn run_script(
    location: &Location,
    name: &'static str,
    script: &str,
    args: &[&str],
) -> Result<String> {
    let place = Place::machine(location);
    run_checked("sh", place, &script_args(script, args)).map_err(|error| named(error, name))
}

/// Like `run_script`, for a thread nobody watches (unattended), keeping what a failed script printed.
pub(crate) fn run_script_unattended(
    location: &Location,
    name: &'static str,
    script: &str,
    args: &[&str],
) -> (String, Result<()>) {
    let place = Place::machine(location).unattended();
    let (printed, ended) = run_partial("sh", place, &script_args(script, args));
    (printed, ended.map_err(|error| named(error, name)))
}

fn script_args<'a>(script: &'a str, args: &[&'a str]) -> Vec<&'a str> {
    let mut all = vec!["-c", script, "sh"];
    all.extend(args);
    all
}

/// The error of a script, with `name` in place of its text.
fn named(error: Error, name: &'static str) -> Error {
    match error {
        Error::CommandFailed {
            dir,
            status,
            stderr,
            ..
        } => Error::CommandFailed {
            command: format!("sh ({name})"),
            dir,
            status,
            stderr,
        },
        other => other,
    }
}

/// The first lines the supervisor reads: `NAME=value` each, then an empty line.
fn env_block(env: &[(String, String)]) -> String {
    let mut block: String = env
        .iter()
        .map(|(name, value)| format!("{name}={value}\n"))
        .collect();
    block.push('\n');
    block
}

impl Drop for Lifeline {
    fn drop(&mut self) {
        *self.stdin.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// Writes to `stdin` every few seconds, until the lifeline is dropped or nobody reads.
fn send_heartbeats(stdin: Arc<Mutex<Option<ChildStdin>>>) {
    thread::spawn(move || {
        loop {
            thread::sleep(HEARTBEAT_INTERVAL);
            let mut stdin = stdin.lock().unwrap_or_else(PoisonError::into_inner);
            let sent = stdin
                .as_mut()
                .is_some_and(|stdin| stdin.write_all(b"\n").is_ok());
            if !sent {
                break;
            }
        }
    });
}
