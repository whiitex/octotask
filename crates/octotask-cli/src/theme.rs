//! The octok look for cliclack prompts: no frame, one line per answered question.

use std::fmt::Display;
use std::sync::Mutex;

use cliclack::{StringCursor, Theme, ThemeState};
use console::{Emoji, Style, StyledObject, Term};

const ACTIVE: Emoji = Emoji("?", "?");
const DONE: Emoji = Emoji("✔", "v");
const FAILED: Emoji = Emoji("✖", "x");
const WARNING: Emoji = Emoji("▲", "!");
const INFO: Emoji = Emoji("•", "*");
const POINTER: Emoji = Emoji("❯", ">");
const CHECKED: Emoji = Emoji("◼", "[x]");
const UNCHECKED: Emoji = Emoji("◻", "[ ]");
const SEPARATOR: Emoji = Emoji("·", "-");
const CARET: Emoji = Emoji("▏", "|");
const SPINNER: Emoji = Emoji("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏✔", "-\\|/v");
const UP_DOWN: Emoji = Emoji("↑↓", "up/down");
const MORE_ABOVE_AND_BELOW: Emoji = Emoji("↑↓ more", "more above and below");
const MORE_ABOVE: Emoji = Emoji("↑ more", "more above");
const MORE_BELOW: Emoji = Emoji("↓ more", "more below");

/// The fewest columns a wrapped message keeps, however narrow the terminal.
const MIN_TEXT_WIDTH: usize = 20;

/// How deep the rows after the first of a line are, under the text after its symbol.
const INDENT: usize = 2;

/// Glues the words around the separator of an answer while its line is wrapped.
const NO_BREAK: char = '\u{a0}';

/// The three dots that end a label which opens another question.
pub(crate) const ELLIPSIS: Emoji = Emoji("…", "...");

/// The kind of the next prompt, which decides its key hint.
#[derive(Clone, Copy)]
pub(crate) enum Prompt {
    Input,
    Select,
    MultiSelect,
    Confirm,
}

/// Sets the octok theme for the next prompt; lists must use `filter_mode()` and `max_rows(7)`.
pub(crate) fn use_for(prompt: Prompt) {
    set_theme(prompt, "");
}

/// Sets the octok theme for a text prompt whose blank answer stands for `default`.
pub(crate) fn use_for_text(default: &str) {
    set_theme(Prompt::Input, default);
}

/// The red `▲ <message>` line under a question, wrapped with its other rows under its text.
pub(crate) fn warning_line(message: impl Display) -> String {
    let text = wrapped(&message.to_string(), 4);
    format!("  {}\n", style(format!("{WARNING} {text}")).red())
}

/// The green `✔ <message>` line of a finished spinner.
pub(crate) fn done_line(message: impl Display) -> String {
    let message = wrapped(&message.to_string(), INDENT);
    format!("{} {message}", style(DONE).green())
}

/// The red `✖ <message>` line of a failed spinner.
pub(crate) fn failed_line(message: impl Display) -> String {
    let message = wrapped(&message.to_string(), INDENT);
    style(format!("{FAILED} {message}")).red().to_string()
}

/// The `✖ <message> · cancelled` line of a question or spinner ended by Ctrl-C, all red.
pub(crate) fn cancelled_line(message: impl Display) -> String {
    let line = with_outcome(&message.to_string(), SEPARATOR, "cancelled");
    style(format!("{FAILED} {line}")).red().to_string()
}

/// The `✔ <question> · <answer>` line of an answered question, wrapped between words.
pub(crate) fn answer_line(question: &str, answer: &str) -> String {
    let question = question.lines().collect::<Vec<_>>().join(" ");
    let answer = style(answer_text(answer)).cyan();
    let line = with_outcome(&question, dim(SEPARATOR), answer);
    format!("{} {line}", style(DONE).green())
}

