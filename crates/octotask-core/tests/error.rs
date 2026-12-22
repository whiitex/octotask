//! Tests for `src/error.rs`: what an error is for a program, next to its message for people.

use std::path::PathBuf;

use octotask_core::{Error, ErrorKind};
use serde_json::json;

#[test]
fn an_error_is_a_document_with_its_code_its_message_and_what_it_carries() {
    let error = Error::WorkspaceHasWork {
        name: "feat-login".to_string(),
        reasons: vec!["backend: uncommitted changes".to_string()],
    };

    assert_eq!(error.code(), "workspace_has_work");
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        json!({
            "code": "workspace_has_work",
            "message": error.to_string(),
            "workspace": "feat-login",
            "reasons": ["backend: uncommitted changes"],
        })
    );
}

#[test]
fn an_error_says_the_branch_of_a_workspace_and_carries_its_name() {
    let error = Error::ProjectInUse {
        project: "deeptree".to_string(),
        workspaces: vec!["feat/login".to_string()],
    };

    let document = serde_json::to_value(&error).unwrap();

    assert!(error.to_string().contains("workspaces: feat/login\n"));
    assert_eq!(document["workspaces"], json!(["feat-login"]));
}

#[test]
fn an_error_with_one_value_names_it() {
    let error = Error::RepoNotFound("backend".to_string());

    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        json!({
            "code": "repo_not_found",
            "message": "repo `backend` is not registered",
            "repo": "backend",
        })
    );
}

#[test]
fn an_error_that_carries_nothing_has_only_its_code_and_message() {
    let error = serde_json::to_value(Error::NoDefaultProject).unwrap();

    let names: Vec<&String> = error.as_object().unwrap().keys().collect();
    assert_eq!(names, ["code", "message"]);
    assert_eq!(error["code"], "no_default_project");
}

#[test]
fn a_path_is_written_as_text() {
    let error = Error::WorkspaceExists {
        name: "feat-login".to_string(),
        path: PathBuf::from("/home/workspaces/deeptree/feat-login"),
    };

    let document = serde_json::to_value(&error).unwrap();

    assert_eq!(document["path"], "/home/workspaces/deeptree/feat-login");
}

#[test]
fn a_workspace_without_runs_says_how_to_start_one() {
    let workspace = "feat-login".to_string();
    let no_runs = Error::NoRuns {
        workspace: workspace.clone(),
        repo: None,
    };
    let none_of_repo = Error::NoRuns {
        workspace,
        repo: Some("backend".to_string()),
    };

    assert_eq!(no_runs.kind(), ErrorKind::NotFound);
    assert_eq!(
        serde_json::to_value(&no_runs).unwrap(),
        json!({
            "code": "no_runs",
            "message": "workspace `feat-login` has no run: start one with `octok up`",
            "workspace": "feat-login",
            "repo": null,
        })
    );
    assert_eq!(
        serde_json::to_value(&none_of_repo).unwrap(),
        json!({
            "code": "no_runs",
            "message": "workspace `feat-login` has no run of repo `backend`: start one with `octok up`",
            "workspace": "feat-login",
            "repo": "backend",
        })
    );
}

#[test]
fn an_unknown_run_is_named() {
    let no_run = Error::RunNotFound {
        workspace: "feat-login".to_string(),
        run: "20261129-145742".to_string(),
        repo: None,
    };
    let not_of_repo = Error::RunNotFound {
        workspace: "feat-login".to_string(),
        run: "20261129-145742".to_string(),
        repo: Some("backend".to_string()),
    };

    assert_eq!(no_run.kind(), ErrorKind::NotFound);
    assert_eq!(
        serde_json::to_value(&no_run).unwrap(),
        json!({
            "code": "run_not_found",
            "message": "workspace `feat-login` has no run `20261129-145742`",
            "workspace": "feat-login",
            "run": "20261129-145742",
            "repo": null,
        })
    );
    assert_eq!(
        serde_json::to_value(&not_of_repo).unwrap(),
        json!({
            "code": "run_not_found",
            "message": "run `20261129-145742` of workspace `feat-login` did not start repo `backend`",
            "workspace": "feat-login",
            "run": "20261129-145742",
            "repo": "backend",
        })
    );
}

