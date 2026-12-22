use std::collections::HashMap;

use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, Serialize};

use super::env::check_env;
use super::location::Location;
use super::ports::Allowed;
use crate::utils::CONFIG_VERSION;
use crate::{Error, Result};

static LOCAL: Location = Location::Local;

/// A project: the set of repos that make up one product, plus their default base branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub version: u32,
    pub name: String,
    pub base: String,
    /// Where the repos live unless they say otherwise. `None` is this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    /// The ports `octok up` chooses, by name: what each one allows, as `Allowed` reads it.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub ports: IndexMap<String, String>,
    #[serde(default)]
    pub repos: IndexMap<String, Repo>,
    /// Settings of the workspaces that have any, by workspace name.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub workspaces: IndexMap<String, WorkspaceSettings>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repo {
    /// Short name accepted wherever a repo key is, e.g. `frontend`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Where this repo lives, overriding the project's location.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    /// Shell command that prepares a checkout before its first run, e.g. `npm ci`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    /// Paths whose content decides whether setup is due, relative to the checkout.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "canonical_paths"
    )]
    pub setup_inputs: Vec<String>,
    /// Command run when setup looks up to date: a non-zero exit makes it due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_check: Option<String>,
    /// Shell command run after setup and before run, e.g. `npm run build`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// Paths whose content decides whether build is due, relative to the checkout.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "canonical_paths"
    )]
    pub build_inputs: Vec<String>,
    /// Command run when build looks up to date: a non-zero exit makes it due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_check: Option<String>,
    /// Shell command that starts the repo, run in its checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Environment of `setup`, `build`, the checks and `run`, by name. A value may read others
    /// through templates.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub env: IndexMap<String, String>,
    /// Files and folders the code of the repo writes its logs to, relative to the checkout.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "canonical_paths"
    )]
    pub logs: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSettings {
    /// Where every repo of the workspace lives, whatever the repos and the project say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    /// The branch of the workspace, saved when it reviews branches: some of its repos
    /// then have another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Settings of single repos in this workspace, by repo key.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub repos: IndexMap<String, WorkspaceRepo>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceRepo {
    /// Where the repo lives in this workspace, over every other location.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    /// Shell command that starts the repo in this workspace, instead of the repo's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// The branch the repo has in this workspace, instead of the branch of the workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Env values of the repo in this workspace, replacing or adding to the repo's own.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub env: IndexMap<String, String>,
}

impl WorkspaceSettings {
    fn is_empty(&self) -> bool {
        self.location.is_none() && self.branch.is_none() && self.repos.is_empty()
    }

    fn drop_repos_without_settings(&mut self) {
        self.repos.retain(|_, repo| {
            repo.location.is_some()
                || repo.run.is_some()
                || repo.branch.is_some()
                || !repo.env.is_empty()
        });
    }
}

impl Project {
    pub fn new(name: &str, base: &str) -> Result<Self> {
        validate_ident("project name", name)?;
        validate_branch(base)?;
        Ok(Self {
            version: CONFIG_VERSION,
            name: name.to_string(),
            base: base.to_string(),
            location: None,
            ports: IndexMap::new(),
            repos: IndexMap::new(),
            workspaces: IndexMap::new(),
        })
    }

    /// Registers a repo. The key defaults to the last path segment of the url.
    /// Returns the key the repo was registered under.
    pub fn add_repo(&mut self, url: &str, key: Option<&str>, base: Option<&str>) -> Result<String> {
        validated_url_path(url)?;
        let key = match key {
            Some(k) => {
                validate_ident("repo key", k)?;
                k.to_string()
            }
            None => repo_key_from_url(url)?,
        };
        if let Some(b) = base {
            validate_branch(b)?;
        }
        if let Some(existing) = self.repos.get(&key) {
            return Err(Error::DuplicateRepo {
                key,
                url: existing.url.clone(),
            });
        }
        if let Some((owner, _)) = self
            .repos
            .iter()
            .find(|(_, repo)| repo.alias.as_deref() == Some(key.as_str()))
        {
            return Err(Error::DuplicateAlias {
                alias: key,
                repo: owner.clone(),
            });
        }
        self.repos.insert(
            key.clone(),
            Repo {
                alias: None,
                url: url.trim().to_string(),
                base: base.map(str::to_string),
                location: None,
                setup: None,
                setup_inputs: Vec::new(),
                setup_check: None,
                build: None,
                build_inputs: Vec::new(),
                build_check: None,
                run: None,
                env: IndexMap::new(),
                logs: Vec::new(),
            },
        );
        Ok(key)
    }

