//! The prompts `octok` shows at a terminal, in the octok theme, with the errors of the core.

use std::io;
use std::mem;
use std::path::PathBuf;
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, Ordering};

use cliclack::ProgressBar;
use console::Term;
use octotask_core::{Error, Result};

use crate::theme::{
    Prompt, answer_line, cancelled_line, done_line, failed_line, info_line, terminal_columns,
    use_for, use_for_text, warning_line,
};

/// How many items of a list are shown at once; the others scroll.
const LIST_ROWS: usize = 7;

/// What a prompt that cannot reach the terminal names in its error.
const TERMINAL: &str = "/dev/tty";

/// The exit code of a command stopped by Ctrl-C, as a shell reports a SIGINT.
const INTERRUPTED: libc::c_int = 130;

/// The terminal settings from before the first prompt, put back when a SIGINT ends octok.
static TERMINAL_SETTINGS: OnceLock<libc::termios> = OnceLock::new();

/// What a SIGINT writes over the running spinner, if any. Never freed: a handler may be reading it.
static SPINNER_CANCEL_LINE: AtomicPtr<Vec<u8>> = AtomicPtr::new(ptr::null_mut());

/// One entry of a list: the `value` it gives, its `label` and a dim `hint` after it.
pub(crate) struct Item<T> {
    pub(crate) value: T,
    pub(crate) label: String,
    pub(crate) hint: String,
}

impl<T> Item<T> {
    pub(crate) fn new(value: T, label: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            value,
            label: label.into(),
            hint: hint.into(),
        }
    }
}

/// Asks for a text that `validate` accepts, showing why it refuses the others under the field.
/// An empty or blank answer is `default`.
pub(crate) fn text(
    question: &str,
    default: &str,
    validate: impl Fn(&str) -> Result<()> + 'static,
) -> Result<String> {
    use_for_text(default);
    let owned_default = default.to_string();
    let _interrupt = InterruptGuard::install();
    let typed: String = cliclack::input(question)
        .placeholder(default)
        .required(false)
        .validate(move |typed: &String| {
            validate(&answer_or(typed, &owned_default)).map_err(|error| error.to_string())
        })
        .interact()
        .map_err(prompt_error)?;
    Ok(answer_or(&typed, default))
}

/// Asks for one of `items`, starting on the one of `initial`.
pub(crate) fn choose<T: Clone + Eq>(question: &str, items: &[Item<T>], initial: &T) -> Result<T> {
    use_for(Prompt::Select);
    let mut select = cliclack::select(question)
        .filter_mode()
        .max_rows(LIST_ROWS)
        .initial_value(initial.clone());
    for item in items {
        select = select.item(item.value.clone(), &item.label, &item.hint);
    }
    let _interrupt = InterruptGuard::install();
    select.interact().map_err(prompt_error)
}

/// Asks for any of `items`, none at first: an empty choice is an answer too.
pub(crate) fn choose_many<T: Clone + Eq>(question: &str, items: &[Item<T>]) -> Result<Vec<T>> {
    use_for(Prompt::MultiSelect);
    let mut select = cliclack::multiselect(question)
        .filter_mode()
        .max_rows(LIST_ROWS)
        .required(false);
    for item in items {
        select = select.item(item.value.clone(), &item.label, &item.hint);
    }
    let _interrupt = InterruptGuard::install();
    let chosen = select.interact().map_err(prompt_error)?;
    let labels: Vec<&str> = items
        .iter()
        .filter(|item| chosen.contains(&item.value))
        .map(|item| item.label.as_str())
        .collect();
    let answer = if labels.is_empty() {
        "none".to_string()
    } else {
        labels.join(", ")
    };
    eprintln!("{}", answer_line(question, &answer));
    Ok(chosen)
}

/// Asks a yes/no question, No unless the answer is yes.
pub(crate) fn confirm(question: &str) -> Result<bool> {
    use_for(Prompt::Confirm);
    let _interrupt = InterruptGuard::install();
    cliclack::confirm(question)
        .initial_value(false)
        .interact()
        .map_err(prompt_error)
}

/// A spinner that turns while octok works, and ends as one line that says how it went.
/// Ctrl-C ends octok with a red `✖ <message> · cancelled` line in its place.
pub(crate) struct Spinner {
    bar: ProgressBar,
    /// The terminal settings to put back, with the echo of control keys as `^C`.
    echoing: Option<libc::termios>,
    _interrupt: InterruptGuard,
}

impl Spinner {
    pub(crate) fn start(message: &str) -> Self {
        use_for(Prompt::Input);
        let interrupt = InterruptGuard::install();
        let cancel_line = format!(
            "{}{}\n",
            erase_spinner_line(message),
            cancelled_line(message)
        );
        let cancel_line = Box::into_raw(Box::new(cancel_line.into_bytes()));
        SPINNER_CANCEL_LINE.store(cancel_line, Ordering::Release);
        let echoing = hide_control_keys();
        let bar = cliclack::spinner();
        bar.start(message);
        Self {
            bar,
            echoing,
            _interrupt: interrupt,
        }
    }