/// The `• <message>` line that says what an answer leads to, wrapped under its text.
pub(crate) fn info_line(message: impl Display) -> String {
    format!(
        "{} {}\n",
        style(INFO).cyan(),
        wrapped(&message.to_string(), 2)
    )
}

/// How many columns the terminal of the prompts has.
pub(crate) fn terminal_columns() -> usize {
    usize::from(Term::stderr().size().1)
}

fn set_theme(prompt: Prompt, blank_answer: &str) {
    cliclack::set_theme(OctokTheme {
        prompt,
        blank_answer: blank_answer.to_string(),
        question: Mutex::default(),
    });
}

struct OctokTheme {
    prompt: Prompt,
    /// What a text answer of only blanks is shown as.
    blank_answer: String,
    /// The question being drawn, which the answer line repeats.
    question: Mutex<String>,
}

impl Theme for OctokTheme {
    fn bar_color(&self, state: &ThemeState) -> Style {
        match state {
            ThemeState::Active => Style::new().for_stderr().cyan(),
            ThemeState::Submit => Style::new().for_stderr().green(),
            ThemeState::Cancel | ThemeState::Error(_) => Style::new().for_stderr().red(),
        }
    }

    fn state_symbol(&self, state: &ThemeState) -> String {
        let symbol = match state {
            ThemeState::Active | ThemeState::Error(_) => ACTIVE,
            ThemeState::Submit => DONE,
            ThemeState::Cancel => FAILED,
        };
        self.bar_color(state).apply_to(symbol).to_string()
    }

    fn cursor_with_style(&self, cursor: &StringCursor, new_style: &Style) -> String {
        let (left, at, right) = cursor.split();
        let caret = if console::colors_enabled_stderr() {
            style(at).reverse().to_string()
        } else {
            format!("{CARET}{}", at.trim_end())
        };
        let new_style = new_style.clone().for_stderr();
        format!(
            "{}{caret}{}",
            new_style.apply_to(left),
            new_style.apply_to(right)
        )
    }

    fn format_header(&self, state: &ThemeState, prompt: &str) -> String {
        let prompt = prompt.lines().collect::<Vec<_>>().join(" ");
        *self.question.lock().unwrap() = prompt.clone();
        match state {
            ThemeState::Active | ThemeState::Error(_) => {
                let question = wrapped_leaving(&prompt, self.room_after_question());
                format!("{} {} ", self.state_symbol(state), style(question).bold())
            }
            // The answer draws the whole line, so it wraps as one.
            ThemeState::Submit => String::new(),
            // The footer ends the line, so the whole line is one red span.
            ThemeState::Cancel => cancelled_line(prompt),
        }
    }

    fn format_footer_with_message(&self, state: &ThemeState, message: &str) -> String {
        match state {
            ThemeState::Active => match self.keys() {
                Some(keys) => key_hint(&keys, message),
                None => String::new(),
            },
            ThemeState::Error(error) => warning_line(error),
            // A list shows only the items in sight, so its caller draws the answer.
            ThemeState::Submit if matches!(self.prompt, Prompt::MultiSelect) => String::new(),
            ThemeState::Submit | ThemeState::Cancel => "\n".into(),
        }
    }

    fn format_scroll_indicator(
        &self,
        _state: &ThemeState,
        has_above: bool,
        has_below: bool,
    ) -> String {
        match (has_above, has_below) {
            (true, true) => MORE_ABOVE_AND_BELOW.to_string(),
            (true, false) => MORE_ABOVE.to_string(),
            (false, true) => MORE_BELOW.to_string(),
            (false, false) => String::new(),
        }
    }

    fn format_input(&self, state: &ThemeState, cursor: &StringCursor) -> String {
        match state {
            ThemeState::Active | ThemeState::Error(_) => {
                format!("{}\n", self.cursor_with_style(cursor, &Style::new()))
            }
            ThemeState::Submit => {
                let typed = cursor.to_string();
                let answer = match typed.trim() {
                    "" => self.blank_answer.as_str(),
                    answer => answer,
                };
                self.answer(answer)
            }
            ThemeState::Cancel => String::new(),
        }
    }