#[test]
fn an_unusable_log_path_names_the_repo_the_path_and_the_reason() {
    let error = Error::InvalidLogPath {
        repo: "backend".to_string(),
        path: "/var/log".to_string(),
        reason: "must be relative to the checkout",
    };

    assert_eq!(error.kind(), ErrorKind::Usage);
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        json!({
            "code": "invalid_log_path",
            "message": "invalid log path `/var/log` of repo `backend`: must be relative to the checkout",
            "repo": "backend",
            "path": "/var/log",
            "reason": "must be relative to the checkout",
        })
    );
}

#[test]
fn an_unusable_input_path_names_the_repo_the_path_and_the_reason() {
    let error = Error::InvalidInputPath {
        repo: "frontend".to_string(),
        path: "a,b".to_string(),
        reason: "must not contain `,`",
    };

    assert_eq!(error.kind(), ErrorKind::Usage);
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        json!({
            "code": "invalid_input_path",
            "message": "invalid input path `a,b` of repo `frontend`: must not contain `,`",
            "repo": "frontend",
            "path": "a,b",
            "reason": "must not contain `,`",
        })
    );
}

#[test]
fn a_setting_without_its_command_names_the_repo_the_setting_and_the_command() {
    let error = Error::MissingCommand {
        repo: "frontend".to_string(),
        setting: "build_inputs",
        command: "build",
    };

    assert_eq!(error.kind(), ErrorKind::Usage);
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        json!({
            "code": "missing_command",
            "message": "repo `frontend` has `build_inputs` but no `build` command: set one with `octok repo set frontend --build <command>`",
            "repo": "frontend",
            "setting": "build_inputs",
            "command": "build",
        })
    );
}

#[test]
fn forcing_a_step_no_repo_has_names_the_workspace_and_the_step() {
    let error = Error::NothingToForce {
        workspace: "feat-login".to_string(),
        step: "build",
    };

    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        json!({
            "code": "nothing_to_force",
            "message": "no repo to start in workspace `feat-login` has a `build` command for `--build`: set one with `octok repo set <repo> --build <command>`",
            "workspace": "feat-login",
            "step": "build",
        })
    );
}

#[test]
fn every_class_of_failure_has_its_errors() {
    let text = |value: &str| value.to_string();
    let classified = [
        (Error::InvalidUrl(text("x")), ErrorKind::Usage),
        (Error::NoDefaultProject, ErrorKind::Usage),
        (Error::RepoNotFound(text("x")), ErrorKind::NotFound),
        (Error::WorkspaceNotFound(text("x")), ErrorKind::NotFound),
        (Error::TopicNotFound(text("x")), ErrorKind::NotFound),
        (
            Error::WorkspaceHasWork {
                name: text("x"),
                reasons: Vec::new(),
            },
            ErrorKind::WorkAtRisk,
        ),
        (Error::ProjectExists(text("x")), ErrorKind::Conflict),
        (
            Error::RepoInUse {
                repo: text("x"),
                workspaces: Vec::new(),
            },
            ErrorKind::Conflict,
        ),
        (Error::ToolNotFound("git"), ErrorKind::Unreachable),
        (
            Error::Ssh {
                host: text("vm"),
                stderr: String::new(),
            },
            ErrorKind::Unreachable,
        ),
        (Error::NoHome, ErrorKind::Other),
    ];

    for (error, kind) in classified {
        assert_eq!(error.kind(), kind, "{error}");
    }
}

#[test]
fn cancelled_is_an_interrupted_error() {
    assert_eq!(Error::Cancelled.code(), "cancelled");
    assert_eq!(Error::Cancelled.kind(), ErrorKind::Interrupted);
}
