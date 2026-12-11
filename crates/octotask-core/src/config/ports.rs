//! The ports a name of the project's `ports` may take, as its text says.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::ops::RangeInclusive;

/// Where `any` picks: below the ephemeral ports of Linux and macOS.
const ANY: RangeInclusive<u16> = 10000..=32767;

/// The ports allowed for one name: listed ports and ranges, or any port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Allowed {
    Any,
    Listed(Vec<RangeInclusive<u16>>),
}

impl Allowed {
    /// Reads `any`, or ports and `a-b` ranges joined by `,`.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        if text.trim() == "any" {
            return Ok(Self::Any);
        }
        text.split(',')
            .map(parse_range)
            .collect::<Result<_, _>>()
            .map(Self::Listed)
    }

    /// The ports to try, in order: `previous` first when allowed, then the listed ones, or
    /// for `any` every port of its range once, from a random one.
    pub fn candidates(&self, previous: Option<u16>) -> Vec<u16> {
        let mut ports: Vec<u16> = match self {
            Self::Listed(ranges) => ranges.iter().flat_map(Clone::clone).collect(),
            Self::Any => {
                let start = random_index(ANY.len());
                ANY.skip(start).chain(ANY.take(start)).collect()
            }
        };
        if let Some(index) = previous.and_then(|port| ports.iter().position(|p| *p == port)) {
            let port = ports.remove(index);
            ports.insert(0, port);
        }
        ports
    }
}

fn parse_range(text: &str) -> Result<RangeInclusive<u16>, &'static str> {
    let (start, end) = text.split_once('-').unwrap_or((text, text));
    let (start, end) = (parse_port(start)?, parse_port(end)?);
    if end < start {
        return Err("has a range that ends before it starts");
    }
    Ok(start..=end)
}

fn parse_port(text: &str) -> Result<u16, &'static str> {
    const REASON: &str = "must be `any`, or ports from 1 to 65535 and `a-b` ranges joined by `,`";
    match text.trim().parse::<u16>() {
        Ok(0) | Err(_) => Err(REASON),
        Ok(port) => Ok(port),
    }
}

/// A random index below `len`, from the random keys of the standard library.
fn random_index(len: usize) -> usize {
    (RandomState::new().build_hasher().finish() % len as u64) as usize
}
