use serde::Serialize;
use serde::ser::{SerializeMap, Serializer};

use super::cache::Cache;
use super::dev::Store;
use super::workspace::{shown_branches, workspace_name, workspaces_with_repo};
use crate::config::{canonical_path, validate_branch};
use crate::{Error, Home, Location, OriginBranches, Project, Registry, Result};

/// What a command that goes through the repos one by one did for one of them.
/// A failing repo does not stop the others, so each one has its own result.
#[derive(Debug)]
pub struct RepoResult<T> {
    pub key: String,
    pub result: Result<T>,
}

/// `{"key", "outcome"}` for a repo that went well, `{"key", "error"}` for one that failed.
impl<T: Serialize> Serialize for RepoResult<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("key", &self.key)?;
        match &self.result {
            Ok(outcome) => map.serialize_entry("outcome", outcome)?,
            Err(error) => map.serialize_entry("error", error)?,
        }
        map.end()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FetchOutcome {
    /// The repo was not in the cache yet.
    Cloned,
    Fetched,
}

/// What `octok repo add` asks for. `key` defaults to the last path segment of the url,
/// `base` and `location` to the project's.
#[derive(Debug, Clone, Copy, Default)]
pub struct NewRepo<'a> {
    pub url: &'a str,
    pub key: Option<&'a str>,
    pub base: Option<&'a str>,
    pub alias: Option<&'a str>,
    pub location: Option<&'a Location>,
}

/// Registers a repo in the project and clones it into the cache.
/// Nothing is registered when the clone fails. Returns the key the repo was registered under.
///
/// Both questions come after the clone, when the remote is known:
/// - `allow_missing_base` is asked, with the repo key and the branch, whether to go on
///   when the base branch is not on the remote;
/// - `choose_base` is asked, with the repo key and the branches of the remote, which base
///   to use when `repo.base` leaves it open. `None` keeps the base of the project.
pub fn register_repo(
    registry: &Registry,
    project_name: &str,
    repo: &NewRepo,
    allow_missing_base: impl FnOnce(&str, &str) -> Result<bool>,
    choose_base: impl FnOnce(&str, &OriginBranches) -> Result<Option<String>>,
) -> Result<String> {
    // On a throwaway copy: validates the input and resolves the key before the slow clone.
    let mut draft = registry.load_project(project_name)?;
    let key = add_to_project(&mut draft, repo)?;
    let cache = Cache::of_repo(registry.home(), &draft, &key);
    let discard = |created: bool| {
        if created {
            let _ = cache.remove();
        }
    };
    let created = cache
        .fetch(repo.url.trim())
        .inspect_err(|_| discard(matches!(cache.exists(), Ok(false))))?;
    let register = || {
        let chosen_base = match repo.base {
            Some(_) => None,
            None => choose_base(&key, &cache.git().origin_branches()?)?,
        };
        draft.set_repo_base(&key, chosen_base.as_deref().or(repo.base))?;
        let base = draft.effective_base(&draft.repos[&key]);
        if !cache.git().origin_branch_exists(base)? && !allow_missing_base(&key, base)? {
            return Err(Error::BaseNotFound {
                repo: key.clone(),
                base: base.to_string(),
            });
        }
        let resolved = NewRepo {
            key: Some(&key),
            base: draft.repos[&key].base.as_deref(),
            ..*repo
        };
        registry.update_project(project_name, |project| add_to_project(project, &resolved))
    };
    register().inspect_err(|_| discard(created))
}

/// What `octok repo set` changes. A field left to `None` is not touched.
#[derive(Debug, Clone, Copy, Default)]
pub struct RepoChanges<'a> {
    /// `Some(None)` removes the alias.
    pub alias: Option<Option<&'a str>>,
    /// `Some(None)` goes back to the project's base.
    pub base: Option<Option<&'a str>>,
    pub url: Option<&'a str>,
    /// `Some(None)` goes back to the project's location.
    pub location: Option<Option<&'a Location>>,
    /// `Some(None)` removes the setup command, with its inputs and its check.
    pub setup: Option<Option<&'a str>>,
    /// Replaces the paths whose content decides whether setup is due: `Some(None)` removes them.
    pub setup_inputs: Option<Option<&'a [&'a str]>>,
    /// `Some(None)` removes the setup check.
    pub setup_check: Option<Option<&'a str>>,
    /// `Some(None)` removes the build command, with its inputs and its check.
    pub build: Option<Option<&'a str>>,
    /// Replaces the paths whose content decides whether build is due: `Some(None)` removes them.
    pub build_inputs: Option<Option<&'a [&'a str]>>,
    /// `Some(None)` removes the build check.
    pub build_check: Option<Option<&'a str>>,
    /// `Some(None)` removes the run command.
    pub run: Option<Option<&'a str>>,
    /// Env values by name: `None` removes one.
    pub env: &'a [(&'a str, Option<&'a str>)],
    /// Log paths: `true` adds one, `false` removes it.
    pub logs: &'a [(&'a str, bool)],
}