    fn format_placeholder(&self, state: &ThemeState, cursor: &StringCursor) -> String {
        match state {
            ThemeState::Active | ThemeState::Error(_) => {
                let caret = self.cursor_with_style(&StringCursor::default(), &Style::new());
                if cursor.is_empty() {
                    format!("{caret}\n")
                } else {
                    format!("{} {caret}\n", dim(format!("({cursor})")))
                }
            }
            ThemeState::Submit => self.answer(&cursor.to_string()),
            ThemeState::Cancel => String::new(),
        }
    }

    fn format_select_item(
        &self,
        state: &ThemeState,
        selected: bool,
        label: &str,
        hint: &str,
    ) -> String {
        match state {
            ThemeState::Active | ThemeState::Error(_) => {
                let (pointer, label) = pointed(selected, label);
                format!("{pointer} {label}{}\n", hint_text(hint))
            }
            ThemeState::Submit if selected => self.answer(label),
            _ => String::new(),
        }
    }

    fn format_multiselect_item(
        &self,
        state: &ThemeState,
        selected: bool,
        active: bool,
        label: &str,
        hint: &str,
    ) -> String {
        match state {
            ThemeState::Active | ThemeState::Error(_) => {
                let checkbox = if selected {
                    style(CHECKED).green()
                } else {
                    style(UNCHECKED).dim()
                };
                let (pointer, label) = pointed(active, label);
                format!("{pointer} {checkbox} {label}{}\n", hint_text(hint))
            }
            _ => String::new(),
        }
    }

    fn format_confirm(&self, state: &ThemeState, confirm: bool) -> String {
        let answer = if confirm { "Yes" } else { "No" };
        match state {
            ThemeState::Active | ThemeState::Error(_) => {
                format!("{} {}\n", dim("(y/n) ›"), style(answer).cyan())
            }
            ThemeState::Submit => self.answer(answer),
            ThemeState::Cancel => String::new(),
        }
    }

    fn format_progress_start(&self, template: &str, _grouped: bool, _last: bool) -> String {
        format!("{{spinner:.cyan}} {template}")
    }

    fn format_progress_message(&self, text: &str) -> String {
        text.to_string()
    }

    fn format_progress_with_state(
        &self,
        message: &str,
        _grouped: bool,
        _last: bool,
        state: &ThemeState,
    ) -> String {
        match state {
            ThemeState::Active => message.to_string(),
            ThemeState::Submit => done_line(message),
            ThemeState::Cancel | ThemeState::Error(_) => failed_line(message),
        }
    }

    fn spinner_chars(&self) -> String {
        SPINNER.to_string()
    }
}

impl OctokTheme {
    /// The keys of a list, each with what it does.
    fn keys(&self) -> Option<Vec<String>> {
        let move_key = format!("{UP_DOWN} move");
        let keys = match self.prompt {
            Prompt::Select => vec![&move_key, "type to filter", "enter select"],
            Prompt::MultiSelect => {
                vec![&move_key, "space toggle", "type to filter", "enter confirm"]
            }
            Prompt::Input | Prompt::Confirm => return None,
        };
        Some(keys.into_iter().map(str::to_string).collect())
    }

    /// How many columns the active question needs after its text, on the same row.
    fn room_after_question(&self) -> usize {
        match self.prompt {
            Prompt::Confirm => console::measure_text_width(" (y/n) › Yes"),
            Prompt::Input if !self.blank_answer.is_empty() => {
                console::measure_text_width(&format!(" ({}) {CARET}", self.blank_answer))
            }
            Prompt::Input | Prompt::Select | Prompt::MultiSelect => 2,
        }
    }

    /// The answer line of the question being drawn.
    fn answer(&self, answer: &str) -> String {
        answer_line(&self.question.lock().unwrap(), answer)
    }
}