    /// Gives a registered repo a short name. Keys and aliases share one namespace.
    pub fn set_alias(&mut self, key: &str, alias: &str) -> Result<()> {
        if !self.repos.contains_key(key) {
            return Err(Error::RepoNotFound(key.to_string()));
        }
        validate_ident("alias", alias)?;
        self.ensure_alias_is_free(key, alias)?;
        self.repos[key].alias = Some(alias.to_string());
        Ok(())
    }

    pub fn clear_alias(&mut self, key: &str) -> Result<()> {
        self.repo_mut(key)?.alias = None;
        Ok(())
    }

    /// Sets the base branch of one repo. `None` goes back to the project's base.
    pub fn set_repo_base(&mut self, key: &str, base: Option<&str>) -> Result<()> {
        let repo = self.repo_mut(key)?;
        if let Some(base) = base {
            validate_branch(base)?;
        }
        repo.base = base.map(str::to_string);
        Ok(())
    }

    pub fn set_repo_url(&mut self, key: &str, url: &str) -> Result<()> {
        let repo = self.repo_mut(key)?;
        validated_url_path(url)?;
        repo.url = url.trim().to_string();
        Ok(())
    }

    /// Sets the ports allowed for `name`. `None` removes the name.
    pub fn set_port(&mut self, name: &str, allowed: Option<&str>) -> Result<()> {
        validate_ident("port name", name)?;
        match allowed {
            Some(allowed) => {
                validate_ports(name, allowed)?;
                self.ports
                    .insert(name.to_string(), allowed.trim().to_string());
            }
            None => {
                self.ports.shift_remove(name);
            }
        }
        Ok(())
    }

    /// Sets the base branch used by the repos that do not override it.
    pub fn set_base(&mut self, base: &str) -> Result<()> {
        validate_branch(base)?;
        self.base = base.to_string();
        Ok(())
    }

    /// Sets where the repos live unless they say otherwise. `None` is this machine.
    pub fn set_location(&mut self, location: Option<Location>) {
        self.location = location;
    }

    /// Sets where one repo lives. `None` goes back to the project's location.
    pub fn set_repo_location(&mut self, key: &str, location: Option<Location>) -> Result<()> {
        self.repo_mut(key)?.location = location;
        Ok(())
    }

    /// Sets where every repo of one workspace lives. `None` goes back to each repo's location.
    pub fn set_workspace_location(
        &mut self,
        workspace: &str,
        location: Option<Location>,
    ) -> Result<()> {
        validate_workspace_name(workspace)?;
        match location {
            Some(location) => {
                let settings = self.workspaces.entry(workspace.to_string()).or_default();
                settings.location = Some(location);
            }
            None => {
                if let Some(settings) = self.workspaces.get_mut(workspace) {
                    settings.location = None;
                }
                self.drop_workspace_without_settings(workspace);
            }
        }
        Ok(())
    }

    /// Sets where one repo lives in one workspace. `None` goes back to the workspace's location.
    pub fn set_workspace_repo_location(
        &mut self,
        workspace: &str,
        key: &str,
        location: Option<Location>,
    ) -> Result<()> {
        validate_workspace_name(workspace)?;
        if !self.repos.contains_key(key) {
            return Err(Error::RepoNotFound(key.to_string()));
        }
        match location {
            Some(location) => {
                let settings = self.workspaces.entry(workspace.to_string()).or_default();
                settings.repos.entry(key.to_string()).or_default().location = Some(location);
            }
            None => {
                if let Some(settings) = self.workspaces.get_mut(workspace) {
                    if let Some(repo) = settings.repos.get_mut(key) {
                        repo.location = None;
                    }
                    settings.drop_repos_without_settings();
                }
                self.drop_workspace_without_settings(workspace);
            }
        }
        Ok(())
    }

    /// Sets the command that prepares a checkout. `None` removes it with its inputs and check.
    pub fn set_repo_setup(&mut self, key: &str, command: Option<&str>) -> Result<()> {
        let repo = self.repo_mut(key)?;
        repo.setup = checked_command("setup command", command)?;
        if repo.setup.is_none() {
            repo.setup_inputs.clear();
            repo.setup_check = None;
        }
        Ok(())
    }

