//! The TCP ports something listens on, on the machine of a location.

use std::collections::HashSet;

use super::shell::run_script;
use crate::{Location, Result};

/// Linux has `/proc/net/tcp`, macOS has `netstat`.
const LISTENING: &str = "if [ -r /proc/net/tcp ]; then cat /proc/net/tcp; cat /proc/net/tcp6 2>/dev/null; true; else netstat -an; fi";

/// TCP state `LISTEN` in `/proc/net/tcp`.
const PROC_LISTEN: &str = "0A";

pub(crate) fn listening_ports(location: &Location) -> Result<HashSet<u16>> {
    let printed = run_script(location, "list the listening ports", LISTENING, &[])?;
    Ok(printed.lines().filter_map(listening_port).collect())
}

/// The local port of a listening socket, as `/proc/net/tcp` or `netstat -an` shows it.
fn listening_port(line: &str) -> Option<u16> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let local = *fields.get(3)?;
    if local == PROC_LISTEN {
        let (_, port) = fields[1].rsplit_once(':')?;
        return u16::from_str_radix(port, 16).ok();
    }
    if !line.contains("LISTEN") {
        return None;
    }
    // `0.0.0.0:9005`, `[::]:9005`, and `*.9005` or `127.0.0.1.9005` on macOS.
    local.rsplit([':', '.']).next()?.parse().ok()
}