/// `<text> · <outcome>` wrapped under its text, the separator kept with the words around it.
fn with_outcome(text: &str, separator: impl Display, outcome: impl Display) -> String {
    let glued = format!("{text}{NO_BREAK}{separator}{NO_BREAK}{outcome}");
    wrapped(&glued, INDENT).replace(NO_BREAK, " ")
}

/// The dim line of the `keys` that work while octok runs.
pub(crate) fn keys_line(keys: &[&str]) -> String {
    let keys: Vec<String> = keys.iter().map(ToString::to_string).collect();
    key_hint(&keys, "")
}

/// The dim key hint, then the scroll `message`, on rows that break only between keys.
fn key_hint(keys: &[String], message: &str) -> String {
    let width = text_width(INDENT);
    let between_keys = format!(" {SEPARATOR} ");
    let pieces = keys.iter().enumerate().map(|(index, key)| {
        let separator = if index == 0 {
            ""
        } else {
            between_keys.as_str()
        };
        (separator, key.as_str())
    });
    let message = (!message.is_empty()).then_some(("  ", message));
    let mut rows: Vec<String> = Vec::new();
    for (separator, piece) in pieces.chain(message) {
        match rows.last_mut() {
            Some(row) if fits(row, separator, piece, width) => {
                row.push_str(separator);
                row.push_str(piece);
            }
            _ => rows.push(piece.to_string()),
        }
    }
    rows.iter()
        .map(|row| format!("{}{}\n", " ".repeat(INDENT), dim(row)))
        .collect()
}

fn fits(row: &str, separator: &str, piece: &str, width: usize) -> bool {
    let added = console::measure_text_width(separator) + console::measure_text_width(piece);
    console::measure_text_width(row) + added <= width
}

/// An answer as its line shows it: one space between words, without the alignment of a list.
fn answer_text(answer: &str) -> String {
    answer.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `message` wrapped at its spaces to the terminal, each row after the first `indent` deep.
fn wrapped(message: &str, indent: usize) -> String {
    wrapped_rows(message, indent).join(&format!("\n{}", " ".repeat(indent)))
}

/// A question wrapped like [`wrapped`], its last word moved down when `room` does not follow it.
fn wrapped_leaving(question: &str, room: usize) -> String {
    let mut rows = wrapped_rows(question, INDENT);
    if let Some(last) = rows.last_mut()
        && console::measure_text_width(last) + room > text_width(INDENT)
        && let Some((head, word)) = last.rsplit_once(' ')
    {
        let word = word.to_string();
        *last = head.to_string();
        rows.push(word);
    }
    rows.join(&format!("\n{}", " ".repeat(INDENT)))
}

fn wrapped_rows(message: &str, indent: usize) -> Vec<String> {
    // First fit keeps the rows of a question the same while its last row changes.
    let options = textwrap::Options::new(text_width(indent))
        .word_separator(textwrap::WordSeparator::AsciiSpace)
        .wrap_algorithm(textwrap::WrapAlgorithm::FirstFit);
    let rows = textwrap::wrap(message, options);
    rows.into_iter().map(|row| row.into_owned()).collect()
}

/// How many columns a wrapped text has, after `indent` columns.
fn text_width(indent: usize) -> usize {
    terminal_columns()
        .saturating_sub(indent)
        .max(MIN_TEXT_WIDTH)
}

/// The pointer and the label of a list item, both in cyan when it is the active one.
fn pointed(active: bool, label: &str) -> (String, String) {
    if active {
        (
            style(POINTER).cyan().to_string(),
            style(label).cyan().to_string(),
        )
    } else {
        (" ".to_string(), label.to_string())
    }
}

fn hint_text(hint: &str) -> String {
    if hint.is_empty() {
        String::new()
    } else {
        format!(" {}", dim(format!("({hint})")))
    }
}

fn dim(text: impl Display) -> String {
    style(text).dim().to_string()
}

/// Prompts are written to stderr, so its terminal decides whether they get colours.
fn style<D>(value: D) -> StyledObject<D> {
    console::style(value).for_stderr()
}