/// What `octok repo set --branch` changes in one workspace. A field left to `None` is not touched.
#[derive(Debug, Clone, Copy, Default)]
pub struct WorkspaceRepoChanges<'a> {
    /// `Some(None)` goes back to the run command of the repo.
    pub run: Option<Option<&'a str>>,
    /// Env values by name: `None` goes back to the value of the repo.
    pub env: &'a [(&'a str, Option<&'a str>)],
}

/// Changes the settings of the repo with this key or alias. Returns its key.
///
/// A new url, base or location is checked against the remote first, so the cache is fetched.
/// `allow_missing_base` is asked as in [`register_repo`].
///
/// A repo moves to another location only while no workspace uses it, because its worktrees
/// would be left behind. Its cache is cloned at the new location and deleted at the old one.
pub fn update_repo(
    registry: &Registry,
    project_name: &str,
    name: &str,
    changes: &RepoChanges,
    allow_missing_base: impl FnOnce(&str, &str) -> Result<bool>,
) -> Result<String> {
    let home = registry.home();
    let project = registry.load_project(project_name)?;
    let key = project.resolve_repo(name)?.to_string();
    let old_repo = &project.repos[&key];
    // On a throwaway copy: validates the input before the fetch.
    let mut draft = project.clone();
    apply_changes(&mut draft, &key, changes)?;
    let repo = &draft.repos[&key];
    let old_cache = Cache::of_repo(home, &project, &key);
    let cache = Cache::of_repo(home, &draft, &key);
    let moves = project.effective_location(&key, None) != draft.effective_location(&key, None);
    if moves {
        refuse_if_in_use(home, &project, &key)?;
    }
    if changes.base.is_some() || changes.url.is_some() || moves {
        check_against_remote(
            &cache,
            &key,
            &repo.url,
            draft.effective_base(repo),
            allow_missing_base,
        )
        .inspect_err(|_| {
            if moves {
                let _ = cache.remove();
            } else if matches!(cache.exists(), Ok(true)) {
                // The project keeps the old url, and so must the worktrees that push through the cache.
                let _ = cache.point_to(&old_repo.url);
            }
        })?;
    }
    registry.update_project(project_name, |project| {
        apply_changes(project, &key, changes)
    })?;
    if moves {
        old_cache.remove()?;
        dev_store(home, &project, &key).remove()?;
    }
    Ok(key)
}

/// Changes the repo with this key or alias in the workspace of `branch`, which may not exist yet.
pub fn update_workspace_repo(
    registry: &Registry,
    project_name: &str,
    name: &str,
    branch: &str,
    changes: &WorkspaceRepoChanges,
) -> Result<String> {
    validate_branch(branch)?;
    let workspace = workspace_name(branch);
    registry.update_project(project_name, |project| {
        let key = project.resolve_repo(name)?.to_string();
        if let Some(run) = changes.run {
            project.set_workspace_run(&workspace, &key, run)?;
        }
        apply_env(&key, changes.env, |name, value| {
            project.set_workspace_env(&workspace, &key, name, value)
        })?;
        Ok(key)
    })
}

/// Unregisters the repo with this key or alias and deletes its cache. Returns its key.
/// Refused while a workspace still uses the repo, because the commits of its worktrees live in the cache.
pub fn unregister_repo(registry: &Registry, project_name: &str, name: &str) -> Result<String> {
    let project = registry.load_project(project_name)?;
    let key = project.resolve_repo(name)?.to_string();
    refuse_if_in_use(registry.home(), &project, &key)?;
    registry.update_project(project_name, |project| project.remove_repo(&key))?;
    for location in clone_locations(&project, &key) {
        Cache::new(registry.home(), location, &project.name, &key).remove()?;
    }
    dev_store(registry.home(), &project, &key).remove()?;
    Ok(key)
}

/// Fetches every repo of the project, cloning the missing caches.
/// A failing repo does not stop the others: each one gets its own result.
pub fn fetch_repos(home: &Home, project: &Project) -> Vec<RepoResult<FetchOutcome>> {
    project
        .repos
        .iter()
        .map(|(key, repo)| {
            let cloned = Cache::of_repo(home, project, key).fetch(&repo.url);
            let outcome = |cloned| match cloned {
                true => FetchOutcome::Cloned,
                false => FetchOutcome::Fetched,
            };
            RepoResult {
                key: key.clone(),
                result: cloned.map(outcome),
            }
        })
        .collect()
}

/// Fails unless `branch` is a name git accepts and the remote of the repo `key` has it,
/// as of a fetch made now.
pub fn check_remote_branch(home: &Home, project: &Project, key: &str, branch: &str) -> Result<()> {
    validate_branch(branch)?;
    let repo = project
        .repos
        .get(key)
        .ok_or_else(|| Error::RepoNotFound(key.to_string()))?;
    let cache = Cache::of_repo(home, project, key);
    cache.fetch(&repo.url)?;
    if cache.git().origin_branch_exists(branch)? {
        Ok(())
    } else {
        Err(Error::BranchNotOnRemote {
            repo: key.to_string(),
            branch: branch.to_string(),
        })
    }
}