    /// Sets the paths whose content decides whether setup is due. `None` removes them.
    pub fn set_repo_setup_inputs(&mut self, key: &str, paths: Option<&[&str]>) -> Result<()> {
        let repo = self.repo_mut(key)?;
        let inputs = checked_input_paths(key, paths.unwrap_or_default())?;
        needs_command(
            key,
            "setup_inputs",
            repo.setup.as_deref(),
            !inputs.is_empty(),
        )?;
        repo.setup_inputs = inputs;
        Ok(())
    }

    /// Sets the command whose failure makes setup due. `None` removes it.
    pub fn set_repo_setup_check(&mut self, key: &str, command: Option<&str>) -> Result<()> {
        let repo = self.repo_mut(key)?;
        let check = checked_command("setup check", command)?;
        needs_command(key, "setup_check", repo.setup.as_deref(), check.is_some())?;
        repo.setup_check = check;
        Ok(())
    }

    /// Sets the command that builds the repo. `None` removes it with its inputs and check.
    pub fn set_repo_build(&mut self, key: &str, command: Option<&str>) -> Result<()> {
        let repo = self.repo_mut(key)?;
        repo.build = checked_command("build command", command)?;
        if repo.build.is_none() {
            repo.build_inputs.clear();
            repo.build_check = None;
        }
        Ok(())
    }

    /// Sets the paths whose content decides whether build is due. `None` removes them.
    pub fn set_repo_build_inputs(&mut self, key: &str, paths: Option<&[&str]>) -> Result<()> {
        let repo = self.repo_mut(key)?;
        let inputs = checked_input_paths(key, paths.unwrap_or_default())?;
        needs_command(
            key,
            "build_inputs",
            repo.build.as_deref(),
            !inputs.is_empty(),
        )?;
        repo.build_inputs = inputs;
        Ok(())
    }

    /// Sets the command whose failure makes build due. `None` removes it.
    pub fn set_repo_build_check(&mut self, key: &str, command: Option<&str>) -> Result<()> {
        let repo = self.repo_mut(key)?;
        let check = checked_command("build check", command)?;
        needs_command(key, "build_check", repo.build.as_deref(), check.is_some())?;
        repo.build_check = check;
        Ok(())
    }

    /// Sets the command that starts the repo. `None` removes it.
    pub fn set_repo_run(&mut self, key: &str, command: Option<&str>) -> Result<()> {
        let repo = self.repo_mut(key)?;
        repo.run = checked_command("run command", command)?;
        Ok(())
    }

    /// Sets the command that starts one repo in one workspace. `None` goes back to the repo's.
    pub fn set_workspace_run(
        &mut self,
        workspace: &str,
        key: &str,
        command: Option<&str>,
    ) -> Result<()> {
        validate_workspace_name(workspace)?;
        if !self.repos.contains_key(key) {
            return Err(Error::RepoNotFound(key.to_string()));
        }
        match checked_command("run command", command)? {
            Some(run) => {
                let settings = self.workspaces.entry(workspace.to_string()).or_default();
                settings.repos.entry(key.to_string()).or_default().run = Some(run);
            }
            None => {
                if let Some(settings) = self.workspaces.get_mut(workspace) {
                    if let Some(repo) = settings.repos.get_mut(key) {
                        repo.run = None;
                    }
                    settings.drop_repos_without_settings();
                }
                self.drop_workspace_without_settings(workspace);
            }
        }
        Ok(())
    }

    /// Sets one env value of the repo. `None` removes it.
    pub fn set_repo_env(&mut self, key: &str, name: &str, value: Option<&str>) -> Result<()> {
        let repo = self.repo_mut(key)?;
        match value {
            Some(value) => {
                checked_env(key, name, value)?;
                repo.env.insert(name.to_string(), value.to_string());
            }
            None => {
                repo.env.shift_remove(name);
            }
        }
        Ok(())
    }

    /// Adds a log path to the repo. One that is already there is kept once.
    pub fn add_repo_log(&mut self, key: &str, path: &str) -> Result<()> {
        let repo = self.repo_mut(key)?;
        let path = checked_log_path(key, path)?;
        push_once(&mut repo.logs, path);
        Ok(())
    }

