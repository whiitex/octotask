//! How a person or another process stops or restarts `octok up`: signals, and keys at the terminal.

use std::ffi::{CStr, OsStr};
use std::fs::{File, OpenOptions};
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::mem;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use octotask_core::Stopper;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

/// How often octok looks whether a shell took the terminal, or gave it back with other settings.
const SHELL_CHECK: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Request {
    Restart,
    Stop,
}

/// Stops the run of the moment when asked to, and remembers why.
#[derive(Clone)]
pub(crate) struct Controls(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    /// `None` between two runs.
    stopper: Option<Stopper>,
    request: Option<Request>,
}

impl Controls {
    /// From now on Ctrl-C, and a signal that ends octok or its terminal, only asks for a stop.
    pub(crate) fn listen_to_signals() -> Self {
        let controls = Self(Arc::default());
        let mut signals =
            Signals::new([SIGINT, SIGTERM, SIGHUP]).expect("signal handlers can be installed");
        let asked = controls.clone();
        thread::spawn(move || {
            for _signal in signals.forever() {
                asked.ask(Request::Stop);
            }
        });
        controls
    }

    /// Makes `stopper` the one to use, at once if a stop came while the run was starting.
    pub(crate) fn follow(&self, stopper: Stopper) {
        let mut state = self.state();
        if state.request.is_some() {
            stopper.stop();
        }
        state.stopper = Some(stopper);
    }

    /// What was asked since the last call, once the run has ended or could not start.
    pub(crate) fn take_request(&self) -> Option<Request> {
        let mut state = self.state();
        state.stopper = None;
        state.request.take()
    }

    /// A stop wins over a restart, and the same request counts once.
    fn ask(&self, request: Request) {
        let mut state = self.state();
        if state.request == Some(Request::Stop) || state.request == Some(request) {
            return;
        }
        state.request = Some(request);
        if let Some(stopper) = &state.stopper {
            stopper.stop();
        }
        drop(state);
        let said = match request {
            Request::Restart => "restarting...",
            Request::Stop => "stopping...",
        };
        // The terminal may be the thing that just went away.
        let _ = writeln!(io::stderr(), "{said}");
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Reads the keys pressed at the terminal, until it is dropped: then the terminal is as before.
pub(crate) struct Keys {
    settings: libc::termios,
    /// Dropped to end the thread.
    listening: Option<PipeWriter>,
    thread: Option<JoinHandle<()>>,
}

impl Keys {
    /// `None` when the terminal is not octok's to read, as in the background of a shell.
    ///
    /// `r` restarts the run, and `s` calls `show_status`.
    pub(crate) fn listen(
        controls: &Controls,
        show_status: impl Fn() + Send + 'static,
    ) -> Option<Self> {
        if !in_foreground() {
            return None;
        }
        let terminal = open_terminal()?;
        let (ended, listening) = io::pipe().ok()?;
        let settings = terminal_settings()?;
        read_key_by_key(settings, libc::TCSAFLUSH);
        let controls = controls.clone();
        let thread = thread::spawn(move || {
            while let Some(keys) = next_keys(&terminal, &ended) {
                keys.iter()
                    .for_each(|key| press(*key, &controls, &show_status));
            }
        });
        Some(Self {
            settings,
            listening: Some(listening),
            thread: Some(thread),
        })
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.listening = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // From the background it would suspend octok, and the shell has its own settings by then.
        if in_foreground() {
            // SAFETY: puts back settings that tcgetattr filled.
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.settings);
            }
        }
    }
}

fn press(key: u8, controls: &Controls, show_status: &impl Fn()) {
    match key {
        b'r' => controls.ask(Request::Restart),
        b's' => show_status(),
        // The terminal no longer echoes it, and people part the output with blank lines.
        b'\n' => {
            let _ = writeln!(io::stderr());
        }
        _ => {}
    }
}

/// Waits for keys, for a short time. `None` once `ended` closes or the terminal is gone.
fn next_keys(mut terminal: &File, ended: &PipeReader) -> Option<Vec<u8>> {
    let mut sources = [readable(terminal), readable(ended)];
    // SAFETY: poll only writes to the array it is given, whose length is right.
    let ready = unsafe {
        libc::poll(
            sources.as_mut_ptr(),
            sources.len() as libc::nfds_t,
            SHELL_CHECK.as_millis() as libc::c_int,
        )
    };
    if ready < 0 {
        let interrupted = io::Error::last_os_error().kind() == io::ErrorKind::Interrupted;
        return interrupted.then(Vec::new);
    }
    let [keys_ready, run_ended] = sources.map(|source| source.revents);
    if run_ended != 0 || keys_ready & !libc::POLLIN != 0 {
        return None;
    }
    // In the background the keys are for the shell, and reading them would suspend octok.
    if in_foreground() {
        take_the_terminal_back();
        let mut keys = [0; 64];
        match terminal.read(&mut keys) {
            Ok(0) => return None,
            Ok(read) => return Some(keys[..read].to_vec()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    if ready > 0 {
        thread::sleep(SHELL_CHECK);
    }
    Some(Vec::new())
}

fn readable(source: &impl AsRawFd) -> libc::pollfd {
    libc::pollfd {
        fd: source.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }
}

/// The terminal of stdin, opened again so that only octok reads it without blocking: a read
/// that waits for a whole line, as after a `fg`, would keep octok from ending.
fn open_terminal() -> Option<File> {
    let mut name = [0; 256];
    // SAFETY: ttyname_r writes at most the length of the buffer, and ends the name with a NUL.
    let failed = unsafe { libc::ttyname_r(libc::STDIN_FILENO, name.as_mut_ptr(), name.len()) };
    if failed != 0 {
        return None;
    }
    // SAFETY: as above.
    let name = unsafe { CStr::from_ptr(name.as_ptr()) };
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(OsStr::from_bytes(name.to_bytes()))
        .ok()
}

/// Reads key by key again after a `Ctrl-Z` and a `fg`: the shell leaves the terminal reading lines.
fn take_the_terminal_back() {
    if let Some(settings) = terminal_settings()
        && settings.c_lflag & libc::ICANON != 0
    {
        read_key_by_key(settings, libc::TCSANOW);
    }
}

fn terminal_settings() -> Option<libc::termios> {
    // SAFETY: tcgetattr only fills the struct, and fails without touching it.
    unsafe {
        let mut settings: libc::termios = mem::zeroed();
        (libc::tcgetattr(libc::STDIN_FILENO, &mut settings) == 0).then_some(settings)
    }
}

/// Makes the terminal give each key at once and unseen, with Ctrl-C still a signal.
/// `TCSAFLUSH` as `when` also drops what was typed before.
fn read_key_by_key(mut settings: libc::termios, when: libc::c_int) {
    settings.c_lflag &= !(libc::ICANON | libc::ECHO);
    settings.c_cc[libc::VMIN] = 1;
    settings.c_cc[libc::VTIME] = 0;
    // SAFETY: tcsetattr only reads the struct.
    unsafe {
        libc::tcsetattr(libc::STDIN_FILENO, when, &settings);
    }
}

/// Whether the terminal on stdin gives its keys to octok, and not to a shell that runs it in
/// the background.
fn in_foreground() -> bool {
    // SAFETY: both only return a process group.
    unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) == libc::getpgrp() }
}
