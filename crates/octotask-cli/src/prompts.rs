//! The questions `octok` asks at a terminal for what the flags leave out.
//! An empty answer keeps the default.

use octotask_core::{
    Error, Location, OriginBranches, Placement, Project, PullRequest, Result, Ssh,
    resolve_location, ssh_config_hosts, validate_branch,
};

use crate::theme;
use crate::utils::{LOCAL, repo_label};
use crate::widgets::{Item, choose, choose_many, forget_answer, info, refused, text};

/// Base branch of a new project when nothing else is chosen.
pub(crate) const DEFAULT_BASE: &str = "staging";

/// How much of the title of a pull request is listed, at most.
const LISTED_TITLE_LENGTH: usize = 72;

/// How much of the title of a pull request is listed, at least, even if its row then wraps.
const MIN_TITLE_LENGTH: usize = 20;

const ELLIPSIS: &str = "...";

/// Names teams give to the branch that collects the work before a release, the most common first.
const STAGING_NAMES: [&str; 10] = [
    "staging",
    "stage",
    "stg",
    "develop",
    "development",
    "dev",
    "next",
    "integration",
    "preprod",
    "pre-prod",
];

/// What `octok repo add` registers besides the url. `None` is a flag that was not passed.
pub(crate) struct RepoSettings {
    pub(crate) key: Option<String>,
    pub(crate) alias: Option<String>,
    pub(crate) base: Option<String>,
    pub(crate) location: Option<Location>,
}

/// Asks for the alias and the location of a new repo when the flags left them out, and
/// returns its key. The name is never asked: it is the one the url gives, or `--name`. Flags
/// that cannot be used fail before any question. The base branch is asked later, by
/// [`ask_repo_base`].
pub(crate) fn ask_repo_settings(
    project: &Project,
    url: &str,
    settings: &mut RepoSettings,
) -> Result<String> {
    let mut draft = project.clone();
    let key = draft.add_repo(url, settings.key.as_deref(), settings.base.as_deref())?;
    match &settings.alias {
        Some(alias) => draft.set_alias(&key, alias)?,
        None => settings.alias = ask_alias(draft, &key)?,
    }
    if settings.location.is_none() {
        let default = project_location(project);
        settings.location = ask_location("Location", default, "project default")?;
    }
    Ok(key)
}

/// Asks for the base branch of a new repo once it is cloned, among the branches of its
/// remote. `None` keeps the base of the project.
pub(crate) fn ask_repo_base(
    project: &Project,
    branches: &OriginBranches,
) -> Result<Option<String>> {
    match choose(
        "Base branch",
        &branch_items(project, branches),
        &Base::Project,
    )? {
        Base::Project => Ok(None),
        Base::Branch(branch) => Ok(Some(branch)),
        Base::Another => {
            forget_answer("Base branch", &another("branch"))?;
            text("Branch", "", refuse_invalid_branch(&project.name)).map(Some)
        }
    }
}

/// Asks for the base branch of a new project.
pub(crate) fn ask_project_base(name: &str) -> Result<String> {
    text("Base branch", DEFAULT_BASE, refuse_invalid_branch(name))
}

/// Asks where repos live, among this machine and the ones of `~/.ssh/config`: `None` keeps
/// `default`. A machine is tried at once, and asked again when it cannot be reached.
pub(crate) fn ask_location(
    question: &str,
    default: &Location,
    hint: &str,
) -> Result<Option<Location>> {
    let items = location_items(default, hint);
    loop {
        let (machine, asked) = match choose(question, &items, &Place::Default)? {
            Place::Default => return Ok(None),
            Place::Machine(machine) => (machine, question),
            Place::Another => {
                forget_answer(question, &another("machine"))?;
                (text("Machine", "", refuse_no_host)?, "Machine")
            }
        };
        match reach(&machine) {
            Ok(location) => return Ok(Some(location)),
            Err(error) => {
                forget_answer(asked, &machine)?;
                refused(&error);
            }
        }
    }
}