    /// Removes a log path from the repo. One that is not there is not an error.
    pub fn remove_repo_log(&mut self, key: &str, path: &str) -> Result<()> {
        let path = canonical_path(path);
        self.repo_mut(key)?.logs.retain(|log| log != path);
        Ok(())
    }

    /// Sets one env value of a repo in one workspace. `None` goes back to the repo's.
    pub fn set_workspace_env(
        &mut self,
        workspace: &str,
        key: &str,
        name: &str,
        value: Option<&str>,
    ) -> Result<()> {
        validate_workspace_name(workspace)?;
        if !self.repos.contains_key(key) {
            return Err(Error::RepoNotFound(key.to_string()));
        }
        match value {
            Some(value) => {
                checked_env(key, name, value)?;
                let settings = self.workspaces.entry(workspace.to_string()).or_default();
                let repo = settings.repos.entry(key.to_string()).or_default();
                repo.env.insert(name.to_string(), value.to_string());
            }
            None => {
                if let Some(settings) = self.workspaces.get_mut(workspace) {
                    if let Some(repo) = settings.repos.get_mut(key) {
                        repo.env.shift_remove(name);
                    }
                    settings.drop_repos_without_settings();
                }
                self.drop_workspace_without_settings(workspace);
            }
        }
        Ok(())
    }

    /// Saves what one workspace reviews: `branch` is its own, and `reviewed` has the
    /// branch of each repo that reviews another one, by repo key.
    pub fn set_review(
        &mut self,
        workspace: &str,
        branch: &str,
        reviewed: &HashMap<String, String>,
    ) -> Result<()> {
        validate_workspace_name(workspace)?;
        validate_branch(branch)?;
        for (key, reviewed_branch) in reviewed {
            if !self.repos.contains_key(key) {
                return Err(Error::RepoNotFound(key.clone()));
            }
            validate_branch(reviewed_branch)?;
        }
        let in_project_order: Vec<(String, String)> = self
            .repos
            .keys()
            .filter_map(|key| Some((key.clone(), reviewed.get(key)?.clone())))
            .collect();
        let settings = self.workspaces.entry(workspace.to_string()).or_default();
        settings.branch = Some(branch.to_string());
        for (key, reviewed_branch) in in_project_order {
            settings.repos.entry(key).or_default().branch = Some(reviewed_branch);
        }
        Ok(())
    }

    /// What one workspace reviews, if it was saved: its own branch, and the branch of
    /// each repo that reviews another one, by repo key.
    pub fn review(&self, workspace: &str) -> Option<(&str, HashMap<String, String>)> {
        let settings = self.workspaces.get(workspace)?;
        let branch = settings.branch.as_deref()?;
        let reviewed = settings
            .repos
            .iter()
            .filter_map(|(key, repo)| Some((key.clone(), repo.branch.clone()?)))
            .collect();
        Some((branch, reviewed))
    }

    /// Forgets what one workspace reviews.
    pub fn clear_review(&mut self, workspace: &str) {
        if let Some(settings) = self.workspaces.get_mut(workspace) {
            settings.branch = None;
            for repo in settings.repos.values_mut() {
                repo.branch = None;
            }
            settings.drop_repos_without_settings();
        }
        self.drop_workspace_without_settings(workspace);
    }

    /// Forgets every setting one workspace has of its own.
    pub fn forget_workspace(&mut self, workspace: &str) {
        self.workspaces.shift_remove(workspace);
    }

    /// Key of the repo that `name` refers to, as a key or as an alias.
    pub fn resolve_repo(&self, name: &str) -> Result<&str> {
        self.repos
            .iter()
            .find(|(key, repo)| *key == name || repo.alias.as_deref() == Some(name))
            .map(|(key, _)| key.as_str())
            .ok_or_else(|| Error::RepoNotFound(name.to_string()))
    }

    pub fn remove_repo(&mut self, key: &str) -> Result<Repo> {
        let repo = self
            .repos
            .shift_remove(key)
            .ok_or_else(|| Error::RepoNotFound(key.to_string()))?;
        self.workspaces.retain(|_, settings| {
            settings.repos.shift_remove(key);
            !settings.is_empty()
        });
        Ok(repo)
    }

    /// Base branch for a repo: its own override, else the project base.
    pub fn effective_base<'a>(&'a self, repo: &'a Repo) -> &'a str {
        repo.base.as_deref().unwrap_or(&self.base)
    }

