use std::collections::HashMap;
use std::fs;
use std::path::Path;

use octotask_core::{
    Placement, SessionWorkspace, create_workspace, remember_session, remove_project,
    remove_workspace, review_workspace, session_workspace,
};

use super::{Fixture, PROJECT, git};

fn workspace(project: &str, branch: &str) -> SessionWorkspace {
    SessionWorkspace {
        project: project.to_string(),
        branch: branch.to_string(),
    }
}

fn create(fx: &Fixture, branch: &str) {
    create_workspace(
        &fx.registry(),
        PROJECT,
        branch,
        &Placement::default(),
        false,
    )
    .unwrap();
}

#[test]
fn a_session_has_the_last_workspace_remembered_for_it() {
    let fx = Fixture::new();
    let home = fx.home();
    remember_session(&home, "s1", &workspace(PROJECT, "feat/a")).unwrap();
    remember_session(&home, "s1", &workspace(PROJECT, "feat/b")).unwrap();

    let of = |session| session_workspace(&home, Some(session), None).unwrap();

    assert_eq!(of("s1"), Some(workspace(PROJECT, "feat/b")));
    assert_eq!(of("s2"), None);
}

#[test]
fn a_remembered_workspace_comes_before_the_one_of_the_folder() {
    let fx = Fixture::new();
    fx.register(&fx.remote("frontend"));
    create(&fx, "feat/here");
    let here = fx.workspace_dir("feat-here");
    remember_session(&fx.home(), "s1", &workspace(PROJECT, "feat/there")).unwrap();

    let of = |session| session_workspace(&fx.home(), Some(session), Some(&here)).unwrap();

    assert_eq!(of("s1"), Some(workspace(PROJECT, "feat/there")));
    assert_eq!(of("s2"), Some(workspace(PROJECT, "feat/here")));
}

#[test]
fn the_folder_gives_the_branch_that_names_the_workspace() {
    let fx = Fixture::new();
    fx.register(&fx.remote("backend"));
    fx.register(&fx.remote("frontend"));
    create(&fx, "feat/login");
    let root = fx.workspace_dir("feat-login");
    let of = |dir: &Path| session_workspace(&fx.home(), None, Some(dir)).unwrap();

    // One checkout is on a branch of its own, as in a review.
    git(
        &root.join("backend"),
        &["checkout", "--quiet", "-b", "other"],
    );
    assert_eq!(
        of(&root.join("backend")),
        Some(workspace(PROJECT, "feat/login"))
    );

    // No checkout says the branch: the name of the workspace stands for it.
    git(&root.join("frontend"), &["checkout", "--quiet", "--detach"]);
    assert_eq!(of(&root), Some(workspace(PROJECT, "feat-login")));
    assert_eq!(of(fx.tmp.path()), None);
}

#[test]
fn the_folder_of_a_review_gives_its_branch_when_no_checkout_is_on_it() {
    let fx = Fixture::new();
    let remote = fx.remote("backend");
    git(&fx.remote_dir("backend"), &["branch", "feat/login"]);
    fx.register(&remote);
    review_workspace(
        &fx.registry(),
        PROJECT,
        "review/login",
        &HashMap::from([("backend".to_string(), "feat/login".to_string())]),
        &Placement::default(),
        false,
    )
    .unwrap();
    let dir = fx.workspace_dir("review-login");

    let found = session_workspace(&fx.home(), None, Some(&dir)).unwrap();

    assert_eq!(found, Some(workspace(PROJECT, "review/login")));
}

#[test]
fn removing_a_workspace_or_its_project_forgets_its_sessions() {
    let fx = Fixture::new();
    fx.register(&fx.remote("frontend"));
    create(&fx, "feat/a");
    let home = fx.home();
    remember_session(&home, "s1", &workspace(PROJECT, "feat/a")).unwrap();
    remember_session(&home, "s2", &workspace(PROJECT, "feat/b")).unwrap();
    remember_session(&home, "s3", &workspace("other", "feat/a")).unwrap();
    fs::write(home.sessions_dir().join("broken.json"), "{").unwrap();
    let of = |session| session_workspace(&home, Some(session), None).unwrap();

    remove_workspace(&fx.registry(), PROJECT, "feat/a", false).unwrap();
    assert_eq!(of("s1"), None);
    assert!(of("s2").is_some());

    remove_project(&fx.registry(), PROJECT, false).unwrap();
    assert_eq!(of("s2"), None);
    assert_eq!(of("s3"), Some(workspace("other", "feat/a")));
}