/// Asks which repos of the new `workspace` to move, then where each one goes.
pub(crate) fn ask_placement(project: &Project, workspace: &str) -> Result<Placement> {
    let items: Vec<Item<String>> = project
        .repos
        .iter()
        .map(|(key, repo)| {
            let location = project.effective_location(key, Some(workspace));
            Item::new(
                key.clone(),
                repo_label(key, repo.alias.as_deref()),
                location.to_string(),
            )
        })
        .collect();
    let moved = choose_many("Repos to move", &items)?;
    let mut placement = Placement::default();
    for item in items.iter().filter(|item| moved.contains(&item.value)) {
        let current = project.effective_location(&item.value, Some(workspace));
        let question = format!("Location of {}", item.label);
        if let Some(location) = ask_location(&question, current, "current")? {
            placement.repos.insert(item.value.clone(), location);
        }
    }
    Ok(placement)
}

/// Asks for a pull request (`#<n>`) or branch of `repo` that `accept` takes; `None` keeps `base`.
pub(crate) fn ask_what_to_review<T>(
    repo: &str,
    base: &str,
    open: Option<&[PullRequest]>,
    mut accept: impl FnMut(&str) -> Result<T>,
) -> Result<Option<T>> {
    let question = format!("Pull request of {repo}");
    let items = pull_request_items(base, open.unwrap_or_default());
    loop {
        let chosen = choose(&question, &items, &Review::Base)?;
        let (pick, answered, answer) = match chosen {
            Review::Base => return Ok(None),
            Review::PullRequest(number) => {
                let item = items.iter().find(|item| item.value == chosen);
                let label = item.map_or_else(String::new, |item| item.label.clone());
                (format!("#{number}"), question.clone(), label)
            }
            Review::Another => {
                forget_answer(&question, &another("branch"))?;
                let field = format!("Branch of {repo}");
                let branch = text(&field, "", validate_branch)?;
                (branch.clone(), field, branch)
            }
        };
        match accept(&pick) {
            Ok(value) => return Ok(Some(value)),
            Err(error) => {
                forget_answer(&answered, &answer)?;
                refused(&error);
            }
        }
    }
}

/// An entry of the list of what to review.
#[derive(Clone, PartialEq, Eq)]
enum Review {
    PullRequest(u64),
    Another,
    Base,
}

/// The `open` pull requests, then a typed branch and the base, which reviews nothing.
fn pull_request_items(base: &str, open: &[PullRequest]) -> Vec<Item<Review>> {
    let number_width = open
        .iter()
        .map(|pull_request| pull_request.number.to_string().len())
        .max()
        .unwrap_or(0);
    let columns = theme::terminal_columns();
    let pull_requests = open.iter().map(|pull_request| {
        let (label, hint) = pull_request_line(pull_request, number_width, columns);
        Item::new(Review::PullRequest(pull_request.number), label, hint)
    });
    let fixed = [
        Item::new(Review::Another, another("branch"), ""),
        Item::new(Review::Base, format!("None, stay on base `{base}`"), ""),
    ];
    pull_requests.chain(fixed).collect()
}

/// The label and hint of a pull request: GitHub texts made inert, title cut to fit `columns`.
fn pull_request_line(
    pull_request: &PullRequest,
    number_width: usize,
    columns: usize,
) -> (String, String) {
    let PullRequest {
        number,
        title,
        head_branch,
        author,
        from_fork,
    } = pull_request;
    let plain = |text: &str| -> String {
        let visible = |c: char| if c.is_control() { ' ' } else { c };
        text.chars().map(visible).collect()
    };
    let mut details = vec![plain(head_branch)];
    if !author.is_empty() {
        details.push(plain(author));
    }
    if *from_fork {
        details.push("from a fork".to_string());
    }
    let hint = details.join(", ");
    let number = format!("#{number}");
    let width = number_width + 1;
    let prefix = format!("{number:width$}  ");
    // The row is `❯ <prefix><title> (<hint>)`, and its last column stays free.
    let taken = 2 + prefix.len() + console::measure_text_width(&hint) + 3 + 1;
    let room = columns.saturating_sub(taken);
    let length = room.clamp(MIN_TITLE_LENGTH, LISTED_TITLE_LENGTH);
    let title = console::truncate_str(&plain(title), length, ELLIPSIS).into_owned();
    (format!("{prefix}{title}"), hint)
}

/// The key is shown as the default alias, and answering it saves no alias:
/// the repo already answers to its key.
fn ask_alias(draft: Project, key: &str) -> Result<Option<String>> {
    let owned_key = key.to_string();
    let alias = text("Alias", key, move |answer| {
        if answer != owned_key {
            draft.clone().set_alias(&owned_key, answer)?;
        }
        Ok(())
    })?;
    Ok(Some(alias).filter(|alias| alias != key))
}

