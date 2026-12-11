//! The ports `octok up` chooses for the names of the project's `ports`.

use std::collections::HashSet;
use std::fs::File;

use indexmap::IndexMap;

use super::runs::{last_ports, live_runs};
use crate::adapters::listening_ports;
use crate::utils::lock_exclusive;
use crate::{Allowed, Error, Home, Location, Project, Result};

/// The ports chosen, and the lock that keeps another `octok up` from choosing them until the
/// run folder says they are taken.
pub(crate) struct ChosenPorts {
    pub(crate) ports: IndexMap<String, u16>,
    pub(crate) _lock: File,
}

/// Chooses a port for each name the repos read, `readers` being each repo with where it lives.
/// A live run of the same workspace shares its ports. Any other port must be free on the
/// machine of every repo that reads it, and not taken by a live run; the one of the last run
/// of the workspace comes first.
pub(crate) fn choose_ports(
    home: &Home,
    project: &Project,
    workspace: &str,
    readers: &[(&str, &Location)],
) -> Result<ChosenPorts> {
    let lock = lock_exclusive(&home.ports_lock_file())?;
    let needed = machines_by_port(project, workspace, readers);
    let live = live_runs(home)?;
    let mut taken: HashSet<u16> = live
        .iter()
        .flat_map(|run| run.summary.ports.values().copied())
        .collect();
    let shared: IndexMap<&str, u16> = live
        .iter()
        .filter(|run| run.summary.project == project.name && run.summary.workspace == workspace)
        .flat_map(|run| {
            run.summary
                .ports
                .iter()
                .map(|(name, port)| (name.as_str(), *port))
        })
        .collect();
    let previous = last_ports(home, &project.name, workspace)?;
    let mut listening: Vec<(&Location, HashSet<u16>)> = Vec::new();
    let mut ports = IndexMap::new();
    for (name, machines) in needed {
        if let Some(port) = shared.get(name) {
            ports.insert(name.to_string(), *port);
            continue;
        }
        for machine in &machines {
            if !listening.iter().any(|(known, _)| known == machine) {
                listening.push((machine, listening_ports(machine)?));
            }
        }
        let is_free = |port: &u16| {
            !taken.contains(port)
                && listening
                    .iter()
                    .all(|(machine, busy)| !machines.contains(machine) || !busy.contains(port))
        };
        let allowed = &project.ports[name];
        let candidates = Allowed::parse(allowed)
            .expect("validated with the project")
            .candidates(previous.get(name).copied());
        let port = candidates
            .into_iter()
            .find(is_free)
            .ok_or_else(|| no_free_port(name, allowed, &machines))?;
        taken.insert(port);
        ports.insert(name.to_string(), port);
    }
    Ok(ChosenPorts { ports, _lock: lock })
}

/// Each declared port the repos read, with the machines of the repos that read it.
fn machines_by_port<'a>(
    project: &'a Project,
    workspace: &str,
    readers: &[(&'a str, &'a Location)],
) -> IndexMap<&'a str, Vec<&'a Location>> {
    let mut needed: IndexMap<&str, Vec<&Location>> = IndexMap::new();
    for (key, location) in readers {
        for name in project.ports_read_by(key, workspace) {
            if !project.ports.contains_key(name) {
                continue;
            }
            let machines = needed.entry(name).or_default();
            if !machines.contains(location) {
                machines.push(location);
            }
        }
    }
    needed
}

fn no_free_port(name: &str, allowed: &str, machines: &[&Location]) -> Error {
    Error::NoFreePort {
        name: name.to_string(),
        allowed: allowed.to_string(),
        machines: machines.iter().map(ToString::to_string).collect(),
    }
}
