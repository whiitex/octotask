use super::up::Running;
use crate::Result;
use crate::adapters::{Pane, PaneSpec, Terminal};

/// The panes that show the repos of a run, one each, by key.
pub struct Panes {
    terminal: Terminal,
    panes: Vec<(String, Pane)>,
}

/// Opens a pane per started repo, each following the terminal log of its repo from its first line.
pub fn open_panes(terminal: Terminal, running: &Running) -> Result<Panes> {
    let logs = running.terminal_logs();
    let paths: Vec<String> = logs
        .iter()
        .map(|log| log.path.display().to_string())
        .collect();
    let programs: Vec<[&str; 5]> = paths
        .iter()
        .map(|path| ["tail", "-n", "+1", "-f", path])
        .collect();
    let specs: Vec<PaneSpec> = logs
        .iter()
        .zip(&programs)
        .map(|(log, program)| PaneSpec {
            title: log.label,
            program,
        })
        .collect();
    let opened = terminal.open_panes(&specs)?;
    let panes = logs
        .iter()
        .map(|log| log.repo.to_string())
        .zip(opened)
        .collect();
    Ok(Panes { terminal, panes })
}

impl Panes {
    /// Closes every pane but the ones of the repos in `keep_open`, by key.
    pub fn close(self, keep_open: &[&str]) {
        for (repo, pane) in &self.panes {
            if !keep_open.contains(&repo.as_str()) {
                self.terminal.close(pane);
            }
        }
    }
}