/// An entry of the list of base branches.
#[derive(Clone, PartialEq, Eq)]
enum Base {
    Project,
    Branch(String),
    Another,
}

/// The base of the project first, then the default branch of the remote, the staging ones,
/// every other branch with the most recent commits first, and a typed branch.
fn branch_items(project: &Project, branches: &OriginBranches) -> Vec<Item<Base>> {
    let on_remote = branches.newest_first.contains(&project.base);
    let project_hint = if on_remote {
        "project default"
    } else {
        "project default, not on the remote"
    };
    let default = branches
        .default
        .as_deref()
        .filter(|branch| *branch != project.base);
    let rest = || {
        let all = branches.newest_first.iter().map(String::as_str);
        all.filter(move |branch| *branch != project.base && Some(*branch) != default)
    };
    let is_staging = |branch: &str| {
        STAGING_NAMES
            .iter()
            .any(|name| branch.eq_ignore_ascii_case(name))
    };
    let staging = STAGING_NAMES
        .iter()
        .flat_map(|name| rest().filter(move |branch| branch.eq_ignore_ascii_case(name)));
    let others = rest().filter(|branch| !is_staging(branch));
    let listed = staging
        .chain(others)
        .map(|branch| Item::new(Base::Branch(branch.to_string()), branch, ""));
    std::iter::once(Item::new(Base::Project, &project.base, project_hint))
        .chain(default.map(|branch| Item::new(Base::Branch(branch.to_string()), branch, "default")))
        .chain(listed)
        .chain([Item::new(Base::Another, another("branch"), "")])
        .collect()
}

/// An entry of the list of locations.
#[derive(Clone, PartialEq, Eq)]
enum Place {
    Default,
    Machine(String),
    Another,
}

/// The default first, then this machine, the hosts of `~/.ssh/config` and a typed machine.
fn location_items(default: &Location, hint: &str) -> Vec<Item<Place>> {
    let local = (*default != Location::Local).then(|| LOCAL.to_string());
    let hosts = ssh_config_hosts()
        .into_iter()
        .filter(|host| Some(host.as_str()) != default.host());
    let machines = local
        .into_iter()
        .chain(hosts)
        .map(|machine| Item::new(Place::Machine(machine.clone()), machine, ""));
    std::iter::once(Item::new(Place::Default, default.to_string(), hint))
        .chain(machines)
        .chain([Item::new(Place::Another, another("machine"), "")])
        .collect()
}

/// The label of the entry that opens a text field for `what`, such as `Another branch…`.
fn another(what: &str) -> String {
    format!("Another {what}{}", theme::ELLIPSIS)
}

/// Refuses a branch that cannot be the base of the project `name`.
fn refuse_invalid_branch(name: &str) -> impl Fn(&str) -> Result<()> + 'static {
    let name = name.to_string();
    move |branch| Project::new(&name, branch).map(drop)
}

/// The error `resolve_location` would give an empty machine, shown before leaving the field.
fn refuse_no_host(machine: &str) -> Result<()> {
    if machine.is_empty() {
        return Err(Error::InvalidLocation {
            value: String::new(),
            reason: "the host is missing",
        });
    }
    Ok(())
}

/// Resolves `machine` into a location, and shows what ssh uses to reach it.
fn reach(machine: &str) -> Result<Location> {
    let location = resolve_location(machine)?;
    if let Some(host) = location.host() {
        info(&ssh_summary(host)?);
    }
    Ok(location)
}

fn ssh_summary(host: &str) -> Result<String> {
    let settings = Ssh::new(host)?.settings()?;
    let keys: Vec<String> = settings
        .keys
        .iter()
        .map(|key| key.display().to_string())
        .collect();
    let keys = match keys.as_slice() {
        [] => "no key file".to_string(),
        [key] => format!("key {key}"),
        keys => format!("keys {}", keys.join(", ")),
    };
    Ok(format!(
        "ssh reaches `{host}` as {}@{}, port {}, {keys}",
        settings.user, settings.hostname, settings.port
    ))
}

fn project_location(project: &Project) -> &Location {
    static THIS_MACHINE: Location = Location::Local;
    project.location.as_ref().unwrap_or(&THIS_MACHINE)
}
