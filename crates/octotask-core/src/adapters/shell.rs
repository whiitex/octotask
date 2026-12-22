use std::io::{PipeReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use super::utils::{Place, run_checked, run_partial, spawn_piped};
use crate::{Error, Location, Result};

/// Runs the commands of a repo in the directory `$1`: the setup `$4` and the build `$8` that
/// are due, then `$2`. It stops them when stdin closes: that is how octok asks for a stop, and
/// what happens by itself when octok dies.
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
/// With `$3`, a number of seconds, octok also writes to stdin every few seconds, and that
/// long a silence is a stop too: a connection that died without closing never closes stdin.
///
/// A step, setup or build, has its inputs, its check and whether it is forced in the three
/// arguments after its command. It is due when forced, when it has no saved state or another
/// one, or when its check fails; the build also after a setup that ran. The state of the last
/// success is kept in the git directory of the checkout: the command, then with inputs the
/// digest of the env and the inputs. Only git reads them, so a machine needs nothing else.
///
/// The signals go to group `0`, the one of this shell: it must have a group of its own.
const SUPERVISOR: &str = r#"
dir=$1 run=$2 silence=$3
setup=$4 setup_inputs=$5 setup_check=$6 setup_forced=$7
build=$8 build_inputs=$9 build_check=${10} build_forced=${11}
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
# FIFO, once `script` has ended. `$2`, `$3` and `$4` are `$terminal`, `$scratch` and
# `$at_terminal`, which an exported env value of the same name would replace.
run_at_terminal() {
    rm -f "$3/input"
    mkfifo "$3/input" || exec sh -c "$1"
    cat "$3/input" 2>/dev/null | {
        exec 4>"$3/input"
        export OCTOK_COMMAND="$1" OCTOK_GROUP="$3/group" OCTOK_STOPPED="$3/stopped"
        export OCTOK_SHELL="${SHELL-}"
        if [ "$2" = util-linux ]; then
            SHELL=/bin/sh script -qec "$4" /dev/null 4>&-
        else
            script -q /dev/null sh -c "$4" 4>&-
        fi
    }
}

# Runs the command `$1` to its end, with the environment `$2...`, and leaves its exit status
# in `$status`. A trapped signal ends `wait` early, with the command still running.
# `dash` writes `Terminated` for a command that a signal ended: octok reports that itself.
# Exported in a subshell, not given to `env`, whose argv `ps` shows; the command and the
# variables read after the exports stay last, out of reach of an env name.
supervised() {
    printf '$ %s\n' "$1"
    (
        set -- "$@" "$1" "$terminal" "$scratch" "$at_terminal"
        shift
        while [ "$#" -gt 4 ]; do
            export "$1"
            shift
        done
        if [ -n "$2" ]; then run_at_terminal "$@"; else exec sh -c "$1"; fi
    ) </dev/null &
    command=$!
    wait "$command" 2>/dev/null
    status=$?
    while kill -0 "$command" 2>/dev/null; do
        wait "$command" 2>/dev/null
        status=$?
    done
}

# Prints the state of the step with the command `$1` and the inputs `$2`, in the env `$3...`.
# Without inputs it is the command alone, as the state of setup always was. The env enters
# only the digest, so no value is saved.
step_state() {
    printf '%s' "$1"
    [ -n "$2" ] || return 0
    inputs=$2
    shift 2
    printf '\n%s' "$(inputs_digest "$inputs" "$@")"
}

# Prints the digest of the env `$2...` and of the files under the paths `$1`, one per line:
# those git tracks or does not ignore, and each path that is itself a file, ignored or not.
# Nothing is written to git. A name that starts with `./` is never one that `--stdin-paths`
# unquotes, and an unreadable file is left out because git would stop at it.
inputs_digest() (
    IFS='
'
    set -f
    paths=$1
    shift
    files=$(
        for path in $paths; do
            git --literal-pathspecs ls-files -z -co --exclude-standard -- "$path" | tr '\0' '\n'
            printf '%s\n' "$path"
        done | LC_ALL=C sort -u | while IFS= read -r file; do
            [ ! -f "$file" ] || [ ! -r "$file" ] || printf './%s\n' "$file"
        done
    )
    {
        printf '%s\n' "$@"
        printf '%s\n' "$files"
        [ -z "$files" ] || printf '%s\n' "$files" | git hash-object --no-filters --stdin-paths
    } | git hash-object --stdin
)

# Whether a stop came. The mark is there before the signal, the trap may run only later.
stop_came() {
    [ -n "$stopping" ] || { [ -n "$terminal" ] && [ -e "$scratch/stopped" ]; }
}

# Runs the step whose state is kept in `$1` of the git directory, with the command `$2`, the
# inputs `$3` and the check `$4`, when it is due or `$5` forces it. The env is `$6...`.
# Leaves the exit status in `$status`, and sets `$step_ran` when the command ran. A command
# that a stop ended has not finished, even with the status 0 that `next build` then has.
run_step() {
    [ -n "$2" ] || return 0
    step_marker=$(git rev-parse --git-dir)/$1 || exit
    step_command=$2 step_inputs=$3 step_check=$4 step_due=$5
    shift 5
    step_state=$(step_state "$step_command" "$step_inputs" "$@") || exit
    if [ -z "$step_due" ] && [ "$(cat "$step_marker" 2>/dev/null)" != "$step_state" ]; then
        step_due=1
    fi
    if [ -z "$step_due" ] && [ -n "$step_check" ] && [ -z "$stopping" ]; then
        supervised "$step_check" "$@"
        [ -z "$stopping" ] || return 0
        [ "$status" -eq 0 ] || step_due=1
        status=0
    fi
    [ -n "$step_due" ] && [ -z "$stopping" ] || return 0
    rm -f "$step_marker"
    step_ran=1
    supervised "$step_command" "$@"
    [ "$status" -ne 0 ] || stop_came || printf '%s\n' "$step_state" >"$step_marker"
}

status=0
step_ran=
run_step octok-setup "$setup" "$setup_inputs" "$setup_check" "$setup_forced" "$@"
[ -z "$step_ran" ] || build_forced=1
if [ "$status" -eq 0 ] && [ -z "$stopping" ]; then
    run_step octok-build "$build" "$build_inputs" "$build_check" "$build_forced" "$@"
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
    /// Run before `build` when it is due.
    pub(crate) setup: Option<Step<'a>>,
    /// Run before `run` when it is due.
    pub(crate) build: Option<Step<'a>>,
    /// The environment of every command, by name. No name or value holds a newline.
    pub(crate) env: Vec<(String, String)>,
}

/// A command that runs only when it is due: never run, forced, changed, or failing its check.
pub(crate) struct Step<'a> {
    pub(crate) command: &'a str,
    /// Paths relative to the checkout whose content decides whether it is due, each on one line.
    pub(crate) inputs: &'a [String],
    /// Run when the step looks up to date: a failure makes it due.
    pub(crate) check: Option<&'a str>,
    pub(crate) forced: bool,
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
    let silence = if is_remote { SILENCE_LIMIT } else { "" };
    let mut args = vec!["-c", SUPERVISOR, "sh", &dir, commands.run, silence];
    let (setup, build) = (
        step_args(commands.setup.as_ref()),
        step_args(commands.build.as_ref()),
    );
    args.extend(setup.iter().chain(&build).map(String::as_str));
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

/// The command, inputs, check and `forced` of a step, as the supervisor reads them: empty if none.
fn step_args(step: Option<&Step>) -> [String; 4] {
    let Some(step) = step else {
        return Default::default();
    };
    [
        step.command.to_string(),
        step.inputs.join("\n"),
        step.check.unwrap_or_default().to_string(),
        if step.forced { "1" } else { "" }.to_string(),
    ]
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
