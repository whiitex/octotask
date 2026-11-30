use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use octotask_core::{Error, Location, copy_files, require_rsync};
use tempfile::TempDir;

use super::{FakeRemote, fake_remote_path, is_child, run_in_child};

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

#[test]
fn files_are_copied_with_their_relative_paths() {
    let tmp = TempDir::new().unwrap();
    let from = tmp.path().join("my checkout");
    write(&from.join("logs/tools/a b.log"), "call\n");
    write(&from.join("server.log"), "up\n");
    write(&from.join("logs/unlisted.log"), "no\n");
    let to = tmp.path().join("run/files");

    copy_files(
        &Location::Local,
        &from,
        "logs/tools/a b.log\0./server.log\0",
        &to,
    )
    .unwrap();

    assert_eq!(read(&to.join("logs/tools/a b.log")), "call\n");
    assert_eq!(read(&to.join("server.log")), "up\n");
    assert!(!to.join("logs/unlisted.log").exists());
}

#[test]
fn an_empty_list_copies_nothing() {
    let tmp = TempDir::new().unwrap();
    let to = tmp.path().join("files");

    copy_files(&Location::Local, tmp.path(), "", &to).unwrap();

    assert!(!to.exists());
}

#[test]
fn files_are_copied_from_another_machine() {
    if is_child() {
        let home = fake_remote_path(FakeRemote::HOME);
        let checkout = home.join("it's a \"checkout\" $HOME");
        write(&checkout.join("logs/a b.log"), "call\n");
        write(&checkout.join("-odd"), "odd\n");
        let vm = Location::remote("vm", &home).unwrap();
        let tmp = TempDir::new().unwrap();
        let to = tmp.path().join("files");

        copy_files(&vm, &checkout, "./logs/a b.log\0./-odd\0", &to).unwrap();

        assert_eq!(read(&to.join("logs/a b.log")), "call\n");
        assert_eq!(read(&to.join("-odd")), "odd\n");
        let ssh_log = read(&fake_remote_path(FakeRemote::LOG));
        for option in ["ControlMaster=auto", "BatchMode=yes"] {
            assert!(ssh_log.contains(option), "missing {option}: {ssh_log}");
        }
        return;
    }
    FakeRemote::new().run_in_child(module_path!(), "files_are_copied_from_another_machine");
}

#[test]
fn a_link_to_a_file_is_copied_as_its_content_from_another_machine() {
    if is_child() {
        let home = fake_remote_path(FakeRemote::HOME);
        let checkout = home.join("checkout");
        write(&home.join("outside.log"), "call\n");
        fs::create_dir_all(&checkout).unwrap();
        symlink(home.join("outside.log"), checkout.join("server.log")).unwrap();
        let vm = Location::remote("vm", &home).unwrap();
        let tmp = TempDir::new().unwrap();
        let to = tmp.path().join("files");

        copy_files(&vm, &checkout, "./server.log\0", &to).unwrap();

        let copied = to.join("server.log");
        assert!(fs::symlink_metadata(&copied).unwrap().is_file());
        assert_eq!(read(&copied), "call\n");
        return;
    }
    FakeRemote::new().run_in_child(
        module_path!(),
        "a_link_to_a_file_is_copied_as_its_content_from_another_machine",
    );
}

#[test]
fn a_file_that_vanished_during_the_copy_is_not_a_failure() {
    if is_child() {
        let tmp = TempDir::new().unwrap();
        let to = tmp.path().join("files");

        let vanished = copy_files(&Location::Local, tmp.path(), "vanished.log\0", &to);
        let failed = copy_files(&Location::Local, tmp.path(), "other.log\0", &to);

        vanished.unwrap();
        assert!(
            matches!(failed, Err(Error::CommandFailed { .. })),
            "{failed:?}"
        );
        return;
    }
    // rsync exits 24 when a file vanished while it copied: this one does for `vanished.log`.
    let bin = TempDir::new().unwrap();
    let fake = bin.path().join("rsync");
    fs::write(&fake, "#!/bin/sh\ngrep -q vanished && exit 24\nexit 23\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let mut path = OsString::from(bin.path());
    path.push(":");
    path.push(env::var_os("PATH").unwrap_or_default());
    run_in_child(
        module_path!(),
        "a_file_that_vanished_during_the_copy_is_not_a_failure",
        &[("PATH", &path)],
    );
}

#[test]
fn a_missing_rsync_is_tool_not_found() {
    if is_child() {
        let tmp = TempDir::new().unwrap();

        let required = require_rsync().unwrap_err();
        let copied = copy_files(&Location::Local, tmp.path(), "a.log\0", tmp.path()).unwrap_err();

        assert!(
            matches!(required, Error::ToolNotFound("rsync")),
            "{required:?}"
        );
        assert!(matches!(copied, Error::ToolNotFound("rsync")), "{copied:?}");
        return;
    }
    run_in_child(
        module_path!(),
        "a_missing_rsync_is_tool_not_found",
        &[("PATH", OsStr::new("/nonexistent"))],
    );
}