    /// Where the repo lives: first set by itself in the workspace, the workspace, itself, the project.
    pub fn effective_location(&self, key: &str, workspace: Option<&str>) -> &Location {
        let settings = workspace.and_then(|name| self.workspaces.get(name));
        settings
            .and_then(|settings| settings.repos.get(key)?.location.as_ref())
            .or(settings.and_then(|settings| settings.location.as_ref()))
            .or(self.repos.get(key).and_then(|repo| repo.location.as_ref()))
            .or(self.location.as_ref())
            .unwrap_or(&LOCAL)
    }

    /// Command that starts a repo in a workspace: the override of the workspace, else the repo's.
    pub fn effective_run(&self, key: &str, workspace: &str) -> Option<&str> {
        self.workspaces
            .get(workspace)
            .and_then(|settings| settings.repos.get(key))
            .and_then(|repo| repo.run.as_deref())
            .or_else(|| self.repos.get(key)?.run.as_deref())
    }

    /// Raw env values of a repo in a workspace: the workspace's replace or follow the repo's.
    pub fn effective_env(&self, key: &str, workspace: &str) -> IndexMap<&str, &str> {
        let own = self.repos.get(key).into_iter().flat_map(|repo| &repo.env);
        let of_workspace = self
            .workspaces
            .get(workspace)
            .and_then(|settings| settings.repos.get(key))
            .into_iter()
            .flat_map(|repo| &repo.env);
        own.chain(of_workspace)
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect()
    }

    /// Every machine the project can have folders on, each one once, the project's own first.
    pub fn locations(&self) -> Vec<Location> {
        let project = self.location.as_ref().unwrap_or(&LOCAL);
        let repos = self
            .repos
            .values()
            .filter_map(|repo| repo.location.as_ref());
        let workspaces = self
            .workspaces
            .values()
            .filter_map(|settings| settings.location.as_ref());
        let repos_in_workspaces = self
            .workspaces
            .values()
            .flat_map(|settings| settings.repos.values())
            .filter_map(|repo| repo.location.as_ref());
        let mut locations: Vec<Location> = Vec::new();
        let all = std::iter::once(project)
            .chain(repos)
            .chain(workspaces)
            .chain(repos_in_workspaces);
        for location in all {
            if !locations.contains(location) {
                locations.push(location.clone());
            }
        }
        locations
    }

    /// Checks invariants that serde cannot express, e.g. after loading a hand-edited file.
    pub(crate) fn validate(&self) -> Result<()> {
        validate_ident("project name", &self.name)?;
        validate_branch(&self.base)?;
        if let Some(location) = &self.location {
            location.validate()?;
        }
        for (name, allowed) in &self.ports {
            validate_ident("port name", name)?;
            validate_ports(name, allowed)?;
        }
        for (name, settings) in &self.workspaces {
            validate_workspace_name(name)?;
            if let Some(location) = &settings.location {
                location.validate()?;
            }
            if let Some(branch) = &settings.branch {
                validate_branch(branch)?;
            }
            for (key, repo) in &settings.repos {
                if !self.repos.contains_key(key) {
                    return Err(Error::RepoNotFound(key.clone()));
                }
                if let Some(location) = &repo.location {
                    location.validate()?;
                }
                checked_command("run command", repo.run.as_deref())?;
                if let Some(branch) = &repo.branch {
                    validate_branch(branch)?;
                }
                for (name, value) in &repo.env {
                    checked_env(key, name, value)?;
                }
            }
        }
        for (key, repo) in &self.repos {
            validate_ident("repo key", key)?;
            validated_url_path(&repo.url)?;
            if let Some(b) = &repo.base {
                validate_branch(b)?;
            }
            if let Some(alias) = &repo.alias {
                validate_ident("alias", alias)?;
                self.ensure_alias_is_free(key, alias)?;
            }
            if let Some(location) = &repo.location {
                location.validate()?;
            }
            validate_steps(key, repo)?;
            checked_command("run command", repo.run.as_deref())?;
            for (name, value) in &repo.env {
                checked_env(key, name, value)?;
            }
            for path in &repo.logs {
                checked_log_path(key, path)?;
            }
        }
        Ok(())
    }

    fn repo_mut(&mut self, key: &str) -> Result<&mut Repo> {
        self.repos
            .get_mut(key)
            .ok_or_else(|| Error::RepoNotFound(key.to_string()))
    }