    pub(crate) fn done(self, message: &str) {
        forget_cancel_line();
        self.bar.clear();
        eprintln!("{}", done_line(message));
    }

    pub(crate) fn failed(self, message: &str) {
        forget_cancel_line();
        self.bar.clear();
        eprintln!("{}", failed_line(message));
    }

    /// Ends without a line, for an outcome another message tells.
    pub(crate) fn clear(self) {
        forget_cancel_line();
        self.bar.clear();
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        forget_cancel_line();
        if let Some(settings) = &self.echoing {
            // SAFETY: puts back settings that tcgetattr filled.
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, settings);
            }
        }
    }
}

/// Says in red why a choice already made cannot be used.
pub(crate) fn refused(error: &Error) {
    eprint!("{}", warning_line(error));
}

/// Erases the last answer line `✔ <question> · <answer>`, on every row it wraps to.
pub(crate) fn forget_answer(question: &str, answer: &str) -> Result<()> {
    let rows = answer_line(question, answer).lines().count();
    Term::stderr().clear_last_lines(rows).map_err(prompt_error)
}

/// Says what an answer leads to.
pub(crate) fn info(message: &str) {
    eprint!("{}", info_line(message));
}

/// Ctrl-C or Esc is a cancelled question; any other error comes from the terminal.
fn prompt_error(error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::Interrupted {
        Error::Cancelled
    } else {
        Error::Io {
            path: PathBuf::from(TERMINAL),
            source: error,
        }
    }
}

/// The trimmed answer, or `default` when nothing but blanks was typed.
fn answer_or(typed: &str, default: &str) -> String {
    match typed.trim() {
        "" => default.to_string(),
        answer => answer.to_string(),
    }
}

/// While it lives, a SIGINT puts the terminal back as it was, shows the cursor and ends
/// octok with exit 130. A prompt reads Ctrl-C as a key, but only while it reads one.
struct InterruptGuard {
    previous: libc::sigaction,
}

impl InterruptGuard {
    fn install() -> Self {
        save_terminal_settings();
        // SAFETY: both structs are plain data that sigaction fills or reads, and the handler
        // only calls async-signal-safe functions.
        unsafe {
            let mut action: libc::sigaction = mem::zeroed();
            action.sa_sigaction = end_on_interrupt as extern "C" fn(libc::c_int) as usize;
            libc::sigemptyset(&mut action.sa_mask);
            let mut previous: libc::sigaction = mem::zeroed();
            libc::sigaction(libc::SIGINT, &action, &mut previous);
            Self { previous }
        }
    }
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        // SAFETY: puts back the action that `install` replaced.
        unsafe {
            libc::sigaction(libc::SIGINT, &self.previous, ptr::null_mut());
        }
    }
}

/// Erases every row the spinner line of `message` wraps to, ending on the first one.
fn erase_spinner_line(message: &str) -> String {
    // The spinner frame and the space after it come before the message.
    let width = console::measure_text_width(message) + 2;
    let rows = width.div_ceil(terminal_columns().max(1)).max(1);
    format!("\r\x1b[2K{}", "\x1b[1A\x1b[2K".repeat(rows - 1))
}

/// Tells a SIGINT that no spinner line is left to replace, before the spinner clears it.
fn forget_cancel_line() {
    SPINNER_CANCEL_LINE.store(ptr::null_mut(), Ordering::Release);
}

/// Stops the terminal from echoing Ctrl-C as `^C` over the spinner, and returns the settings
/// to put back.
fn hide_control_keys() -> Option<libc::termios> {
    // SAFETY: tcgetattr only fills the struct, and tcsetattr reads a copy of it.
    unsafe {
        let mut settings: libc::termios = mem::zeroed();
        if libc::tcgetattr(libc::STDIN_FILENO, &mut settings) != 0 {
            return None;
        }
        let mut quiet = settings;
        quiet.c_lflag &= !libc::ECHOCTL;
        libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &quiet);
        Some(settings)
    }
}

fn save_terminal_settings() {
    if TERMINAL_SETTINGS.get().is_some() {
        return;
    }
    // SAFETY: tcgetattr only fills the struct, and fails without touching it.
    unsafe {
        let mut settings: libc::termios = mem::zeroed();
        if libc::tcgetattr(libc::STDIN_FILENO, &mut settings) == 0 {
            let _ = TERMINAL_SETTINGS.set(settings);
        }
    }
}

extern "C" fn end_on_interrupt(_signal: libc::c_int) {
    const SHOW_CURSOR: &[u8] = b"\x1b[?25h";
    // SAFETY: tcsetattr, write and _exit are async-signal-safe, the settings were saved
    // before the handler was installed, and a cancel line is never freed.
    unsafe {
        if let Some(settings) = TERMINAL_SETTINGS.get() {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, settings);
        }
        if let Some(line) = SPINNER_CANCEL_LINE.load(Ordering::Acquire).as_ref() {
            libc::write(libc::STDERR_FILENO, line.as_ptr().cast(), line.len());
        }
        libc::write(
            libc::STDERR_FILENO,
            SHOW_CURSOR.as_ptr().cast(),
            SHOW_CURSOR.len(),
        );
        libc::_exit(INTERRUPTED);
    }
}