/// The dev changes saved for a repo where the project keeps it.
pub(super) fn dev_store(home: &Home, project: &Project, key: &str) -> Store {
    let location = project.effective_location(key, None);
    Store::new(home, location, &project.name, key)
}

fn refuse_if_in_use(home: &Home, project: &Project, key: &str) -> Result<()> {
    let workspaces = workspaces_with_repo(home, project, key)?;
    if workspaces.is_empty() {
        Ok(())
    } else {
        Err(Error::RepoInUse {
            repo: key.to_string(),
            workspaces: shown_branches(home, project, &workspaces),
        })
    }
}

fn apply_changes(project: &mut Project, key: &str, changes: &RepoChanges) -> Result<()> {
    match changes.alias {
        Some(Some(alias)) => project.set_alias(key, alias)?,
        Some(None) => project.clear_alias(key)?,
        None => {}
    }
    if let Some(base) = changes.base {
        project.set_repo_base(key, base)?;
    }
    if let Some(url) = changes.url {
        project.set_repo_url(key, url)?;
    }
    if let Some(location) = changes.location {
        project.set_repo_location(key, location.cloned())?;
    }
    if let Some(setup) = changes.setup {
        project.set_repo_setup(key, setup)?;
    }
    if let Some(inputs) = changes.setup_inputs {
        project.set_repo_setup_inputs(key, inputs)?;
    }
    if let Some(check) = changes.setup_check {
        project.set_repo_setup_check(key, check)?;
    }
    if let Some(build) = changes.build {
        project.set_repo_build(key, build)?;
    }
    if let Some(inputs) = changes.build_inputs {
        project.set_repo_build_inputs(key, inputs)?;
    }
    if let Some(check) = changes.build_check {
        project.set_repo_build_check(key, check)?;
    }
    if let Some(run) = changes.run {
        project.set_repo_run(key, run)?;
    }
    apply_env(key, changes.env, |name, value| {
        project.set_repo_env(key, name, value)
    })?;
    apply_logs(project, key, changes.logs)
}

/// Hands each env change to `set`, once none of them both sets and removes a name.
fn apply_env(
    key: &str,
    env: &[(&str, Option<&str>)],
    mut set: impl FnMut(&str, Option<&str>) -> Result<()>,
) -> Result<()> {
    if let Some(name) = contradicted(env, Option::is_some) {
        return Err(Error::InvalidEnv {
            repo: key.to_string(),
            name: name.to_string(),
            reason: "is both set and removed",
        });
    }
    env.iter().try_for_each(|(name, value)| set(name, *value))
}

/// Adds and removes the log paths as typed, for the errors, once none is both added and removed.
fn apply_logs(project: &mut Project, key: &str, logs: &[(&str, bool)]) -> Result<()> {
    let canonical: Vec<(&str, bool)> = logs
        .iter()
        .map(|&(path, added)| (canonical_path(path), added))
        .collect();
    if let Some(path) = contradicted(&canonical, |added| *added) {
        return Err(Error::InvalidLogPath {
            repo: key.to_string(),
            path: path.to_string(),
            reason: "is both added and removed",
        });
    }
    logs.iter().try_for_each(|(path, added)| {
        if *added {
            project.add_repo_log(key, path)
        } else {
            project.remove_repo_log(key, path)
        }
    })
}

/// The first name that one change adds and another removes.
fn contradicted<'a, T>(changes: &[(&'a str, T)], adds: impl Fn(&T) -> bool) -> Option<&'a str> {
    changes
        .iter()
        .find(|(name, value)| {
            changes
                .iter()
                .any(|(other, other_value)| other == name && adds(other_value) != adds(value))
        })
        .map(|(name, _)| *name)
}

fn check_against_remote(
    cache: &Cache,
    key: &str,
    url: &str,
    base: &str,
    allow_missing_base: impl FnOnce(&str, &str) -> Result<bool>,
) -> Result<()> {
    cache.fetch(url)?;
    if cache.git().origin_branch_exists(base)? || allow_missing_base(key, base)? {
        Ok(())
    } else {
        Err(Error::BaseNotFound {
            repo: key.to_string(),
            base: base.to_string(),
        })
    }
}

fn add_to_project(project: &mut Project, repo: &NewRepo) -> Result<String> {
    let key = project.add_repo(repo.url, repo.key, repo.base)?;
    if let Some(alias) = repo.alias {
        project.set_alias(&key, alias)?;
    }
    if let Some(location) = repo.location {
        project.set_repo_location(&key, Some(location.clone()))?;
    }
    Ok(key)
}

/// Every machine that may hold a clone of the repo: its own, and the ones its workspaces chose.
fn clone_locations<'a>(project: &'a Project, key: &str) -> Vec<&'a Location> {
    let mut locations = vec![project.effective_location(key, None)];
    for workspace in project.workspaces.keys() {
        let location = project.effective_location(key, Some(workspace));
        if !locations.contains(&location) {
            locations.push(location);
        }
    }
    locations
}