    fn drop_workspace_without_settings(&mut self, workspace: &str) {
        if self
            .workspaces
            .get(workspace)
            .is_some_and(WorkspaceSettings::is_empty)
        {
            self.workspaces.shift_remove(workspace);
        }
    }

    /// Keys and aliases share one namespace, so a name always points to one repo.
    fn ensure_alias_is_free(&self, owner: &str, alias: &str) -> Result<()> {
        let taken_by = if self.repos.contains_key(alias) {
            Some(alias)
        } else {
            self.repos
                .iter()
                .find(|(key, repo)| *key != owner && repo.alias.as_deref() == Some(alias))
                .map(|(key, _)| key.as_str())
        };
        match taken_by {
            Some(repo) => Err(Error::DuplicateAlias {
                alias: alias.to_string(),
                repo: repo.to_string(),
            }),
            None => Ok(()),
        }
    }
}

/// Derives a repo key from a git url: `git@github.com:org/frontend.git` gives `frontend`.
pub fn repo_key_from_url(url: &str) -> Result<String> {
    let path = validated_url_path(url)?;
    let key = repo_name_from_path(path);
    validate_ident("repo key", key).map_err(|_| Error::NoRepoKey(url.trim().to_string()))?;
    Ok(key.to_string())
}

fn validated_url_path(url: &str) -> Result<&str> {
    url_path(url.trim())
        .filter(|path| !path.trim_matches('/').is_empty())
        .ok_or_else(|| Error::InvalidUrl(url.to_string()))
}

fn url_path(url: &str) -> Option<&str> {
    if url.is_empty() || url.chars().any(char::is_whitespace) {
        return None;
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        if !matches!(scheme, "https" | "http" | "ssh" | "git" | "file") {
            return None;
        }
        // `rest` is `host[:port]/path`, or `/path` for file urls.
        return rest.split_once('/').map(|(_host, path)| path);
    }
    if url.starts_with('/') {
        return Some(url);
    }
    // scp-like syntax: `[user@]host:path`.
    let (host, path) = url.split_once(':')?;
    if host.is_empty() || host.contains('/') {
        return None;
    }
    Some(path)
}

fn repo_name_from_path(path: &str) -> &str {
    let last = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    last.strip_suffix(".git").unwrap_or(last)
}

/// Names used as file and directory names: project names and repo keys.
fn validate_ports(name: &str, allowed: &str) -> Result<()> {
    Allowed::parse(allowed)
        .map(drop)
        .map_err(|reason| Error::InvalidPorts {
            name: name.to_string(),
            reason,
        })
}

pub(crate) fn validate_ident(kind: &'static str, value: &str) -> Result<()> {
    let fail = |reason| {
        Err(Error::InvalidName {
            kind,
            value: value.to_string(),
            reason,
        })
    };
    let Some(first) = value.chars().next() else {
        return fail("must not be empty");
    };
    if value.len() > 64 {
        return fail("must be at most 64 characters");
    }
    if !first.is_ascii_alphanumeric() {
        return fail("must start with a letter or digit");
    }
    if !value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return fail("may only contain letters, digits, `.`, `_` and `-`");
    }
    Ok(())
}

/// A command is handed to a shell as it is: only an empty one is surely a mistake.
fn checked_command(kind: &'static str, command: Option<&str>) -> Result<Option<String>> {
    match command {
        Some(command) if command.trim().is_empty() => Err(Error::InvalidName {
            kind,
            value: command.to_string(),
            reason: "must not be empty",
        }),
        command => Ok(command.map(str::to_string)),
    }
}

fn checked_env(repo: &str, name: &str, value: &str) -> Result<()> {
    check_env(name, value).map_err(|reason| Error::InvalidEnv {
        repo: repo.to_string(),
        name: name.to_string(),
        reason,
    })
}

/// `logs/` is the folder `logs`. A path of slashes only is left as it is, to be refused.
pub(crate) fn canonical_path(path: &str) -> &str {
    match path.trim_end_matches('/') {
        "" => path,
        trimmed => trimmed,
    }
}

/// The paths of a project file, canonical and each once.
fn canonical_paths<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Vec<String>, D::Error> {
    let mut paths: Vec<String> = Vec::new();
    for path in Vec::<String>::deserialize(deserializer)? {
        push_once(&mut paths, canonical_path(&path));
    }
    Ok(paths)
}

