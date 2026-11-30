//! Copies the files that the code of a repo writes its logs to into the run folder.

use std::path::{Path, PathBuf};

use crate::adapters::{copy_files, run_script, run_script_unattended};
use crate::{Location, Result};

/// Empties `octok-logs-since` in the git directory of the checkout `$1`, out of the checkout, and prints its path.
const MARK: &str = r#"
cd "$1" || exit
marker=$(git rev-parse --absolute-git-dir)/octok-logs-since || exit
probe=$marker.tick
trap 'rm -f "$probe"' EXIT
: >"$marker" || exit
# `-newer` is strict: waiting for the clock to tick past the marker makes every later write newer.
until
    rm -f "$probe" && : >"$probe" && newer=$(find "$probe" -newer "$marker") || exit
    [ -n "$newer" ]
do :; done
printf '%s\n' "$marker"
"#;

/// Prints the files under the log paths `$3...` of the checkout `$1` newer than the marker `$2`, each ended by a NUL.
const CHANGED: &str = r#"
cd "$1" || exit
marker=$2
shift 2
status=0
for path in "$@"; do
    # The `./` keeps a path that starts with `-` from being an option; `-H` follows a path that is a link.
    [ -e "./$path" ] || continue
    find -H "./$path" -type f -newer "$marker" -print0 || status=$?
done
exit "$status"
"#;

/// The log files of one repo in one run: what changed since the run started is copied to the run folder.
pub(crate) struct LogFiles {
    location: Location,
    checkout: PathBuf,
    paths: Vec<String>,
    marker: String,
}

impl LogFiles {
    /// Marks the start of the run on the machine of the repo.
    pub(crate) fn start(location: &Location, checkout: &Path, paths: &[String]) -> Result<Self> {
        let printed = run_script(location, "mark logs", MARK, &[&checkout.to_string_lossy()])?;
        Ok(Self {
            location: location.clone(),
            checkout: checkout.to_path_buf(),
            paths: paths.to_vec(),
            marker: printed.trim_end_matches('\n').to_string(),
        })
    }

    /// Copies the files changed since the start into `to`. It never asks: it runs from a thread nobody watches.
    pub(crate) fn copy(&self, to: &Path) -> Result<()> {
        let checkout = self.checkout.to_string_lossy();
        let mut args = vec![checkout.as_ref(), self.marker.as_str()];
        args.extend(self.paths.iter().map(String::as_str));
        let (changed, listed) = run_script_unattended(&self.location, "list logs", CHANGED, &args);
        // What could be listed is copied even when a log path could not be read whole.
        let copied = copy_files(&self.location, &self.checkout, &changed, to);
        listed.and(copied)
    }
}
