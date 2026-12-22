use std::fs;

use octotask_core::{
    Error, FetchOutcome, NewRepo, Placement, RepoChanges, WorkspaceRepoChanges, create_workspace,
    fetch_repos, register_repo, unregister_repo, update_repo, update_workspace_repo,
};

use super::{Fixture, PROJECT, commit_on, git, head, keep_project_base, refuse_missing_base};

#[test]
fn register_repo_clones_the_remote_into_a_bare_cache() {
    let fx = Fixture::new();
    let url = fx.remote("frontend");

    let key = fx.register(&url);

    assert_eq!(key, "frontend");
    assert_eq!(fx.project().repos["frontend"].url, url);
    let cache = fx.cache_dir("frontend");
    assert_eq!(git(&cache, &["rev-parse", "--is-bare-repository"]), "true");
    assert_eq!(
        head(&cache, "refs/remotes/origin/main"),
        head(&fx.remote_dir("frontend"), "main")
    );
    // Remote branches must not be copied as local ones: local branches belong to workspaces.
    assert_eq!(git(&cache, &["branch", "--list"]), "");
}

#[test]
fn register_repo_with_unreachable_url_registers_nothing() {
    let fx = Fixture::new();
    let url = fx.remote_dir("missing").display().to_string();

    let err = register_repo(
        &fx.registry(),
        PROJECT,
        &NewRepo {
            url: &url,
            ..Default::default()
        },
        refuse_missing_base,
        keep_project_base,
    )
    .unwrap_err();

    assert!(matches!(err, Error::CommandFailed { .. }), "{err:?}");
    assert!(fx.project().repos.is_empty());
    let leftovers: Vec<_> = fs::read_dir(fx.cache_dir("missing").parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn register_repo_rejects_a_duplicate_key_and_keeps_the_first_cache() {
    let fx = Fixture::new();
    let first = fx.remote("frontend");
    let second = fx.remote("other/frontend");
    fx.register(&first);

    let err = register_repo(
        &fx.registry(),
        PROJECT,
        &NewRepo {
            url: &second,
            ..Default::default()
        },
        refuse_missing_base,
        keep_project_base,
    )
    .unwrap_err();

    assert!(matches!(err, Error::DuplicateRepo { .. }), "{err:?}");
    assert_eq!(
        git(&fx.cache_dir("frontend"), &["remote", "get-url", "origin"]),
        first
    );
}

#[test]
fn a_cancelled_base_question_registers_nothing_and_deletes_the_clone() {
    let fx = Fixture::new();
    let url = fx.remote("frontend");

    let err = register_repo(
        &fx.registry(),
        PROJECT,
        &NewRepo {
            url: &url,
            ..Default::default()
        },
        refuse_missing_base,
        |_, _| Err(Error::Cancelled),
    )
    .unwrap_err();

    assert!(matches!(err, Error::Cancelled), "{err:?}");
    assert!(fx.project().repos.is_empty());
    assert!(!fx.cache_dir("frontend").exists());
}

#[test]
fn a_cancelled_confirmation_registers_nothing() {
    let fx = Fixture::new();
    let url = fx.remote("frontend");

    let err = register_repo(
        &fx.registry(),
        PROJECT,
        &NewRepo {
            url: &url,
            base: Some("missing"),
            ..Default::default()
        },
        |_, _| Err(Error::Cancelled),
        keep_project_base,
    )
    .unwrap_err();

    assert!(matches!(err, Error::Cancelled), "{err:?}");
    assert!(fx.project().repos.is_empty());
    assert!(!fx.cache_dir("frontend").exists());
}

#[test]
fn fetch_repos_brings_new_commits_into_every_cache() {
    let fx = Fixture::new();
    for name in ["frontend", "backend"] {
        fx.register(&fx.remote(name));
        commit_on(&fx.remote_dir(name), "main", "second");
    }

    let report = fetch_repos(&fx.home(), &fx.project());

    let keys: Vec<_> = report.iter().map(|repo| repo.key.as_str()).collect();
    assert_eq!(keys, ["frontend", "backend"]);
    for repo in &report {
        assert_eq!(*repo.result.as_ref().unwrap(), FetchOutcome::Fetched);
        assert_eq!(
            head(&fx.cache_dir(&repo.key), "refs/remotes/origin/main"),
            head(&fx.remote_dir(&repo.key), "main")
        );
    }
}

#[test]
fn fetch_repos_clones_a_missing_cache() {
    let fx = Fixture::new();
    register_repo(
        &fx.registry(),
        PROJECT,
        &NewRepo {
            url: &fx.remote("frontend"),
            ..Default::default()
        },
        refuse_missing_base,
        keep_project_base,
    )
    .unwrap();
    fs::remove_dir_all(fx.cache_dir("frontend")).unwrap();

    let report = fetch_repos(&fx.home(), &fx.project());

    assert_eq!(*report[0].result.as_ref().unwrap(), FetchOutcome::Cloned);
    assert!(fx.cache_dir("frontend").is_dir());
}

#[test]
fn fetch_repos_continues_after_a_failing_repo() {
    let fx = Fixture::new();
    for name in ["frontend", "backend"] {
        fx.register(&fx.remote(name));
    }
    fs::remove_dir_all(fx.remote_dir("frontend")).unwrap();
    commit_on(&fx.remote_dir("backend"), "main", "second");

    let report = fetch_repos(&fx.home(), &fx.project());

    assert!(report[0].result.is_err());
    report[1].result.as_ref().unwrap();
    assert_eq!(
        head(&fx.cache_dir("backend"), "refs/remotes/origin/main"),
        head(&fx.remote_dir("backend"), "main")
    );
}

#[test]
fn fetch_repos_follows_a_url_changed_in_the_project_file() {
    let fx = Fixture::new();
    let old = fx.remote("old");
    let new = fx.remote("new");
    commit_on(&fx.remote_dir("new"), "main", "only in new");
    register_repo(
        &fx.registry(),
        PROJECT,
        &NewRepo {
            url: &old,
            key: Some("app"),
            ..Default::default()
        },
        refuse_missing_base,
        keep_project_base,
    )
    .unwrap();
    fx.registry()
        .update_project(PROJECT, |project| {
            project.repos["app"].url = new.clone();
            Ok(())
        })
        .unwrap();

    let report = fetch_repos(&fx.home(), &fx.project());

    report[0].result.as_ref().unwrap();
    assert_eq!(
        head(&fx.cache_dir("app"), "refs/remotes/origin/main"),
        head(&fx.remote_dir("new"), "main")
    );
}

#[test]
fn unregister_repo_removes_the_entry_and_the_cache() {
    let fx = Fixture::new();
    register_repo(
        &fx.registry(),
        PROJECT,
        &NewRepo {
            url: &fx.remote("frontend"),
            ..Default::default()
        },
        refuse_missing_base,
        keep_project_base,
    )
    .unwrap();

    let key = unregister_repo(&fx.registry(), PROJECT, "frontend").unwrap();

    assert_eq!(key, "frontend");
    assert!(fx.project().repos.is_empty());
    assert!(!fx.cache_dir("frontend").exists());
    assert!(!fx.cache_dir("frontend").with_extension("lock").exists());
}

#[test]
fn unregister_repo_used_by_a_workspace_is_refused() {
    let fx = Fixture::new();
    register_repo(
        &fx.registry(),
        PROJECT,
        &NewRepo {
            url: &fx.remote("frontend"),
            ..Default::default()
        },
        refuse_missing_base,
        keep_project_base,
    )
    .unwrap();
    create_workspace(
        &fx.registry(),
        PROJECT,
        "feat/login",
        &Placement::default(),
        false,
    )
    .unwrap();

    let err = unregister_repo(&fx.registry(), PROJECT, "frontend").unwrap_err();

    assert!(
        matches!(&err, Error::RepoInUse { workspaces, .. } if workspaces == &["feat-login"]),
        "{err:?}"
    );
    assert!(fx.project().repos.contains_key("frontend"));
    assert!(fx.cache_dir("frontend").is_dir());
}

#[test]
fn unregister_repo_that_is_not_registered_fails() {
    let fx = Fixture::new();

    let err = unregister_repo(&fx.registry(), PROJECT, "frontend").unwrap_err();

    assert!(matches!(err, Error::RepoNotFound(_)), "{err:?}");
}

#[test]
fn register_repo_stores_the_alias_and_unregister_repo_accepts_it() {
    let fx = Fixture::new();
    let url = fx.remote("DeepTreeDashboard");

    register_repo(
        &fx.registry(),
        PROJECT,
        &NewRepo {
            url: &url,
            alias: Some("frontend"),
            ..Default::default()
        },
        refuse_missing_base,
        keep_project_base,
    )
    .unwrap();
    assert_eq!(
        fx.project().repos["DeepTreeDashboard"].alias.as_deref(),
        Some("frontend")
    );

    let key = unregister_repo(&fx.registry(), PROJECT, "frontend").unwrap();
    assert_eq!(key, "DeepTreeDashboard");
    assert!(fx.project().repos.is_empty());
    assert!(!fx.cache_dir("DeepTreeDashboard").exists());
}

#[test]
fn register_repo_checks_the_alias_before_cloning() {
    let fx = Fixture::new();
    register_repo(
        &fx.registry(),
        PROJECT,
        &NewRepo {
            url: &fx.remote("frontend"),
            ..Default::default()
        },
        refuse_missing_base,
        keep_project_base,
    )
    .unwrap();
    let url = fx.remote("backend");

    let err = register_repo(
        &fx.registry(),
        PROJECT,
        &NewRepo {
            url: &url,
            alias: Some("frontend"),
            ..Default::default()
        },
        refuse_missing_base,
        keep_project_base,
    )
    .unwrap_err();

    assert!(matches!(err, Error::DuplicateAlias { .. }), "{err:?}");
    assert!(!fx.cache_dir("backend").exists());
}

#[test]
fn register_repo_asks_before_using_a_base_missing_on_the_remote() {
    let fx = Fixture::new();
    let url = fx.remote("frontend");
    let repo = NewRepo {
        url: &url,
        base: Some("develop"),
        ..Default::default()
    };
    let mut asked = Vec::new();

    let err = register_repo(
        &fx.registry(),
        PROJECT,
        &repo,
        |key, base| {
            asked.push((key.to_string(), base.to_string()));
            Ok(false)
        },
        keep_project_base,
    )
    .unwrap_err();

    assert_eq!(asked, [("frontend".to_string(), "develop".to_string())]);
    assert!(
        matches!(&err, Error::BaseNotFound { repo, base } if repo == "frontend" && base == "develop"),
        "{err:?}"
    );
    assert!(fx.project().repos.is_empty());
    assert!(!fx.cache_dir("frontend").exists());
    assert!(!fx.cache_dir("frontend").with_extension("lock").exists());

    register_repo(
        &fx.registry(),
        PROJECT,
        &repo,
        |_, _| Ok(true),
        keep_project_base,
    )
    .unwrap();
    assert_eq!(
        fx.project().repos["frontend"].base.as_deref(),
        Some("develop")
    );
}

#[test]
fn register_repo_does_not_ask_when_the_base_exists() {
    let fx = Fixture::new();
    let url = fx.remote("frontend");
    let repo = NewRepo {
        url: &url,
        ..Default::default()
    };

    register_repo(
        &fx.registry(),
        PROJECT,
        &repo,
        |_, _| panic!("the base exists: nothing to ask"),
        keep_project_base,
    )
    .unwrap();
}

#[test]
fn register_repo_clears_the_leftovers_of_an_interrupted_clone() {
    let fx = Fixture::new();
    let caches = fx.cache_dir("frontend").parent().unwrap().to_path_buf();
    let leftover = caches.join("frontend.tmp-4242");
    let unrelated = caches.join("frontend.tmp-4242.git");
    std::fs::create_dir_all(leftover.join("objects")).unwrap();
    std::fs::create_dir_all(&unrelated).unwrap();

    fx.register(&fx.remote("frontend"));

    assert!(!leftover.exists());
    assert!(unrelated.is_dir());
    assert!(fx.cache_dir("frontend").is_dir());
}

#[test]
fn update_repo_changes_the_alias_without_touching_the_network() {
    let fx = Fixture::new();
    fx.register(&fx.remote("frontend"));
    fs::remove_dir_all(fx.remote_dir("frontend")).unwrap();
    let set = RepoChanges {
        alias: Some(Some("web")),
        ..Default::default()
    };
    let clear = RepoChanges {
        alias: Some(None),
        ..Default::default()
    };

    let key = update_repo(
        &fx.registry(),
        PROJECT,
        "frontend",
        &set,
        refuse_missing_base,
    )
    .unwrap();
    assert_eq!(key, "frontend");
    assert_eq!(fx.project().repos["frontend"].alias.as_deref(), Some("web"));

    update_repo(&fx.registry(), PROJECT, "web", &clear, refuse_missing_base).unwrap();
    assert_eq!(fx.project().repos["frontend"].alias, None);
}

#[test]
fn update_repo_asks_before_using_a_base_missing_on_the_remote() {
    let fx = Fixture::new();
    fx.register(&fx.remote("frontend"));
    // Pushed after the clone: only a fetch can see it.
    commit_on(&fx.remote_dir("frontend"), "develop", "on develop");
    let to = |base| RepoChanges {
        base: Some(base),
        ..Default::default()
    };
    let mut asked = Vec::new();

    update_repo(
        &fx.registry(),
        PROJECT,
        "frontend",
        &to(Some("develop")),
        refuse_missing_base,
    )
    .unwrap();
    assert_eq!(
        fx.project().repos["frontend"].base.as_deref(),
        Some("develop")
    );

    let err = update_repo(
        &fx.registry(),
        PROJECT,
        "frontend",
        &to(Some("nope")),
        |key, base| {
            asked.push((key.to_string(), base.to_string()));
            Ok(false)
        },
    )
    .unwrap_err();
    assert_eq!(asked, [("frontend".to_string(), "nope".to_string())]);
    assert!(matches!(err, Error::BaseNotFound { .. }), "{err:?}");
    assert_eq!(
        fx.project().repos["frontend"].base.as_deref(),
        Some("develop")
    );

    update_repo(
        &fx.registry(),
        PROJECT,
        "frontend",
        &to(Some("nope")),
        |_, _| Ok(true),
    )
    .unwrap();
    assert_eq!(fx.project().repos["frontend"].base.as_deref(), Some("nope"));
    update_repo(
        &fx.registry(),
        PROJECT,
        "frontend",
        &to(None),
        refuse_missing_base,
    )
    .unwrap();
    assert_eq!(fx.project().repos["frontend"].base, None);
}

#[test]
fn update_repo_points_the_cache_to_a_new_url() {
    let fx = Fixture::new();
    let old = fx.remote("old");
    let new = fx.remote("new");
    commit_on(&fx.remote_dir("new"), "main", "only in new");
    register_repo(
        &fx.registry(),
        PROJECT,
        &NewRepo {
            url: &old,
            key: Some("app"),
            ..Default::default()
        },
        refuse_missing_base,
        keep_project_base,
    )
    .unwrap();
    let to = |url| RepoChanges {
        url: Some(url),
        ..Default::default()
    };

    update_repo(
        &fx.registry(),
        PROJECT,
        "app",
        &to(&new),
        refuse_missing_base,
    )
    .unwrap();

    assert_eq!(fx.project().repos["app"].url, new);
    assert_eq!(
        head(&fx.cache_dir("app"), "refs/remotes/origin/main"),
        head(&fx.remote_dir("new"), "main")
    );

    let unreachable = fx.remote_dir("gone").display().to_string();
    let err = update_repo(
        &fx.registry(),
        PROJECT,
        "app",
        &to(&unreachable),
        refuse_missing_base,
    )
    .unwrap_err();
    assert!(matches!(err, Error::CommandFailed { .. }), "{err:?}");
    assert_eq!(fx.project().repos["app"].url, new);
    assert_eq!(
        git(&fx.cache_dir("app"), &["remote", "get-url", "origin"]),
        new
    );
}

#[test]
fn register_repo_lets_the_caller_choose_the_base_among_the_branches_of_the_remote() {
    let fx = Fixture::new();
    let url = fx.remote("frontend");
    git(&fx.remote_dir("frontend"), &["branch", "staging"]);
    let repo = NewRepo {
        url: &url,
        ..Default::default()
    };
    let mut offered = Vec::new();

    register_repo(
        &fx.registry(),
        PROJECT,
        &repo,
        refuse_missing_base,
        |key, branches| {
            assert_eq!(key, "frontend");
            assert_eq!(branches.default.as_deref(), Some("main"));
            offered = branches.newest_first.clone();
            Ok(Some("staging".to_string()))
        },
    )
    .unwrap();

    offered.sort();
    assert_eq!(offered, ["main", "staging"]);
    assert_eq!(
        fx.project().repos["frontend"].base.as_deref(),
        Some("staging")
    );
}

#[test]
fn register_repo_offers_no_choice_when_the_base_is_given() {
    let fx = Fixture::new();
    let url = fx.remote("frontend");
    let repo = NewRepo {
        url: &url,
        base: Some("main"),
        ..Default::default()
    };

    register_repo(
        &fx.registry(),
        PROJECT,
        &repo,
        refuse_missing_base,
        |_, _| panic!("the base is given: nothing to choose"),
    )
    .unwrap();
}

#[test]
fn register_repo_with_a_chosen_base_that_is_not_a_branch_name_registers_nothing() {
    let fx = Fixture::new();
    let url = fx.remote("frontend");
    let repo = NewRepo {
        url: &url,
        ..Default::default()
    };

    let err = register_repo(
        &fx.registry(),
        PROJECT,
        &repo,
        refuse_missing_base,
        |_, _| Ok(Some("not a branch".to_string())),
    )
    .unwrap_err();

    assert!(matches!(err, Error::InvalidName { .. }), "{err:?}");
    assert!(fx.project().repos.is_empty());
    assert!(!fx.cache_dir("frontend").exists());
}

#[test]
fn the_run_command_of_a_repo_can_be_set_for_one_workspace() {
    let fx = Fixture::new();
    fx.register(&fx.remote("frontend"));
    fx.registry()
        .update_project(PROJECT, |project| project.set_alias("frontend", "web"))
        .unwrap();
    let run = |workspace: &str| {
        fx.project()
            .effective_run("frontend", workspace)
            .map(str::to_string)
    };
    let set_run = |name: &str, command| {
        let changes = WorkspaceRepoChanges {
            run: Some(command),
            ..Default::default()
        };
        update_workspace_repo(&fx.registry(), PROJECT, name, "feat/login", &changes)
    };

    let key = set_run("web", Some("npm run dev")).unwrap();
    assert_eq!(key, "frontend");
    assert_eq!(run("feat-login").as_deref(), Some("npm run dev"));
    assert_eq!(run("feat-other"), None);

    set_run("web", None).unwrap();
    assert_eq!(run("feat-login"), None);

    let err = set_run("nope", Some("x")).unwrap_err();
    assert!(matches!(err, Error::RepoNotFound(_)), "{err:?}");
}

fn env_of(fx: &Fixture, workspace: &str) -> Vec<(String, String)> {
    fx.project()
        .effective_env("frontend", workspace)
        .into_iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

fn pairs(values: &[(&str, &str)]) -> Vec<(String, String)> {
    values
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

#[test]
fn update_repo_sets_and_removes_env() {
    let fx = Fixture::new();
    fx.register(&fx.remote("frontend"));
    let update = |env: &[(&str, Option<&str>)]| {
        let changes = RepoChanges {
            env,
            ..Default::default()
        };
        update_repo(&fx.registry(), PROJECT, "frontend", &changes, |_, _| {
            Ok(false)
        })
    };

    update(&[("PORT", Some("3000")), ("URL", Some("http://x/?a=b"))]).unwrap();
    assert_eq!(
        env_of(&fx, "any"),
        pairs(&[("PORT", "3000"), ("URL", "http://x/?a=b")])
    );

    update(&[("URL", None)]).unwrap();
    assert_eq!(env_of(&fx, "any"), pairs(&[("PORT", "3000")]));
}

#[test]
fn update_workspace_repo_changes_run_and_env_of_one_workspace() {
    let fx = Fixture::new();
    fx.register(&fx.remote("frontend"));
    fx.registry()
        .update_project(PROJECT, |project| {
            project.set_repo_env("frontend", "PORT", Some("3000"))
        })
        .unwrap();
    let update = |changes: &WorkspaceRepoChanges| {
        update_workspace_repo(&fx.registry(), PROJECT, "frontend", "feat/login", changes)
    };

    update(&WorkspaceRepoChanges {
        run: Some(Some("npm run dev")),
        env: &[("PORT", Some("3001"))],
    })
    .unwrap();
    assert_eq!(env_of(&fx, "feat-login"), pairs(&[("PORT", "3001")]));
    assert_eq!(env_of(&fx, "feat-other"), pairs(&[("PORT", "3000")]));
    assert_eq!(
        fx.project().effective_run("frontend", "feat-login"),
        Some("npm run dev")
    );

    update(&WorkspaceRepoChanges {
        run: Some(None),
        env: &[("PORT", None)],
    })
    .unwrap();
    assert_eq!(env_of(&fx, "feat-login"), pairs(&[("PORT", "3000")]));
    assert!(fx.project().workspaces.is_empty());
}

#[test]
fn a_name_both_set_and_removed_is_refused() {
    let fx = Fixture::new();
    fx.register(&fx.remote("frontend"));
    let env: &[(&str, Option<&str>)] = &[("PORT", Some("1")), ("PORT", None)];
    let before = fx.project();

    let errors = [
        update_repo(
            &fx.registry(),
            PROJECT,
            "frontend",
            &RepoChanges {
                env,
                ..Default::default()
            },
            |_, _| Ok(false),
        )
        .unwrap_err(),
        update_workspace_repo(
            &fx.registry(),
            PROJECT,
            "frontend",
            "feat/login",
            &WorkspaceRepoChanges {
                env,
                ..Default::default()
            },
        )
        .unwrap_err(),
    ];

    for error in errors {
        assert!(
            matches!(&error, Error::InvalidEnv { name, reason, .. }
                if name == "PORT" && *reason == "is both set and removed"),
            "{error:?}"
        );
    }
    assert_eq!(fx.project(), before);
}

fn update_logs(fx: &Fixture, logs: &[(&str, bool)]) -> octotask_core::Result<String> {
    let changes = RepoChanges {
        logs,
        ..Default::default()
    };
    update_repo(&fx.registry(), PROJECT, "frontend", &changes, |_, _| {
        Ok(false)
    })
}

#[test]
fn update_repo_adds_and_removes_log_paths() {
    let fx = Fixture::new();
    fx.register(&fx.remote("frontend"));

    update_logs(&fx, &[("logs", true), ("server.log", true)]).unwrap();
    assert_eq!(fx.project().repos["frontend"].logs, ["logs", "server.log"]);

    update_logs(&fx, &[("logs", false)]).unwrap();
    assert_eq!(fx.project().repos["frontend"].logs, ["server.log"]);
}

#[test]
fn a_log_path_both_added_and_removed_changes_nothing() {
    let fx = Fixture::new();
    fx.register(&fx.remote("frontend"));
    let before = fx.project();

    let error = update_logs(
        &fx,
        &[("server.log", true), ("logs", true), ("logs", false)],
    )
    .unwrap_err();

    assert!(
        matches!(&error, Error::InvalidLogPath { repo, path, reason }
            if repo == "frontend" && path == "logs" && *reason == "is both added and removed"),
        "{error:?}"
    );
    assert_eq!(fx.project(), before);
}

#[test]
fn update_repo_sets_and_removes_the_build_and_the_inputs_and_checks() {
    let fx = Fixture::new();
    fx.register(&fx.remote("frontend"));
    let update = |changes: &RepoChanges| {
        update_repo(&fx.registry(), PROJECT, "frontend", changes, |_, _| {
            Ok(false)
        })
    };

    update(&RepoChanges {
        setup: Some(Some("npm ci")),
        setup_inputs: Some(Some(&["package-lock.json"])),
        setup_check: Some(Some("test -d node_modules")),
        build: Some(Some("npm run build")),
        build_inputs: Some(Some(&[".", ".env"])),
        build_check: Some(Some("test -f .next/BUILD_ID")),
        ..Default::default()
    })
    .unwrap();
    let repo = &fx.project().repos["frontend"];
    assert_eq!(repo.setup_inputs, ["package-lock.json"]);
    assert_eq!(repo.setup_check.as_deref(), Some("test -d node_modules"));
    assert_eq!(repo.build.as_deref(), Some("npm run build"));
    assert_eq!(repo.build_inputs, [".", ".env"]);
    assert_eq!(repo.build_check.as_deref(), Some("test -f .next/BUILD_ID"));

    update(&RepoChanges {
        setup: Some(None),
        build_inputs: Some(None),
        build_check: Some(None),
        ..Default::default()
    })
    .unwrap();
    let repo = &fx.project().repos["frontend"];
    assert_eq!(repo.setup, None);
    assert!(repo.setup_inputs.is_empty());
    assert_eq!(repo.setup_check, None);
    assert_eq!(repo.build.as_deref(), Some("npm run build"));
    assert!(repo.build_inputs.is_empty());
    assert_eq!(repo.build_check, None);
}

#[test]
fn update_repo_refuses_inputs_without_their_command_and_changes_nothing() {
    let fx = Fixture::new();
    fx.register(&fx.remote("frontend"));
    let before = fx.project();

    let changes = RepoChanges {
        setup: Some(Some("npm ci")),
        build_inputs: Some(Some(&["."])),
        ..Default::default()
    };
    let error = update_repo(&fx.registry(), PROJECT, "frontend", &changes, |_, _| {
        Ok(false)
    })
    .unwrap_err();

    assert!(
        matches!(&error, Error::MissingCommand { repo, setting, command }
            if repo == "frontend" && *setting == "build_inputs" && *command == "build"),
        "{error:?}"
    );
    assert_eq!(fx.project(), before);
}

#[test]
fn check_remote_branch_sees_what_was_pushed_since_the_last_fetch() {
    let fx = Fixture::new();
    fx.register(&fx.remote("backend"));
    super::commit_on(&fx.remote_dir("backend"), "feat/login", "a teammate's work");
    let check = |branch: &str| {
        octotask_core::check_remote_branch(&fx.home(), &fx.project(), "backend", branch)
    };

    check("feat/login").unwrap();
    let missing = check("feat/nope").unwrap_err();
    let invalid = check("bad name").unwrap_err();

    assert!(
        matches!(&missing, Error::BranchNotOnRemote { repo, branch }
            if repo == "backend" && branch == "feat/nope"),
        "{missing:?}"
    );
    assert!(matches!(invalid, Error::InvalidName { .. }), "{invalid:?}");
}