fn push_once(paths: &mut Vec<String>, path: &str) {
    if !paths.iter().any(|kept| kept == path) {
        paths.push(path.to_string());
    }
}

/// A log path stays inside the checkout. Returns it canonical.
fn checked_log_path<'a>(repo: &str, path: &'a str) -> Result<&'a str> {
    match checkout_path_problem(path) {
        None => Ok(canonical_path(path)),
        Some(reason) => Err(Error::InvalidLogPath {
            repo: repo.to_string(),
            path: path.to_string(),
            reason,
        }),
    }
}

/// Input paths stay inside the checkout, without a comma: `--*-inputs` splits at commas.
fn checked_input_paths(repo: &str, paths: &[impl AsRef<str>]) -> Result<Vec<String>> {
    let mut checked: Vec<String> = Vec::new();
    for path in paths.iter().map(AsRef::as_ref) {
        let comma = path.contains(',').then_some("must not contain `,`");
        if let Some(reason) = checkout_path_problem(path).or(comma) {
            return Err(Error::InvalidInputPath {
                repo: repo.to_string(),
                path: path.to_string(),
                reason,
            });
        }
        push_once(&mut checked, canonical_path(path));
    }
    Ok(checked)
}

/// Why a path does not name a file or folder of the checkout on one line, if it does not.
fn checkout_path_problem(path: &str) -> Option<&'static str> {
    if path.is_empty() {
        Some("must not be empty")
    } else if path.starts_with('/') {
        Some("must be relative to the checkout")
    } else if path.split('/').any(|part| part == "..") {
        Some("must not contain `..`")
    } else if path.contains('\n') {
        Some("must be on one line")
    } else {
        None
    }
}

/// The commands of setup and build, and the inputs and checks that need them.
fn validate_steps(key: &str, repo: &Repo) -> Result<()> {
    checked_command("setup command", repo.setup.as_deref())?;
    checked_command("setup check", repo.setup_check.as_deref())?;
    checked_command("build command", repo.build.as_deref())?;
    checked_command("build check", repo.build_check.as_deref())?;
    checked_input_paths(key, &repo.setup_inputs)?;
    checked_input_paths(key, &repo.build_inputs)?;
    let (setup, build) = (repo.setup.as_deref(), repo.build.as_deref());
    needs_command(key, "setup_inputs", setup, !repo.setup_inputs.is_empty())?;
    needs_command(key, "setup_check", setup, repo.setup_check.is_some())?;
    needs_command(key, "build_inputs", build, !repo.build_inputs.is_empty())?;
    needs_command(key, "build_check", build, repo.build_check.is_some())
}

/// Inputs and a check only decide whether their command is due, so they need it.
/// `setting` is named after its command, as `build_inputs` after `build`.
fn needs_command(
    repo: &str,
    setting: &'static str,
    command: Option<&str>,
    is_set: bool,
) -> Result<()> {
    if is_set && command.is_none() {
        let (command, _) = setting.split_once('_').unwrap_or((setting, ""));
        return Err(Error::MissingCommand {
            repo: repo.to_string(),
            setting,
            command,
        });
    }
    Ok(())
}

/// A workspace is named after its branch, with `/` replaced: the name is one folder.
fn validate_workspace_name(value: &str) -> Result<()> {
    let reason = if value.is_empty() {
        "must not be empty"
    } else if value.contains('/') {
        "must not contain `/`"
    } else {
        return Ok(());
    };
    Err(Error::InvalidName {
        kind: "workspace name",
        value: value.to_string(),
        reason,
    })
}

/// A cheap subset of `git check-ref-format --branch`, enough to catch typos early.
pub fn validate_branch(value: &str) -> Result<()> {
    let fail = |reason| {
        Err(Error::InvalidName {
            kind: "branch",
            value: value.to_string(),
            reason,
        })
    };
    if value.is_empty() {
        return fail("must not be empty");
    }
    if value.starts_with('-') {
        return fail("must not start with `-`");
    }
    if value
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c))
    {
        return fail("contains a character git does not allow");
    }
    let broken_part =
        |part: &str| part.is_empty() || part.starts_with('.') || part.ends_with(".lock");
    if value.split('/').any(broken_part)
        || value.contains("..")
        || value.contains("@{")
        || value.ends_with('.')
        || value == "@"
        || value == "HEAD"
    {
        return fail("is not a valid git branch name");
    }
    Ok(())
}
