use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use assert_cmd::prelude::*;
use predicates::prelude::*;
use rexpect::process::{Signal, WaitStatus};
use rexpect::session::{PtySession, spawn_command};
use tempfile::TempDir;

struct Env {
    dir: TempDir,
    remotes: TempDir,
    /// Another machine, reached as any host through the fake `ssh` of the core tests:
    /// a folder of this one.
    machine: TempDir,
}

impl Env {
    fn new() -> Self {
        let env = Self {
            dir: TempDir::new().unwrap(),
            remotes: TempDir::new().unwrap(),
            machine: TempDir::new().unwrap(),
        };
        let bin = env.machine_dir().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(env.machine_home()).unwrap();
        install(&bin, "ssh");
        install(&bin, "ssh-add");
        install(&bin, "gh");
        install_as(&bin, "editor", "code");
        install_as(&bin, "editor", "cursor");
        install(&bin, "wezterm");
        install(&bin, "osascript");
        env
    }

    /// An open pull request of `repo`, for the fake `gh` of the core tests.
    fn pull_request(&self, repo: &str, number: u64, branch: &str, from_fork: bool) {
        let pull_request = serde_json::json!({
            "number": number,
            "title": format!("Change {number}"),
            "headRefName": branch,
            "author": {"login": "alice"},
            "isCrossRepository": from_fork,
        });
        self.gh_file(repo, &format!("{number}.json"), &pull_request.to_string());
    }

    /// A file of the fake `gh` for `repo`: a pull request, or the `error` it fails with.
    fn gh_file(&self, repo: &str, name: &str, content: &str) {
        let dir = self.machine_file("pull requests").join(repo);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(name), content).unwrap();
    }

    /// A project whose backend has the pull request 12 for `feat/login` and whose agent
    /// has the branch `fix/prompt`. The frontend has neither.
    fn with_a_pull_request() -> Self {
        let env = Self::with_repos(&["frontend", "backend", "agent"]);
        commit_on_new_branch(&env.remote_dir("backend"), "feat/login", COMMIT_DATE);
        commit_on_new_branch(&env.remote_dir("agent"), "fix/prompt", COMMIT_DATE);
        env.pull_request("backend", 12, "feat/login", false);
        env
    }

    fn machine_dir(&self) -> PathBuf {
        self.machine.path().canonicalize().unwrap()
    }

    /// Home of the user on the other machine. The space and the quote make every path
    /// there need quoting.
    fn machine_home(&self) -> PathBuf {
        self.machine_dir().join("remote user's home")
    }

    /// The octok home on the other machine.
    fn machine_root(&self) -> PathBuf {
        self.machine_home().join(".octotask")
    }

    /// The location octok saves for the other machine reached as `host`.
    fn machine_location(&self, host: &str) -> String {
        format!("{host}:{}", self.machine_root().display())
    }

    fn machine_file(&self, name: &str) -> PathBuf {
        self.machine_dir().join(name)
    }

    /// The calls of the fake editors, each one as the editor and its arguments.
    fn editor_calls(&self) -> Vec<Vec<String>> {
        let log = fs::read_to_string(self.machine_file("editor.log")).unwrap_or_default();
        log.lines()
            .map(|line| line.split('\t').map(String::from).collect())
            .collect()
    }

    fn remote_dir(&self, name: &str) -> PathBuf {
        self.remotes.path().join(format!("{name}.git"))
    }

    fn remote_url(&self, name: &str) -> String {
        self.remote_dir(name).display().to_string()
    }

    /// Creates a local repo with one commit on `main`, to be used as a remote without network.
    fn remote(&self, name: &str) -> String {
        let dir = self.remote_dir(name);
        fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "--quiet", "--initial-branch", "main"]);
        commit(&dir, "init");
        self.remote_url(name)
    }

    /// Like `remote`, with one more branch at the same commit.
    fn remote_with_branch(&self, name: &str, branch: &str) -> String {
        let url = self.remote(name);
        git(&self.remote_dir(name), &["branch", branch]);
        url
    }

    /// A project named `deeptree` with one cloned repo per name.
    fn with_repos(names: &[&str]) -> Self {
        let env = Self::new();
        env.octok(&["project", "init", "deeptree", "--base", "main"])
            .assert()
            .success();
        for name in names {
            env.octok(&["repo", "add", &env.remote(name)])
                .assert()
                .success();
        }
        env
    }

    fn workspace_dir(&self, name: &str) -> PathBuf {
        self.dir.path().join("workspaces/deeptree").join(name)
    }

    fn stdout(&self, args: &[&str]) -> String {
        let out = self.octok(args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn octok(&self, args: &[&str]) -> Command {
        let mut path = OsString::from(self.machine_dir().join("bin"));
        path.push(":");
        path.push(env::var_os("PATH").unwrap_or_default());
        let mut cmd = Command::new(assert_cmd::cargo::cargo_bin!("octok"));
        cmd.env("OCTOTASK_HOME", self.dir.path())
            .env("PATH", path)
            .env("FAKE_SSH_HOME", self.machine_home())
            .env("FAKE_SSH_LOG", self.machine_file("ssh.log"))
            .env("FAKE_SSH_CONFIG", self.machine_file("ssh.config"))
            .env("FAKE_SSH_ADD_LOG", self.machine_file("ssh-add.log"))
            .env("FAKE_GH_DIR", self.machine_file("pull requests"))
            .env("FAKE_EDITOR_LOG", self.machine_file("editor.log"))
            .env("FAKE_EDITOR_ENV_LOG", self.machine_file("editor env.log"))
            .env("FAKE_WEZTERM_LOG", self.machine_file("wezterm.log"))
            .env("FAKE_OSASCRIPT_LOG", self.machine_file("osascript.log"))
            // Not the terminal of whoever runs the tests, where `octok up` would open panes.
            .env_remove("WEZTERM_PANE")
            .env_remove("TERM_PROGRAM")
            // Not the Claude Code session that may run the tests.
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .args(args);
        cmd
    }

    /// `octok` as Claude Code runs it in the session `session`.
    fn octok_in_session(&self, session: &str, args: &[&str]) -> Command {
        let mut cmd = self.octok(args);
        cmd.env("CLAUDE_CODE_SESSION_ID", session);
        cmd
    }

    /// What `octok statusline` prints for the session `session` whose folder is `dir`.
    fn statusline(&self, session: &str, dir: &Path) -> String {
        let input = serde_json::json!({"session_id": session, "cwd": dir, "version": "2.1.275"});
        let out = assert_cmd::Command::from_std(self.octok(&["statusline"]))
            .write_stdin(input.to_string())
            .assert()
            .success();
        String::from_utf8(out.get_output().stdout.clone()).unwrap()
    }

    fn json(&self, args: &[&str]) -> serde_json::Value {
        let out = self.octok(args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// The exit code of `octok`, and the one JSON document it must print on stdout.
    fn document(&self, args: &[&str]) -> (Option<i32>, serde_json::Value) {
        let out = self.octok(args).output().unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(stdout.lines().count(), 1, "one document: {stdout:?}");
        let document =
            serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("{error}: {stdout:?}"));
        (out.status.code(), document)
    }

    fn read(&self, relative_path: &str) -> String {
        fs::read_to_string(self.dir.path().join(relative_path)).unwrap()
    }

    /// Runs `octok` at a terminal without colours, where it asks for what the flags leave out.
    fn terminal(&self, args: &[&str]) -> PtySession {
        self.terminal_with(&[], args)
    }

    /// Runs `octok` at a terminal with `vars`, such as the ones of a terminal that opens panes.
    fn terminal_with(&self, vars: &[(&str, &str)], args: &[&str]) -> PtySession {
        let mut octok = self.terminal_command(args);
        octok.env("NO_COLOR", "1").envs(vars.iter().copied());
        spawn_command(octok, Some(TERMINAL_TIMEOUT_MS)).unwrap()
    }

    /// Runs `octok` at a terminal that shows colours.
    fn terminal_in_color(&self, args: &[&str]) -> PtySession {
        let mut octok = self.terminal_command(args);
        octok.env_remove("NO_COLOR");
        spawn_command(octok, Some(TERMINAL_TIMEOUT_MS)).unwrap()
    }

    /// Runs `octok` at a colour terminal where `program` waits 5 seconds on each call with `word`.
    fn terminal_with_slow(&self, program: &str, word: &str, args: &[&str]) -> PtySession {
        let octok = self.slow_command(program, word, args);
        spawn_command(octok, Some(TERMINAL_TIMEOUT_MS)).unwrap()
    }

    /// The command of `octok` in colour where `program` waits 5 seconds on each call with `word`.
    fn slow_command(&self, program: &str, word: &str, args: &[&str]) -> Command {
        let mut octok = self.terminal_command(args);
        let path = octok
            .get_envs()
            .find_map(|(name, value)| value.filter(|_| name == "PATH"))
            .unwrap()
            .to_owned();
        let slow_bin = self.machine_file("slow bin");
        write_slow(&slow_bin, program, word, &path);
        let mut slow_path = OsString::from(&slow_bin);
        slow_path.push(":");
        slow_path.push(path);
        octok.env("PATH", slow_path).env_remove("NO_COLOR");
        octok
    }

    /// Runs `octok` without colours at a terminal `columns` wide.
    fn terminal_sized(&self, columns: u16, args: &[&str]) -> PtySession {
        let mut sized = sized(columns, self.terminal_command(args));
        sized.env("NO_COLOR", "1");
        spawn_command(sized, Some(TERMINAL_TIMEOUT_MS)).unwrap()
    }

    fn terminal_command(&self, args: &[&str]) -> Command {
        let mut octok = self.octok(args);
        octok
            .env("HOME", self.terminal_home())
            .env("TERM", "xterm-256color")
            .env("LANG", "C.UTF-8");
        octok
    }

    /// The calls of the fake terminal program that logs to `name`, each split on its tabs.
    fn terminal_calls(&self, name: &str) -> Vec<Vec<String>> {
        let log = fs::read_to_string(self.machine_file(name)).unwrap_or_default();
        log.lines()
            .map(|line| line.split('\t').map(str::to_string).collect())
            .collect()
    }

    /// Home of the user at the terminal, so the tests never read the real `~/.ssh/config`.
    fn terminal_home(&self) -> PathBuf {
        self.machine_file("local home")
    }

    fn write_ssh_config(&self, text: &str) {
        let ssh_dir = self.terminal_home().join(".ssh");
        fs::create_dir_all(&ssh_dir).unwrap();
        fs::write(ssh_dir.join("config"), text).unwrap();
    }

    /// The other machine as `ssh -G` describes it, with one key file.
    fn describe_machine_to_ssh(&self) -> PathBuf {
        let key = self.machine_file("id_test");
        fs::write(&key, "a private key").unwrap();
        fs::write(
            self.machine_file("ssh.config"),
            format!(
                "hostname 10.0.0.5\nuser ubuntu\nport 2222\nidentityfile {}\n",
                key.display()
            ),
        )
        .unwrap();
        key
    }

    fn project_dir_entries(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.dir.path().join("projects"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

const COMMIT_DATE: &str = "2020-01-01T00:00:00Z";

const TERMINAL_TIMEOUT_MS: u64 = 20_000;

const UP: &str = "\x1b[A";
const DOWN: &str = "\x1b[B";
const ENTER: &str = "\r";
const SPACE: &str = " ";
const CTRL_C: &str = "\x03";

/// What follows the answer line of a question whose answer only opens another one: it is erased.
const ANSWER_ERASED: &str = "\x1b[?25h\x1b[1A\r\x1b[2K\x1b[1B\x1b[1A";

/// Types `text` and Enter once `octok` has asked `question`.
fn type_line(terminal: &mut PtySession, question: &str, text: &str) {
    expect(terminal, question);
    press(terminal, &[text, ENTER]);
}

/// Waits for `text` and returns what the terminal showed before it. rexpect reads each byte
/// as one char, so `text` is spelled that way and what it read is decoded back.
fn expect(terminal: &mut PtySession, text: &str) -> String {
    let as_read: String = text.bytes().map(char::from).collect();
    decode(&terminal.exp_string(&as_read).unwrap())
}

/// What rexpect read as one char per byte, back as UTF-8.
fn decode(read: &str) -> String {
    let bytes: Vec<u8> = read.chars().map(|c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Waits until the question that shows `text` is drawn to its last line, and a little more:
/// a key that comes before the prompt reads it would reach the terminal as a signal.
fn wait_for_the_whole_question(terminal: &mut PtySession, text: &str) {
    expect(terminal, text);
    terminal.exp_string("\n").unwrap();
    thread::sleep(Duration::from_millis(200));
}

/// Sends `keys` to the terminal, one after the other.
fn press(terminal: &mut PtySession, keys: &[&str]) {
    for key in keys {
        terminal.send(key).unwrap();
    }
    terminal.flush().unwrap();
}

/// The JSON document that ends what a terminal shows: git writes its progress before it.
fn last_document(printed: &str) -> serde_json::Value {
    let line = printed.lines().last().unwrap_or_default();
    serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {printed:?}"))
}

/// Waits for `octok` to end well and returns what it still printed.
fn finish(mut terminal: PtySession) -> String {
    let printed = decode(&terminal.exp_eof().unwrap());
    let status = terminal.process().wait().unwrap();
    assert!(
        matches!(status, WaitStatus::Exited(_, 0)),
        "{status:?}: {printed}"
    );
    printed
}

/// Runs plain `git`, independently of the binary under test, and returns its trimmed stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        // A fixed, old date: "2 seconds ago" would turn into "3 seconds ago" mid-test.
        .env("GIT_AUTHOR_DATE", COMMIT_DATE)
        .env("GIT_COMMITTER_DATE", COMMIT_DATE)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// A `PATH` with only these programs, linked one by one: a folder of the real `PATH` would bring `rsync` too.
fn path_with_only(env: &Env, programs: &[&str]) -> PathBuf {
    let bin = env.machine_file("only these programs");
    fs::create_dir_all(&bin).unwrap();
    for program in programs {
        let found = Command::new("sh")
            .args(["-c", "command -v \"$1\"", "sh", program])
            .output()
            .unwrap();
        let found = String::from_utf8(found.stdout).unwrap();
        symlink(found.trim_end(), bin.join(program)).unwrap();
    }
    bin
}

/// Links the fake program `program` of the core fixtures into `bin`.
fn install(bin: &Path, program: &str) {
    install_as(bin, program, program);
}

/// Links the fake program `fixture` of the core fixtures into `bin` as `name`.
/// A link and not a copy: Linux refuses to run a file that a process has open for writing
/// ("Text file busy"), and a test that forks in parallel holds a copy open for a moment.
fn install_as(bin: &Path, fixture: &str, name: &str) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../octotask-core/tests/fixtures")
        .join(fixture);
    symlink(fixture, bin.join(name)).unwrap();
}

/// An empty commit on a new `branch`, made at `date`.
fn commit_on_new_branch(dir: &Path, branch: &str, date: &str) {
    git(dir, &["checkout", "--quiet", "-b", branch]);
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=octok",
            "-c",
            "user.email=octok@example.com",
        ])
        .args(["-c", "commit.gpgsign=false", "commit", "--allow-empty"])
        .args(["--no-verify", "--quiet", "--message", branch])
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .status()
        .unwrap();
    assert!(status.success());
}

fn commit(dir: &Path, message: &str) {
    git(
        dir,
        &[
            "-c",
            "user.name=octok",
            "-c",
            "user.email=octok@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "--no-verify",
            "--quiet",
            "--message",
            message,
        ],
    );
}

#[test]
fn registered_repos_are_persisted_in_project_file() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "develop"])
        .assert()
        .success();
    env.octok(&[
        "repo",
        "add",
        &env.remote_with_branch("frontend", "develop"),
    ])
    .assert()
    .success();
    env.octok(&[
        "repo",
        "add",
        &env.remote("financial-agent"),
        "--name",
        "agent",
        "--base",
        "main",
    ])
    .assert()
    .success();

    let raw = fs::read_to_string(env.dir.path().join("projects/deeptree.yaml")).unwrap();
    assert!(raw.contains(&env.remote_url("frontend")), "{raw}");

    let ls = env.json(&["repo", "ls", "--json"]);
    assert_eq!(ls["schema"], 1);
    assert_eq!(ls["project"], "deeptree");
    assert_eq!(
        ls["repos"],
        serde_json::json!([
            {"key": "frontend", "alias": null, "url": env.remote_url("frontend"), "base": "develop", "location": "local", "logs": []},
            {"key": "agent", "alias": null, "url": env.remote_url("financial-agent"), "base": "main", "location": "local", "logs": []},
        ])
    );
}

#[test]
fn repo_commands_target_default_project_unless_overridden() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    env.octok(&["project", "init", "side", "--base", "main"])
        .assert()
        .success();
    env.octok(&["repo", "add", &env.remote("tool")])
        .assert()
        .success();
    env.octok(&["-p", "deeptree", "repo", "add", &env.remote("frontend")])
        .assert()
        .success();

    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"][0]["key"],
        "tool"
    );
    assert_eq!(
        env.json(&["repo", "ls", "-p", "deeptree", "--json"])["repos"][0]["key"],
        "frontend"
    );

    env.octok(&["project", "use", "deeptree"])
        .assert()
        .success();
    assert_eq!(env.json(&["repo", "ls", "--json"])["project"], "deeptree");
}

#[test]
fn project_init_announces_the_new_default() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    env.octok(&["project", "init", "side", "--base", "main"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "`side` is now the default project\n",
        ));
}

#[test]
fn project_rm_of_another_project_keeps_the_default() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    env.octok(&["project", "init", "side", "--base", "main"])
        .assert()
        .success();

    env.octok(&["project", "rm", "deeptree"])
        .assert()
        .success()
        .stdout("removed project `deeptree`\n");

    let ls = env.json(&["project", "ls", "--json"]);
    assert_eq!(ls["projects"], serde_json::json!(["side"]));
    assert_eq!(ls["default"], "side");

    assert_eq!(env.project_dir_entries(), ["side.yaml"]);
    assert!(env.read("config.yaml").contains("default_project: side"));
}

#[test]
fn project_rm_of_the_default_leaves_no_default() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    env.octok(&["project", "init", "side", "--base", "main"])
        .assert()
        .success();

    env.octok(&["project", "rm", "side"])
        .assert()
        .success()
        .stdout(
            "removed project `side`\n\
             no default project: choose one with `octok project use <name>`\n",
        );

    let ls = env.json(&["project", "ls", "--json"]);
    assert_eq!(ls["projects"], serde_json::json!(["deeptree"]));
    assert_eq!(ls["default"], serde_json::Value::Null);
    assert_eq!(env.project_dir_entries(), ["deeptree.yaml"]);
    assert!(!env.read("config.yaml").contains("default_project"));

    env.octok(&["repo", "ls"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("default project"));
    env.octok(&["project", "rm", "side"])
        .assert()
        .code(3)
        .stderr(predicate::str::contains("project `side` not found"));
}

#[test]
fn project_ls_reports_default() {
    let env = Env::new();
    env.octok(&["project", "init", "zeta", "--base", "main"])
        .assert()
        .success();
    env.octok(&["project", "init", "alpha", "--base", "main"])
        .assert()
        .success();
    let ls = env.json(&["project", "ls", "--json"]);
    assert_eq!(ls["schema"], 1);
    assert_eq!(ls["projects"], serde_json::json!(["alpha", "zeta"]));
    assert_eq!(ls["default"], "alpha");
}

#[test]
fn project_ls_text_marks_default() {
    let env = Env::new();
    env.octok(&["project", "ls"])
        .assert()
        .success()
        .stdout("no projects yet: create one with `octok project init <name>`\n");

    env.octok(&["project", "init", "zeta", "--base", "main"])
        .assert()
        .success();
    env.octok(&["project", "init", "alpha", "--base", "main"])
        .assert()
        .success();
    env.octok(&["project", "ls"])
        .assert()
        .success()
        .stdout("* alpha\n  zeta\n");
}

#[test]
fn project_show_prints_the_saved_config() {
    let env = Env::with_repos(&["api"]);
    env.octok(&[
        "repo",
        "set",
        "api",
        "--run",
        "uv run main.py",
        "--env",
        "PORT=9005",
    ])
    .assert()
    .success();
    let file = env.dir.path().join("projects/deeptree.yaml");
    let text = env.stdout(&["project", "show"]);
    assert!(
        text.contains(&format!("file: {}", file.display())),
        "{text}"
    );
    assert!(text.contains("run: uv run main.py"), "{text}");
    assert!(text.contains("PORT: \"9005\""), "{text}");

    let show = env.json(&["project", "show", "--json"]);
    assert_eq!(show["schema"], 1);
    assert_eq!(show["file"], file.to_str().unwrap());
    assert_eq!(show["config"]["name"], "deeptree");
    assert_eq!(show["config"]["repos"]["api"]["env"]["PORT"], "9005");
}

#[test]
fn project_show_reads_the_project_of_dash_p() {
    let env = Env::with_repos(&[]);
    env.octok(&["project", "init", "side", "--base", "develop"])
        .assert()
        .success();
    let show = env.json(&["project", "show", "-p", "deeptree", "--json"]);
    assert_eq!(show["config"]["name"], "deeptree");
    assert_eq!(show["config"]["base"], "main");
}

#[test]
fn project_set_port_saves_the_allowed_ports() {
    let env = Env::with_repos(&[]);
    env.octok(&[
        "project",
        "set",
        "--port",
        "backend=9005,9100-9110",
        "--port",
        "frontend",
    ])
    .assert()
    .success()
    .stdout(predicate::str::contains(
        "port `backend` of deeptree: 9005,9100-9110",
    ))
    .stdout(predicate::str::contains("port `frontend` of deeptree: any"));
    let show = env.json(&["project", "show", "--json"]);
    assert_eq!(
        show["config"]["ports"],
        serde_json::json!({"backend": "9005,9100-9110", "frontend": "any"})
    );

    let set = env.json(&["project", "set", "--no-port", "frontend", "--json"]);
    assert_eq!(
        set["ports"],
        serde_json::json!({"backend": "9005,9100-9110"})
    );
}

#[test]
fn project_set_port_refuses_an_invalid_list() {
    let env = Env::with_repos(&[]);
    let (code, document) = env.document(&["project", "set", "--port", "api=9010-9005", "--json"]);
    assert_eq!(code, Some(2));
    assert_eq!(document["error"]["code"], "invalid_ports");
    assert!(
        env.json(&["project", "show", "--json"])["config"]
            .get("ports")
            .is_none()
    );
}

#[test]
fn repo_show_prints_the_repo_and_its_workspace_settings() {
    let env = Env::with_repos(&["api"]);
    env.octok(&[
        "repo",
        "set",
        "api",
        "--alias",
        "backend",
        "--env",
        "PORT=9005",
    ])
    .assert()
    .success();
    env.octok(&[
        "repo",
        "set",
        "backend",
        "--env",
        "PORT=9006",
        "--branch",
        "feat/cart",
    ])
    .assert()
    .success();
    let show = env.json(&["repo", "show", "backend", "--json"]);
    assert_eq!(show["schema"], 1);
    assert_eq!(show["project"], "deeptree");
    assert_eq!(show["key"], "api");
    assert_eq!(show["config"]["alias"], "backend");
    assert_eq!(show["config"]["env"]["PORT"], "9005");
    assert_eq!(show["workspaces"]["feat-cart"]["env"]["PORT"], "9006");

    let text = env.stdout(&["repo", "show", "backend"]);
    assert!(text.contains("key: api"), "{text}");
    assert!(text.contains("PORT: \"9005\""), "{text}");
    assert!(text.contains("feat-cart:"), "{text}");
    assert!(text.contains("PORT: \"9006\""), "{text}");
}

#[test]
fn repo_show_without_workspace_settings_leaves_them_out() {
    let env = Env::with_repos(&["api"]);
    let show = env.json(&["repo", "show", "api", "--json"]);
    assert!(show.get("workspaces").is_none(), "{show}");
    assert!(!env.stdout(&["repo", "show", "api"]).contains("workspaces"));
}

#[test]
fn repo_show_of_an_unknown_repo_fails_like_repo_set() {
    let env = Env::with_repos(&["api"]);
    let set = env
        .octok(&["repo", "set", "nope", "--run", "x"])
        .output()
        .unwrap();
    let show = env.octok(&["repo", "show", "nope"]).output().unwrap();
    assert!(!show.status.success());
    assert_eq!(show.status.code(), set.status.code());
    assert_eq!(show.stderr, set.stderr);
}

#[test]
fn repo_ls_text_aligns_columns_and_shows_effective_base() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "develop"])
        .assert()
        .success();
    env.octok(&["repo", "ls"])
        .assert()
        .success()
        .stdout("no repos in deeptree: add one with `octok repo add <url>`\n");

    env.octok(&[
        "repo",
        "add",
        &env.remote_with_branch("frontend", "develop"),
    ])
    .assert()
    .success();
    env.octok(&["repo", "add", &env.remote("api"), "--base", "main"])
        .assert()
        .success();
    env.octok(&["repo", "ls"])
        .assert()
        .success()
        .stdout(format!(
            "frontend  develop  {}\napi       main     {}\n",
            env.remote_url("frontend"),
            env.remote_url("api")
        ));
}

#[test]
fn repo_rm_removes_from_file() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    env.octok(&["repo", "add", &env.remote("frontend")])
        .assert()
        .success();
    env.octok(&["repo", "add", &env.remote("backend")])
        .assert()
        .success();

    env.octok(&["repo", "rm", "frontend"]).assert().success();

    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"],
        serde_json::json!([
            {"key": "backend", "alias": null, "url": env.remote_url("backend"), "base": "main", "location": "local", "logs": []},
        ])
    );
    let after_rm = env.read("projects/deeptree.yaml");
    assert!(!after_rm.contains("frontend"), "{after_rm}");
    assert!(after_rm.contains(&env.remote_url("backend")), "{after_rm}");

    env.octok(&["repo", "rm", "frontend"])
        .assert()
        .code(3)
        .stderr(predicate::str::contains("frontend"));
    assert_eq!(env.read("projects/deeptree.yaml"), after_rm);
}

#[test]
fn concurrent_repo_adds_are_all_saved() {
    const REPOS: usize = 24;
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();

    let children: Vec<_> = (0..REPOS)
        .map(|i| {
            env.octok(&["repo", "add", &env.remote(&format!("repo{i}"))])
                // `spawn` passes on the terminal of whoever runs the tests, and at a
                // terminal `octok` asks questions.
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for child in children {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let ls = env.json(&["repo", "ls", "--json"]);
    assert_eq!(ls["repos"].as_array().unwrap().len(), REPOS);
}

#[test]
fn repo_add_with_name_accepts_url_whose_last_segment_is_not_a_valid_key() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    env.octok(&["repo", "add", &env.remote(".github"), "--name", "dotgithub"])
        .assert()
        .success();

    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"],
        serde_json::json!([
            {"key": "dotgithub", "alias": null, "url": env.remote_url(".github"), "base": "main", "location": "local", "logs": []},
        ])
    );
}

#[test]
fn repo_add_without_name_asks_for_one_when_no_key_can_be_derived() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    let before = env.read("projects/deeptree.yaml");

    env.octok(&["repo", "add", &env.remote(".github")])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--name"))
        .stderr(predicate::str::contains("invalid git url").not());

    assert_eq!(env.read("projects/deeptree.yaml"), before);
}

#[test]
fn newer_global_config_is_rejected_and_left_untouched() {
    let env = Env::new();
    let config = env.dir.path().join("config.yaml");
    fs::write(&config, "version: 99\n").unwrap();

    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "unsupported config version 99 (expected 1)",
        ));

    assert_eq!(fs::read_to_string(&config).unwrap(), "version: 99\n");
    assert!(!env.dir.path().join("projects/deeptree.yaml").exists());
}

#[test]
fn errors_exit_with_a_message_and_change_nothing() {
    let env = Env::new();
    env.octok(&["repo", "add", &env.remote("frontend")])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("default project"));

    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    env.octok(&["repo", "add", "not-a-url"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("not-a-url"));
    env.octok(&["repo", "add", &env.remote("frontend")])
        .assert()
        .success();
    env.octok(&["repo", "add", &env.remote("other/frontend")])
        .assert()
        .code(5);

    let ls = env.json(&["repo", "ls", "--json"]);
    assert_eq!(ls["repos"].as_array().unwrap().len(), 1);
    assert_eq!(ls["repos"][0]["url"], env.remote_url("frontend"));
}

#[test]
fn repo_add_clones_into_the_cache_and_repo_rm_deletes_it() {
    let env = Env::with_repos(&["frontend"]);
    let cache = env.dir.path().join("cache/deeptree/frontend.git");
    assert_eq!(git(&cache, &["rev-parse", "--is-bare-repository"]), "true");

    env.octok(&["repo", "rm", "frontend"]).assert().success();

    assert!(!cache.exists());
}

#[test]
fn repo_add_with_unreachable_url_registers_nothing() {
    let env = Env::with_repos(&[]);

    env.octok(&["repo", "add", &env.remote_url("missing")])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("git fetch"));

    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"],
        serde_json::json!([])
    );
}

#[test]
fn repo_rm_is_refused_while_a_workspace_uses_the_repo() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["branch", "feat/login"]).assert().success();

    env.octok(&["repo", "rm", "frontend"])
        .assert()
        .code(5)
        .stderr(predicate::str::contains("feat/login"));
}

#[test]
fn fetch_reports_every_repo_and_exits_6_when_one_fails() {
    let env = Env::with_repos(&["frontend", "backend"]);
    commit(&env.remote_dir("backend"), "second");

    env.octok(&["fetch"])
        .assert()
        .success()
        .stdout("frontend  fetched\nbackend   fetched\n");
    let cache = env.dir.path().join("cache/deeptree/backend.git");
    assert_eq!(
        git(&cache, &["rev-parse", "refs/remotes/origin/main"]),
        git(&env.remote_dir("backend"), &["rev-parse", "main"])
    );

    fs::remove_dir_all(env.remote_dir("frontend")).unwrap();
    env.octok(&["fetch"])
        .assert()
        .code(6)
        .stdout("frontend  failed\nbackend   fetched\n")
        .stderr(predicate::str::starts_with("error: frontend: "));
}

#[test]
fn branch_creates_a_workspace_and_prints_only_its_path_on_stdout() {
    let env = Env::with_repos(&["frontend", "backend"]);
    let path = env.workspace_dir("feat-login");

    env.octok(&["branch", "feat/login"])
        .assert()
        .success()
        .stdout(format!("{}\n", path.display()))
        .stderr("created workspace `feat/login` in deeptree\n");

    for repo in ["frontend", "backend"] {
        assert_eq!(
            git(&path.join(repo), &["branch", "--show-current"]),
            "feat/login"
        );
    }
}

#[test]
fn checkout_b_creates_and_plain_checkout_prints_the_path() {
    let env = Env::with_repos(&["frontend"]);
    let path = format!("{}\n", env.workspace_dir("feat-login").display());

    env.octok(&["checkout", "feat/login"])
        .assert()
        .code(3)
        .stdout("")
        .stderr(predicate::str::contains("octok checkout -b feat/login"));

    assert_eq!(env.stdout(&["checkout", "-b", "feat/login"]), path);
    assert_eq!(env.stdout(&["checkout", "feat/login"]), path);
}

#[test]
fn checkout_creates_the_workspace_of_a_branch_that_is_already_on_a_remote() {
    let env = Env::with_repos(&["frontend", "backend"]);
    commit_on_new_branch(
        &env.remote_dir("backend"),
        "feat/login",
        "2023-01-01T00:00:00Z",
    );
    let path = env.workspace_dir("feat-login");

    env.octok(&["checkout", "feat/login"])
        .assert()
        .success()
        .stdout(format!("{}\n", path.display()))
        .stderr(
            "created workspace `feat/login` in deeptree\n  \
             branch from the remote: backend\n  \
             new branch from the base: frontend\n",
        );

    let head = |dir: &Path, rev: &str| git(dir, &["rev-parse", rev]);
    assert_eq!(
        head(&path.join("backend"), "HEAD"),
        head(&env.remote_dir("backend"), "feat/login")
    );
    assert_eq!(
        git(&path.join("frontend"), &["branch", "--show-current"]),
        "feat/login"
    );
    assert_eq!(
        head(&path.join("frontend"), "HEAD"),
        head(&env.remote_dir("frontend"), "main")
    );
    env.octok(&["checkout", "feat/login"])
        .assert()
        .success()
        .stdout(format!("{}\n", path.display()))
        .stderr("");
    env.octok(&["rm", "feat/login"]).assert().success();
}

#[test]
fn checkout_of_a_branch_that_is_on_no_remote_is_refused_with_a_hint() {
    let env = Env::with_repos(&["frontend", "backend"]);

    env.octok(&["checkout", "feat/nope"])
        .assert()
        .code(3)
        .stdout("")
        .stderr(
            "error: no repo has a branch `feat/nope` on its remote: \
             create it with `octok checkout -b feat/nope`\n",
        );

    assert!(!env.workspace_dir("feat-nope").exists());
}

#[test]
fn checkout_puts_the_workspace_of_an_existing_branch_on_another_machine() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    let url = env.remote_with_branch("frontend", "feat/there");
    env.octok(&["repo", "add", &url]).assert().success();
    let there = env.machine_root().join("workspaces/deeptree/feat-there");

    env.octok(&["checkout", "feat/there", "--location", "vm"])
        .assert()
        .success()
        .stdout(format!("vm:{}\n", there.display()));

    assert_eq!(
        git(&there.join("frontend"), &["branch", "--show-current"]),
        "feat/there"
    );
}

#[test]
fn status_marks_the_checkouts_whose_branch_is_not_on_the_remote() {
    let env = Env::with_repos(&["frontend", "backend"]);
    git(&env.remote_dir("backend"), &["branch", "feat/login"]);
    env.octok(&["checkout", "feat/login"]).assert().success();

    let rows: Vec<String> = env
        .stdout(&["status"])
        .lines()
        .filter(|line| line.starts_with("    ") && line.contains("feat/login"))
        .map(str::to_string)
        .collect();
    let checkouts = env.json(&["status", "--json"])["workspaces"][0]["checkouts"].clone();

    assert!(rows[0].ends_with("  [not on the remote]"), "{}", rows[0]);
    assert!(!rows[1].contains("not on the remote"), "{}", rows[1]);
    assert_eq!(checkouts[0]["on_remote"], false);
    assert_eq!(checkouts[1]["on_remote"], true);
}

#[test]
fn branch_that_already_exists_is_refused_with_a_hint() {
    let env = Env::with_repos(&["frontend", "backend"]);
    git(&env.remote_dir("backend"), &["branch", "feat/login"]);

    env.octok(&["branch", "feat/login"])
        .assert()
        .code(5)
        .stdout("")
        .stderr(
            "error: branch `feat/login` already exists on the remote of: backend\n\
             check it out with `octok checkout feat/login`, or choose another name\n",
        );

    assert!(!env.workspace_dir("feat-login").exists());
}

#[test]
fn pull_uses_the_workspace_of_the_current_directory() {
    let env = Env::with_repos(&["frontend", "backend"]);
    env.octok(&["branch", "feat/login"]).assert().success();
    let remote = env.remote_dir("frontend");
    git(&remote, &["checkout", "--quiet", "-b", "feat/login"]);
    commit(&remote, "pushed by a teammate");
    let worktree = env.workspace_dir("feat-login").join("frontend");

    // Another default project must not matter: the directory decides.
    env.octok(&["project", "init", "side", "--base", "main"])
        .assert()
        .success();
    env.octok(&["pull"])
        .current_dir(&worktree)
        .assert()
        .success()
        .stdout(
            "frontend  updated\n\
             backend   skipped: branch is not on the remote yet\n",
        );

    assert_eq!(
        git(&worktree, &["rev-parse", "HEAD"]),
        git(&remote, &["rev-parse", "feat/login"])
    );
}

#[test]
fn pull_takes_a_branch_and_needs_one_outside_a_workspace() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["branch", "feat/login"]).assert().success();

    env.octok(&["pull", "feat/login"])
        .current_dir(env.dir.path())
        .assert()
        .success()
        .stdout("frontend  skipped: branch is not on the remote yet\n");
    env.octok(&["pull"])
        .current_dir(env.dir.path())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("octok pull <branch>"));
}

#[test]
fn status_json_lists_repos_and_workspace_checkouts() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["branch", "feat/login"]).assert().success();
    let workspace = env.workspace_dir("feat-login");
    commit(&workspace.join("frontend"), "add login page");

    let status = env.json(&["status", "--json"]);

    assert_eq!(status["schema"], 1);
    assert_eq!(status["project"], "deeptree");
    let repo = &status["repos"][0];
    assert_eq!(repo["key"], "frontend");
    assert_eq!(repo["url"], env.remote_url("frontend"));
    assert_eq!(repo["base"], "main");
    assert_eq!(repo["commit"]["subject"], "init");
    let listed = &status["workspaces"][0];
    assert_eq!(listed["name"], "feat-login");
    assert_eq!(listed["path"], workspace.display().to_string());
    let checkout = &listed["checkouts"][0];
    assert_eq!(checkout["repo"], "frontend");
    assert_eq!(checkout["branch"], "feat/login");
    assert_eq!(checkout["commit"]["subject"], "add login page");
    assert_eq!(
        checkout["commit"]["sha"],
        git(
            &workspace.join("frontend"),
            &["rev-parse", "--short", "HEAD"]
        )
    );
}

#[test]
fn status_text_shows_project_repos_and_workspaces() {
    let env = Env::with_repos(&[]);
    env.octok(&["status"]).assert().success().stdout(
        "project: deeptree\n\n\
         repos: none (add one with `octok repo add <url>`)\n\n\
         workspaces: none (create one with `octok branch <name>`)\n",
    );

    env.octok(&["repo", "add", &env.remote("frontend")])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    let sha = git(
        &env.remote_dir("frontend"),
        &["rev-parse", "--short", "main"],
    );
    let age = git(&env.remote_dir("frontend"), &["log", "-1", "--format=%cr"]);
    let line = format!("{sha}  init ({age})");

    env.octok(&["status"]).assert().success().stdout(format!(
        "project: deeptree\n\n\
         repos:\n  frontend  main  {line}\n\n\
         workspaces:\n  feat/login  {}\n    \
         frontend  feat/login  {line}  [not on the remote]\n",
        env.workspace_dir("feat-login").display()
    ));
}

#[test]
fn repo_alias_is_shown_and_accepted_by_repo_rm() {
    let env = Env::with_repos(&[]);
    env.octok(&[
        "repo",
        "add",
        &env.remote("DeepTreeDashboard"),
        "--alias",
        "frontend",
    ])
    .assert()
    .success()
    .stdout(predicate::str::starts_with(
        "added `DeepTreeDashboard (frontend)` to deeptree: ",
    ));
    env.octok(&["repo", "add", &env.remote("MCPServer")])
        .assert()
        .success();

    let ls = env.json(&["repo", "ls", "--json"]);
    assert_eq!(ls["repos"][0]["key"], "DeepTreeDashboard");
    assert_eq!(ls["repos"][0]["alias"], "frontend");
    env.octok(&["repo", "ls"])
        .assert()
        .success()
        .stdout(format!(
            "DeepTreeDashboard (frontend)  main  {}\nMCPServer                     main  {}\n",
            env.remote_url("DeepTreeDashboard"),
            env.remote_url("MCPServer")
        ));
    env.octok(&["fetch"]).assert().success().stdout(
        "DeepTreeDashboard (frontend)  fetched\n\
         MCPServer                     fetched\n",
    );
    assert_eq!(
        env.json(&["status", "--json"])["repos"][0]["alias"],
        "frontend"
    );

    env.octok(&["repo", "rm", "frontend"])
        .assert()
        .success()
        .stdout("removed `DeepTreeDashboard` from deeptree\n");
    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"][0]["key"],
        "MCPServer"
    );
}

#[test]
fn duplicate_repo_names_and_aliases_are_explained() {
    let env = Env::with_repos(&[]);
    let first = env.remote("org/DeepTreeDashboard");
    env.octok(&["repo", "add", &first, "--alias", "frontend"])
        .assert()
        .success();

    env.octok(&["repo", "add", &env.remote("fork/DeepTreeDashboard")])
        .assert()
        .code(5)
        .stderr(format!(
            "error: repo `DeepTreeDashboard` is already registered ({first})\n\
             choose another name with `--name <key>`\n"
        ));
    env.octok(&[
        "repo",
        "add",
        &env.remote_url("fork/DeepTreeDashboard"),
        "--name",
        "DeepTreeDashboard-fork",
        "--alias",
        "frontend",
    ])
    .assert()
    .code(5)
    .stderr("error: alias `frontend` is already used by repo `DeepTreeDashboard`\n");

    env.octok(&[
        "repo",
        "add",
        &env.remote_url("fork/DeepTreeDashboard"),
        "--name",
        "DeepTreeDashboard-fork",
    ])
    .assert()
    .success();
    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn status_text_aligns_hashes_and_lists_orphan_caches() {
    let env = Env::with_repos(&["frontend", "backend"]);
    env.octok(&["repo", "add", &env.remote("old")])
        .assert()
        .success();
    let cache = env.dir.path().join("cache/deeptree");
    // git abbreviates hashes to different lengths depending on the repo.
    git(&cache.join("backend.git"), &["config", "core.abbrev", "12"]);
    let project_file = env.dir.path().join("projects/deeptree.yaml");
    let without_old = env
        .read("projects/deeptree.yaml")
        .replace(&format!("  old:\n    url: {}\n", env.remote_url("old")), "");
    fs::write(&project_file, without_old).unwrap();
    let short = git(
        &env.remote_dir("frontend"),
        &["rev-parse", "--short=7", "main"],
    );
    let long = git(
        &env.remote_dir("backend"),
        &["rev-parse", "--short=12", "main"],
    );

    let out = env.stdout(&["status"]);

    assert!(
        out.contains(&format!("  frontend  main  {short}       init (")),
        "{out}"
    );
    assert!(
        out.contains(&format!("  backend   main  {long}  init (")),
        "{out}"
    );
    assert!(
        out.ends_with(&format!(
            "\norphan caches (not in the project file):\n  {}\n",
            cache.join("old.git").display()
        )),
        "{out}"
    );
}

#[test]
fn repo_add_without_a_terminal_refuses_a_base_missing_on_the_remote() {
    let env = Env::with_repos(&[]);

    env.octok(&["repo", "add", &env.remote("frontend"), "--base", "nope"])
        .assert()
        .code(3)
        .stderr("error: repo `frontend` has no branch `nope` on its remote\n");

    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"],
        serde_json::json!([])
    );
    assert!(!env.dir.path().join("cache/deeptree/frontend.git").exists());
}

#[test]
fn status_text_explains_a_base_branch_missing_on_the_remote() {
    let env = Env::with_repos(&["frontend"]);
    let project_file = env.dir.path().join("projects/deeptree.yaml");
    let edited = env
        .read("projects/deeptree.yaml")
        .replace("base: main", "base: nope");
    fs::write(&project_file, edited).unwrap();

    let out = env.stdout(&["status"]);

    assert!(
        out.contains("  frontend  nope  branch `nope` is not on the remote\n"),
        "{out}"
    );
    assert_eq!(env.json(&["status", "--json"])["repos"][0]["cached"], true);
}

#[test]
fn branch_on_an_existing_workspace_adds_the_repos_that_joined_later() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["branch", "feat/login"]).assert().success();
    env.octok(&["repo", "add", &env.remote("backend")])
        .assert()
        .success();
    let path = env.workspace_dir("feat-login");

    env.octok(&["branch", "feat/login"])
        .assert()
        .success()
        .stdout(format!("{}\n", path.display()))
        .stderr(
            "completed workspace `feat/login` in deeptree\n\
             \x20 new branch from the base: backend\n",
        );
    env.octok(&["branch", "feat/login"])
        .assert()
        .code(5)
        .stderr(predicate::str::contains("already exists"));

    fs::remove_dir_all(path.join("frontend")).unwrap();
    env.octok(&["branch", "feat/login"])
        .assert()
        .success()
        .stderr(
            "completed workspace `feat/login` in deeptree\n\
         \x20 branch restored from the cache: frontend\n",
        );
}

#[test]
fn rm_deletes_a_workspace_unless_it_holds_unsaved_work() {
    let env = Env::with_repos(&["frontend", "backend"]);
    env.octok(&["branch", "feat/login"]).assert().success();
    let path = env.workspace_dir("feat-login");
    fs::write(path.join("frontend/draft.txt"), "wip").unwrap();
    commit(&path.join("backend"), "local work");

    env.octok(&["rm", "feat/login"]).assert().code(4).stderr(
        "error: workspace `feat/login` has work that would be lost:\n\
         \x20 frontend: uncommitted changes\n\
         \x20 backend: 1 unpushed commit on `feat/login`\n\
         remove it anyway with `octok rm --force <branch>`\n",
    );
    assert!(path.join("frontend/draft.txt").is_file());

    env.octok(&["rm", "--force", "feat/login"])
        .assert()
        .success()
        .stdout("removed workspace `feat/login` from deeptree\n");
    assert!(!path.exists());
    env.octok(&["rm", "feat/login"])
        .assert()
        .code(3)
        .stderr(predicate::str::contains("no workspace for `feat/login`"));
    env.octok(&["branch", "feat/login"]).assert().success();
}

#[test]
fn project_rm_is_refused_with_workspaces_and_then_deletes_the_caches() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["branch", "feat/login"]).assert().success();

    env.octok(&["project", "rm", "deeptree"])
        .assert()
        .code(5)
        .stderr(
            "error: project `deeptree` still has workspaces: feat/login\n\
             remove them first with `octok rm <branch>`\n",
        );
    assert_eq!(env.project_dir_entries(), ["deeptree.yaml"]);

    env.octok(&["rm", "feat/login"]).assert().success();
    env.octok(&["project", "rm", "deeptree"]).assert().success();
    assert!(!env.dir.path().join("cache/deeptree").exists());

    // A new project with the same name starts empty.
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    env.octok(&["status"]).assert().success().stdout(
        "project: deeptree\n\n\
         repos: none (add one with `octok repo add <url>`)\n\n\
         workspaces: none (create one with `octok branch <name>`)\n",
    );
}

#[test]
fn status_text_shows_a_broken_worktree_next_to_the_healthy_ones() {
    let env = Env::with_repos(&["frontend", "backend"]);
    env.octok(&["branch", "feat/login"]).assert().success();
    fs::remove_dir_all(env.dir.path().join("cache/deeptree/backend.git/worktrees")).unwrap();

    env.octok(&["status"])
        .assert()
        .success()
        .stdout(predicate::str::contains("    frontend  feat/login  "))
        .stdout(predicate::str::contains(
            "    backend   cannot be read: fatal: ",
        ));
}

#[test]
fn status_text_points_out_a_repo_without_worktree_in_a_workspace() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["branch", "feat/login"]).assert().success();
    env.octok(&["repo", "add", &env.remote("backend")])
        .assert()
        .success();

    env.octok(&["status"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "    backend   no worktree: add it with `octok checkout feat/login`\n",
        ));
}

#[test]
fn repo_set_changes_alias_base_and_url() {
    let env = Env::with_repos(&["frontend"]);
    git(&env.remote_dir("frontend"), &["branch", "develop"]);
    let fork = env.remote_with_branch("fork", "develop");

    env.octok(&[
        "repo", "set", "frontend", "--alias", "web", "--base", "develop",
    ])
    .assert()
    .success()
    .stdout("updated `frontend (web)` in deeptree\n");
    env.octok(&["repo", "set", "web", "--url", &fork])
        .assert()
        .success();
    assert_eq!(
        env.stdout(&["repo", "ls"]),
        format!("frontend (web)  develop  {fork}\n")
    );

    env.octok(&["repo", "set", "web", "--no-alias", "--no-base"])
        .assert()
        .success()
        .stdout("updated `frontend` in deeptree\n");
    assert_eq!(
        env.stdout(&["repo", "ls"]),
        format!("frontend  main  {fork}\n")
    );
}

#[test]
fn repo_set_rejects_missing_or_contradictory_options_and_unknown_bases() {
    let env = Env::with_repos(&["frontend"]);

    env.octok(&["repo", "set", "frontend"]).assert().code(2);
    env.octok(&["repo", "set", "frontend", "--alias", "web", "--no-alias"])
        .assert()
        .code(2);
    env.octok(&["repo", "set", "frontend", "--base", "nope"])
        .assert()
        .code(3)
        .stderr("error: repo `frontend` has no branch `nope` on its remote\n");
    env.octok(&["repo", "set", "missing", "--alias", "web"])
        .assert()
        .code(3)
        .stderr("error: repo `missing` is not registered\n");
    assert_eq!(
        env.stdout(&["repo", "ls"]),
        format!("frontend  main  {}\n", env.remote_url("frontend"))
    );
}

#[test]
fn project_set_changes_the_base_and_warns_about_repos_without_it() {
    let env = Env::with_repos(&["frontend", "backend"]);
    git(&env.remote_dir("backend"), &["branch", "develop"]);
    env.octok(&["fetch"]).assert().success();

    env.octok(&["project", "set", "--base", "develop"])
        .assert()
        .success()
        .stdout("base of `deeptree` is now `develop`\n")
        .stderr("warning: branch `develop` is not on the remote of: frontend\n");

    assert!(env.read("projects/deeptree.yaml").contains("base: develop"));
    env.octok(&["project", "set"]).assert().code(2);
}

#[test]
fn project_init_with_a_location_finds_the_octok_home_on_the_other_machine() {
    let env = Env::new();
    env.octok(&[
        "project",
        "init",
        "deeptree",
        "--base",
        "main",
        "--location",
        "vm",
    ])
    .assert()
    .success()
    .stdout(predicate::str::contains(env.machine_location("vm")));
    assert!(env.machine_root().is_dir());

    env.octok(&["repo", "add", &env.remote("backend")])
        .assert()
        .success();

    let repos = env.json(&["repo", "ls", "--json"])["repos"].clone();
    assert_eq!(repos[0]["location"], env.machine_location("vm"));
    assert!(
        env.machine_root()
            .join("cache/deeptree/backend.git")
            .is_dir()
    );
    assert!(!env.dir.path().join("cache/deeptree/backend.git").exists());
}

#[test]
fn a_repo_on_another_machine_is_cloned_there() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success()
        .stdout(predicate::str::ends_with(format!(
            "cloned at {}\n",
            env.machine_location("vm")
        )));

    assert!(
        env.machine_root()
            .join("cache/deeptree/backend.git")
            .is_dir()
    );
    assert!(!env.dir.path().join("cache/deeptree/backend.git").exists());
    assert!(env.dir.path().join("cache/deeptree/frontend.git").is_dir());
    let repos = env.json(&["repo", "ls", "--json"])["repos"].clone();
    assert_eq!(repos[0]["location"], "local");
    assert_eq!(repos[1]["location"], env.machine_location("vm"));
    let table = env.stdout(&["repo", "ls"]);
    assert!(table.contains(&env.machine_location("vm")), "{table}");
    let status = env.json(&["status", "--json"]);
    assert_eq!(status["repos"][1]["location"], env.machine_location("vm"));
    assert_eq!(status["repos"][1]["cached"], true);
    assert_eq!(status["repos"][1]["commit"]["subject"], "init");
}

#[test]
fn a_machine_that_cannot_be_reached_registers_nothing() {
    let env = Env::with_repos(&[]);
    env.octok(&[
        "repo",
        "add",
        &env.remote("backend"),
        "--location",
        "unreachable",
    ])
    .assert()
    .code(7)
    .stderr(predicate::str::contains(
        "cannot run commands on `unreachable` over ssh",
    ))
    .stderr(predicate::str::contains(
        "octok set-ssh-passphrase unreachable",
    ));

    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"],
        serde_json::json!([])
    );
}

#[test]
fn a_workspace_spans_this_machine_and_the_other_one() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    let local = env.workspace_dir("feat-login");
    let remote = env
        .machine_root()
        .join("workspaces/deeptree/feat-login/backend");

    env.octok(&["branch", "feat/login"])
        .assert()
        .success()
        .stdout(format!("{}\n", local.display()))
        .stderr(predicate::str::contains(format!(
            "backend: vm:{}",
            remote.display()
        )));

    assert_eq!(
        git(&local.join("frontend"), &["branch", "--show-current"]),
        "feat/login"
    );
    assert_eq!(git(&remote, &["branch", "--show-current"]), "feat/login");
    assert!(!local.join("backend").exists());
    let status = env.json(&["status", "--json"]);
    let checkouts = &status["workspaces"][0]["checkouts"];
    assert_eq!(
        checkouts[0]["path"],
        local.join("frontend").to_str().unwrap()
    );
    assert_eq!(checkouts[1]["branch"], "feat/login");
    assert_eq!(
        checkouts[1]["path"],
        format!("vm:{}", remote.display()).as_str()
    );
    let text = env.stdout(&["status"]);
    assert!(text.contains(&format!("vm:{}", remote.display())), "{text}");
    assert_eq!(
        env.stdout(&["checkout", "feat/login"]),
        format!("{}\n", local.display())
    );
}

#[test]
fn pull_and_rm_reach_the_worktrees_on_the_other_machine() {
    let env = Env::with_repos(&[]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    let remote = env
        .machine_root()
        .join("workspaces/deeptree/feat-login/backend");
    git(&remote, &["push", "--quiet"]);
    let origin = env.remote_dir("backend");
    git(&origin, &["checkout", "--quiet", "feat/login"]);
    commit(&origin, "more");

    env.octok(&["pull", "feat/login"])
        .assert()
        .success()
        .stdout(predicate::str::contains("backend  updated"));
    assert_eq!(git(&remote, &["log", "-1", "--format=%s"]), "more");

    fs::write(remote.join("notes.txt"), "unsaved").unwrap();
    env.octok(&["rm", "feat/login"])
        .assert()
        .code(4)
        .stderr(predicate::str::contains("backend: uncommitted changes"));
    assert!(remote.is_dir());

    env.octok(&["rm", "--force", "feat/login"])
        .assert()
        .success();
    assert!(!remote.parent().unwrap().exists());
    assert_eq!(
        git(
            &env.machine_root().join("cache/deeptree/backend.git"),
            &["branch", "--list"]
        ),
        ""
    );
    env.octok(&["pull", "feat/login"]).assert().code(3);
}

#[test]
fn a_repo_changes_machine_only_while_no_workspace_uses_it() {
    let env = Env::with_repos(&["backend"]);
    let local_cache = env.dir.path().join("cache/deeptree/backend.git");
    let remote_cache = env.machine_root().join("cache/deeptree/backend.git");
    env.octok(&["branch", "feat/login"]).assert().success();

    env.octok(&["repo", "set", "backend", "--location", "vm"])
        .assert()
        .code(5)
        .stderr(predicate::str::contains(
            "repo `backend` is used by workspaces: feat/login",
        ));
    assert!(local_cache.is_dir());
    assert!(!remote_cache.exists());

    env.octok(&["rm", "feat/login"]).assert().success();
    env.octok(&["repo", "set", "backend", "--location", "vm"])
        .assert()
        .success();
    assert!(remote_cache.is_dir());
    assert!(!local_cache.exists());
    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"][0]["location"],
        env.machine_location("vm")
    );

    env.octok(&["repo", "set", "backend", "--no-location"])
        .assert()
        .success();
    assert!(local_cache.is_dir());
    assert!(!remote_cache.exists());
    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"][0]["location"],
        "local"
    );
}

#[test]
fn project_set_location_moves_the_repos_that_follow_the_project() {
    let env = Env::with_repos(&["backend"]);
    env.octok(&[
        "repo",
        "add",
        &env.remote("frontend"),
        "--location",
        "local",
    ])
    .assert()
    .success();
    let cache = |root: &Path, repo: &str| root.join(format!("cache/deeptree/{repo}.git"));
    env.octok(&["branch", "feat/login"]).assert().success();

    env.octok(&["project", "set", "--location", "vm"])
        .assert()
        .code(5)
        .stderr(predicate::str::contains("still has workspaces: feat/login"));

    env.octok(&["rm", "feat/login"]).assert().success();
    env.octok(&["project", "set", "--location", "vm"])
        .assert()
        .success();
    assert!(cache(&env.machine_root(), "backend").is_dir());
    assert!(!cache(env.dir.path(), "backend").exists());
    assert!(cache(env.dir.path(), "frontend").is_dir());
    assert!(!cache(&env.machine_root(), "frontend").exists());

    env.octok(&["project", "set", "--no-location"])
        .assert()
        .success();
    assert!(cache(env.dir.path(), "backend").is_dir());
    assert!(!cache(&env.machine_root(), "backend").exists());
}

#[test]
fn project_rm_deletes_the_caches_on_every_machine() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();

    env.octok(&["project", "rm", "deeptree"]).assert().success();

    assert!(!env.machine_root().join("cache/deeptree").exists());
    assert!(!env.dir.path().join("cache/deeptree").exists());
}

#[test]
fn project_rm_force_deletes_the_workspaces_and_leaves_nothing_on_the_other_machine() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    env.octok(&["repo", "set", "frontend", "--run", "true"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    env.octok(&["up", "frontend", "--branch", "feat/login"])
        .assert()
        .success();
    assert!(env.dir.path().join("logs/deeptree/feat-login").is_dir());

    env.octok(&["project", "rm", "--force", "deeptree"])
        .assert()
        .success()
        .stdout(predicate::str::contains("removed project `deeptree`"));

    assert!(env.project_dir_entries().is_empty());
    assert!(!env.dir.path().join("cache/deeptree").exists());
    assert!(!env.workspace_dir("feat-login").exists());
    assert!(!env.dir.path().join("logs/deeptree").exists());
    assert!(!env.machine_root().exists());
}

#[test]
fn project_rm_keeps_the_folders_of_other_projects_on_the_other_machine() {
    let env = Env::new();
    for project in ["deeptree", "side"] {
        env.octok(&[
            "project",
            "init",
            project,
            "--base",
            "main",
            "--location",
            "vm",
        ])
        .assert()
        .success();
        env.octok(&["repo", "add", &env.remote(project)])
            .assert()
            .success();
    }

    env.octok(&["project", "rm", "side"]).assert().success();

    assert!(!env.machine_root().join("cache/side").exists());
    assert!(
        env.machine_root()
            .join("cache/deeptree/deeptree.git")
            .is_dir()
    );
}

#[test]
fn set_ssh_passphrase_hands_the_keys_of_the_hosts_to_ssh_add() {
    let env = Env::with_repos(&[]);
    let key = env.machine_file("id_test");
    fs::write(&key, "a private key").unwrap();
    fs::write(
        env.machine_file("ssh.config"),
        format!("hostname 10.0.0.5\nidentityfile {}\n", key.display()),
    )
    .unwrap();
    let added = || fs::read_to_string(env.machine_file("ssh-add.log")).unwrap_or_default();

    env.octok(&["set-ssh-passphrase"])
        .assert()
        .success()
        .stdout(predicate::str::contains("no repo on another machine"));
    assert_eq!(added(), "");

    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    env.octok(&["set-ssh-passphrase"])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "vm: added {} to the ssh agent",
            key.display()
        )));
    assert!(added().trim_end().ends_with(key.to_str().unwrap()));
    assert!(
        fs::read_to_string(env.machine_file("ssh.log"))
            .unwrap()
            .contains("-G vm\n")
    );

    env.octok(&["set-ssh-passphrase", "other-host"])
        .assert()
        .success();
    assert!(
        fs::read_to_string(env.machine_file("ssh.log"))
            .unwrap()
            .contains("-G other-host\n")
    );
}

#[test]
fn a_workspace_can_live_whole_on_one_machine() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    let here = env.workspace_dir("feat-here");
    let there = env.machine_root().join("workspaces/deeptree/feat-there");
    let local_cache = |repo: &str| env.dir.path().join(format!("cache/deeptree/{repo}.git"));
    let remote_cache = |repo: &str| {
        env.machine_root()
            .join(format!("cache/deeptree/{repo}.git"))
    };

    env.octok(&["branch", "feat/here", "--location", "local"])
        .assert()
        .success()
        .stdout(format!("{}\n", here.display()));
    env.octok(&["checkout", "-b", "feat/there", "--location", "vm"])
        .assert()
        .success()
        .stdout(format!("vm:{}\n", there.display()));

    for repo in ["frontend", "backend"] {
        let branch = ["branch", "--show-current"];
        assert_eq!(git(&here.join(repo), &branch), "feat/here");
        assert_eq!(git(&there.join(repo), &branch), "feat/there");
    }
    let project_file = env.read("projects/deeptree.yaml");
    assert!(
        project_file.contains("workspaces:\n  feat-here:\n    location: local\n  feat-there:\n"),
        "{project_file}"
    );
    let status = env.json(&["status", "--json"]);
    let workspaces = status["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 2);
    assert_eq!(workspaces[0]["path"], here.to_str().unwrap());
    assert_eq!(
        workspaces[1]["path"],
        format!("vm:{}", there.display()).as_str()
    );
    for workspace in workspaces {
        assert_eq!(workspace["checkouts"].as_array().unwrap().len(), 2);
    }

    env.octok(&["branch", "feat/here", "--location", "vm"])
        .assert()
        .code(5)
        .stderr(predicate::str::contains(format!(
            "workspace `feat/here` already exists at {}",
            here.display()
        )));

    env.octok(&["rm", "feat/here"]).assert().success();
    assert!(!here.exists());
    assert!(!local_cache("backend").exists());
    assert!(local_cache("frontend").is_dir());
    env.octok(&["rm", "feat/there"]).assert().success();
    assert!(!there.exists());
    assert!(!remote_cache("frontend").exists());
    assert!(remote_cache("backend").is_dir());
    let project_file = env.read("projects/deeptree.yaml");
    assert!(!project_file.contains("workspaces"), "{project_file}");
}

#[test]
fn a_repo_of_a_new_workspace_can_live_on_another_machine() {
    let env = Env::with_repos(&["frontend", "backend"]);
    let here = env.workspace_dir("feat-split");
    let there = env.machine_root().join("workspaces/deeptree/feat-split");
    let remote_cache = env.machine_root().join("cache/deeptree/backend.git");

    env.octok(&["branch", "feat/split", "--location", "backend=vm"])
        .assert()
        .success()
        .stdout(format!("{}\n", here.display()));

    let branch = ["branch", "--show-current"];
    assert_eq!(git(&here.join("frontend"), &branch), "feat/split");
    assert_eq!(git(&there.join("backend"), &branch), "feat/split");
    assert!(!here.join("backend").exists());
    let project_file = env.read("projects/deeptree.yaml");
    let saved = "workspaces:\n  feat-split:\n    repos:\n      backend:\n        location: ";
    assert!(project_file.contains(saved), "{project_file}");
    let status = env.json(&["status", "--json"]);
    let checkouts = status["workspaces"][0]["checkouts"].as_array().unwrap();
    assert_eq!(checkouts.len(), 2);
    assert_eq!(
        checkouts[1]["path"],
        format!("vm:{}", there.join("backend").display()).as_str()
    );

    env.octok(&["rm", "feat/split"]).assert().success();
    assert!(!there.exists());
    assert!(!remote_cache.exists());
    let project_file = env.read("projects/deeptree.yaml");
    assert!(!project_file.contains("workspaces"), "{project_file}");
}

#[test]
fn a_repo_of_another_machine_can_live_here_for_one_workspace() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    let here = env.workspace_dir("feat-here");
    let local_cache = env.dir.path().join("cache/deeptree/backend.git");

    env.octok(&["branch", "feat/here", "--location", "backend=local"])
        .assert()
        .success()
        .stdout(format!("{}\n", here.display()));

    let branch = ["branch", "--show-current"];
    assert_eq!(git(&here.join("backend"), &branch), "feat/here");
    assert!(local_cache.is_dir());
    env.octok(&["rm", "feat/here"]).assert().success();
    assert!(!local_cache.exists());
    assert!(
        env.machine_root()
            .join("cache/deeptree/backend.git")
            .is_dir()
    );
}

#[test]
fn a_whole_location_and_a_repo_location_combine() {
    let env = Env::with_repos(&["frontend", "backend"]);
    env.octok(&["repo", "set", "frontend", "--alias", "fe"])
        .assert()
        .success();
    let here = env.workspace_dir("feat-mix");
    let there = env.machine_root().join("workspaces/deeptree/feat-mix");

    let args = [
        "checkout",
        "-b",
        "feat/mix",
        "--location",
        "vm",
        "--location",
        "fe=local",
    ];
    env.octok(&args).assert().success();

    let branch = ["branch", "--show-current"];
    assert_eq!(git(&here.join("frontend"), &branch), "feat/mix");
    assert_eq!(git(&there.join("backend"), &branch), "feat/mix");
    assert!(!there.join("frontend").exists());
}

#[test]
fn a_location_given_twice_is_refused() {
    let env = Env::with_repos(&["frontend", "backend"]);

    let twice = ["--location", "backend=local", "--location", "backend=vm"];
    env.octok(&[&["branch", "feat/x"][..], &twice].concat())
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "`backend` is given more than one location",
        ));
    let twice = ["--location", "vm", "--location", "local"];
    env.octok(&[&["branch", "feat/x"][..], &twice].concat())
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "the workspace is given more than one location",
        ));
    let twice = [
        "--location",
        "backend=local",
        "--location",
        "backend=vm",
        "--json",
    ];
    let (code, document) = env.document(&[&["branch", "feat/x"][..], &twice].concat());
    assert_eq!(code, Some(2));
    assert_eq!(document["error"]["code"], "location_given_twice");
    assert_eq!(document["error"]["repo"], "backend");

    assert!(!env.workspace_dir("feat-x").exists());
    assert!(!env.read("projects/deeptree.yaml").contains("workspaces"));
    assert!(!env.machine_file("ssh.log").exists());
}

#[test]
fn a_location_of_an_unknown_repo_is_refused() {
    let env = Env::with_repos(&["frontend"]);

    env.octok(&["branch", "feat/x", "--location", "nope=vm"])
        .assert()
        .code(3)
        .stderr(predicate::str::contains("nope"));

    assert!(!env.workspace_dir("feat-x").exists());
}

#[test]
fn a_repo_location_that_moves_an_existing_workspace_is_refused() {
    let env = Env::with_repos(&["frontend", "backend"]);
    env.octok(&["branch", "feat/x"]).assert().success();

    env.octok(&["checkout", "feat/x", "--location", "backend=vm"])
        .assert()
        .code(5)
        .stderr(predicate::str::contains(
            "workspace `feat/x` already exists",
        ));
    env.octok(&["checkout", "feat/x", "--location", "backend=local"])
        .assert()
        .success();

    assert!(!env.read("projects/deeptree.yaml").contains("workspaces"));
}

#[test]
fn two_workspaces_share_a_clone_on_another_machine() {
    let env = Env::with_repos(&["frontend", "backend"]);
    let remote_cache = env.machine_root().join("cache/deeptree/backend.git");
    for branch in ["feat/one", "feat/two"] {
        env.octok(&["branch", branch, "--location", "backend=vm"])
            .assert()
            .success();
    }

    env.octok(&["rm", "feat/one"]).assert().success();
    assert!(remote_cache.is_dir());
    env.octok(&["rm", "feat/two"]).assert().success();
    assert!(!remote_cache.exists());
}

#[test]
fn pr_review_puts_a_repo_on_another_machine() {
    let env = Env::with_a_pull_request();
    let there = env.machine_root().join("workspaces/deeptree/pr-backend-12");

    env.octok(&[
        "pr",
        "review",
        "--pr",
        "backend=12",
        "--location",
        "backend=vm",
    ])
    .assert()
    .success();

    let branch = ["branch", "--show-current"];
    assert_eq!(git(&there.join("backend"), &branch), "feat/login");
    assert!(env.workspace_dir("pr-backend-12").join("frontend").is_dir());
}

/// A project whose frontend lives here and whose backend, aliased `api`, lives on `vm`.
fn env_across_machines() -> Env {
    let env = Env::with_repos(&["frontend"]);
    let url = env.remote("backend");
    env.octok(&["repo", "add", &url, "--alias", "api", "--location", "vm"])
        .assert()
        .success();
    env
}

#[test]
fn branch_at_a_terminal_asks_where_each_repo_lives_when_they_span_machines() {
    let env = env_across_machines();
    let here = env.workspace_dir("feat-x");

    let mut terminal = env.terminal(&["branch", "feat/x"]);
    expect(&mut terminal, "? Repos to move");
    expect(
        &mut terminal,
        &format!(
            "❯ ◻ frontend (local)\r\n  ◻ backend (api) ({})\r\n",
            env.machine_location("vm")
        ),
    );
    expect(
        &mut terminal,
        "↑↓ move · space toggle · type to filter · enter confirm",
    );
    press(&mut terminal, &[DOWN, SPACE, ENTER]);
    expect(&mut terminal, "✔ Repos to move · backend (api)\r\n");
    expect(&mut terminal, "? Location of backend (api)");
    expect(
        &mut terminal,
        &format!("❯ {} (current)\r\n  local\r\n", env.machine_location("vm")),
    );
    press(&mut terminal, &[DOWN, ENTER]);
    expect(&mut terminal, "✔ Location of backend (api) · local\r\n");
    finish(terminal);

    let branch = ["branch", "--show-current"];
    assert_eq!(git(&here.join("frontend"), &branch), "feat/x");
    assert_eq!(git(&here.join("backend"), &branch), "feat/x");
    let project_file = env.read("projects/deeptree.yaml");
    assert!(
        project_file.contains("feat-x:\n    repos:\n      backend:\n        location: local\n"),
        "{project_file}"
    );
}

#[test]
fn branch_at_a_terminal_answers_with_every_repo_picked_also_out_of_sight() {
    let env = Env::with_repos(&["r1", "r2", "r3", "r4", "r5", "r6", "r7"]);
    let url = env.remote("backend");
    env.octok(&["repo", "add", &url, "--alias", "api", "--location", "vm"])
        .assert()
        .success();

    let mut terminal = env.terminal(&["branch", "feat/x"]);
    wait_for_the_whole_question(&mut terminal, "enter confirm");
    press(&mut terminal, &[SPACE, DOWN, DOWN, DOWN, DOWN, DOWN, DOWN]);
    press(&mut terminal, &[DOWN, SPACE, ENTER]);
    expect(&mut terminal, "✔ Repos to move · r1, backend (api)\r\n");
    wait_for_the_whole_question(&mut terminal, "? Location of r1");
    press(&mut terminal, &[CTRL_C]);

    assert_eq!(finish_with_code(terminal).0, 130);
}

#[test]
fn branch_at_a_terminal_keeps_the_inherited_locations_on_enter() {
    let env = env_across_machines();

    let mut terminal = env.terminal(&["branch", "feat/x"]);
    wait_for_the_whole_question(&mut terminal, "enter confirm");
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "✔ Repos to move · none\r\n");
    let printed = finish(terminal);

    assert!(!printed.contains("Location of"), "{printed}");
    let there = env.machine_root().join("workspaces/deeptree/feat-x");
    assert!(there.join("backend").is_dir());
    assert!(!env.read("projects/deeptree.yaml").contains("workspaces"));
}

#[test]
fn branch_at_a_terminal_asks_again_after_an_answer_it_cannot_use() {
    let env = env_across_machines();

    let mut terminal = env.terminal(&["branch", "feat/x"]);
    wait_for_the_whole_question(&mut terminal, "enter confirm");
    press(&mut terminal, &[DOWN, SPACE, ENTER]);
    expect(&mut terminal, "? Location of backend (api)");
    expect(&mut terminal, "  Another machine…");
    press(&mut terminal, &[DOWN, DOWN, ENTER]);
    expect(
        &mut terminal,
        &format!("✔ Location of backend (api) · Another machine…\r\n{ANSWER_ERASED}"),
    );
    type_line(&mut terminal, "? Machine", "unreachable");
    expect(
        &mut terminal,
        &format!(
            "✔ Machine · unreachable\r\n{ANSWER_ERASED}  \
             ▲ cannot run commands on `unreachable` over ssh"
        ),
    );
    expect(&mut terminal, "? Location of backend (api)");
    press(&mut terminal, &[DOWN, ENTER]);
    expect(&mut terminal, "✔ Location of backend (api) · local\r\n");
    finish(terminal);

    assert!(env.workspace_dir("feat-x").join("backend").is_dir());
}

#[test]
fn ctrl_c_at_the_repos_to_move_or_a_location_creates_nothing() {
    let env = env_across_machines();

    for answered in [false, true] {
        let mut terminal = env.terminal(&["branch", "feat/x"]);
        wait_for_the_whole_question(&mut terminal, "enter confirm");
        let cancelled = if answered {
            press(&mut terminal, &[DOWN, SPACE, ENTER]);
            wait_for_the_whole_question(&mut terminal, "enter select");
            "✖ Location of backend (api) · cancelled"
        } else {
            "✖ Repos to move · cancelled"
        };
        press(&mut terminal, &[CTRL_C]);
        expect(&mut terminal, cancelled);
        let (code, rest) = finish_with_code(terminal);

        assert_eq!(code, 130, "{rest:?}");
        assert!(!env.workspace_dir("feat-x").exists());
        assert!(!env.read("projects/deeptree.yaml").contains("workspaces"));
    }
}

#[test]
fn branch_at_a_terminal_asks_nothing_when_every_repo_lives_on_one_machine() {
    let env = Env::with_repos(&["frontend", "backend"]);

    let printed = finish(env.terminal(&["branch", "feat/x"]));

    assert!(!printed.contains("Repos to move"), "{printed}");
    assert!(env.workspace_dir("feat-x").join("backend").is_dir());
}

#[test]
fn a_terminal_with_a_location_flag_or_an_existing_workspace_asks_nothing() {
    let env = env_across_machines();

    let printed = finish(env.terminal(&["branch", "feat/x", "--location", "api=vm"]));
    assert!(!printed.contains("Repos to move"), "{printed}");
    let printed = finish(env.terminal(&["checkout", "feat/x"]));
    assert!(!printed.contains("Repos to move"), "{printed}");
}

#[test]
fn pr_review_at_a_terminal_asks_where_each_repo_lives_after_the_pull_requests() {
    let env = Env::with_a_pull_request();
    env.octok(&["repo", "set", "agent", "--location", "vm"])
        .assert()
        .success();

    env.write_ssh_config("Host vm\n");
    env.describe_machine_to_ssh();

    let args = ["pr", "review", "--pr", "backend=12"];
    let mut terminal = env.terminal(&args);
    wait_for_the_whole_question(&mut terminal, "enter confirm");
    press(&mut terminal, &[DOWN, SPACE, ENTER]);
    expect(&mut terminal, "✔ Repos to move · backend\r\n");
    wait_for_the_whole_question(&mut terminal, "? Location of backend");
    press(&mut terminal, &[DOWN, ENTER]);
    expect(&mut terminal, "✔ Location of backend · vm\r\n");
    finish(terminal);

    let there = env.machine_root().join("workspaces/deeptree/pr-backend-12");
    assert!(there.join("backend").is_dir());
    assert!(there.join("agent").is_dir());
    assert!(env.workspace_dir("pr-backend-12").join("frontend").is_dir());
}

#[test]
fn pr_review_checks_the_locations_before_it_asks_gh() {
    let env = Env::with_a_pull_request();

    env.octok(&[
        "pr",
        "review",
        "--pr",
        "backend=99",
        "--location",
        "nope=vm",
    ])
    .assert()
    .code(3)
    .stderr(predicate::str::contains("repo `nope` is not registered"));
}

#[test]
fn a_location_that_moves_nothing_is_accepted_on_an_existing_workspace() {
    let env = Env::with_repos(&["frontend", "backend"]);
    env.octok(&["branch", "feat/x"]).assert().success();

    for args in [
        &["checkout", "feat/x", "--location", "local"][..],
        &[
            "checkout",
            "feat/x",
            "--location",
            "local",
            "--location",
            "backend=local",
        ],
    ] {
        env.octok(args).assert().success();
    }

    assert!(!env.read("projects/deeptree.yaml").contains("workspaces"));
}

#[test]
fn unregistering_a_repo_deletes_its_clone_made_for_a_workspace_deleted_by_hand() {
    let env = Env::with_repos(&["frontend", "backend"]);
    let remote_cache = env.machine_root().join("cache/deeptree/backend.git");
    env.octok(&["branch", "feat/x", "--location", "backend=vm"])
        .assert()
        .success();
    fs::remove_dir_all(env.workspace_dir("feat-x")).unwrap();
    fs::remove_dir_all(env.machine_root().join("workspaces/deeptree/feat-x")).unwrap();

    env.octok(&["repo", "rm", "backend"]).assert().success();

    assert!(!remote_cache.exists());
}

#[test]
fn branch_at_a_terminal_checks_the_branch_name_before_asking() {
    let env = env_across_machines();

    let (code, printed) = finish_with_code(env.terminal(&["branch", "bad name"]));

    assert_eq!(code, 2, "{printed}");
    assert!(!printed.contains("Repos to move"), "{printed}");
}

#[test]
fn a_branch_that_fails_forgets_the_location_it_asked_for() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    let url = env.remote_with_branch("frontend", "feat/taken");
    env.octok(&["repo", "add", &url]).assert().success();

    env.octok(&["branch", "feat/taken", "--location", "vm"])
        .assert()
        .code(5)
        .stderr(predicate::str::contains("already exists on the remote"));

    let project_file = env.read("projects/deeptree.yaml");
    assert!(!project_file.contains("workspaces"), "{project_file}");
    assert!(
        !env.machine_root()
            .join("cache/deeptree/frontend.git")
            .exists()
    );
}

#[test]
fn repo_add_at_a_terminal_asks_for_what_the_flags_leave_out() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    let url = env.remote_with_branch("frontend", "develop");
    let origin = env.remote_dir("frontend");
    git(&origin, &["branch", "Staging"]);
    for year in 2021..=2026 {
        commit_on_new_branch(
            &origin,
            &format!("feat/{year}"),
            &format!("{year}-06-01T00:00:00Z"),
        );
    }
    git(&origin, &["checkout", "--quiet", "main"]);

    let mut terminal = env.terminal(&["repo", "add", &url]);
    type_line(&mut terminal, "? Alias (frontend)", "fe");
    expect(&mut terminal, "✔ Alias · fe\r\n");
    expect(&mut terminal, "❯ local (project default)");
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "✔ Location · local\r\n");
    expect(&mut terminal, "✔ Cloned frontend\r\n");
    expect(
        &mut terminal,
        "❯ main (project default)\r\n  Staging\r\n  develop\r\n  feat/2026\r\n  \
         feat/2025\r\n  feat/2024\r\n  feat/2023\r\n",
    );
    wait_for_the_whole_question(&mut terminal, "enter select  ↓ more");
    press(&mut terminal, &["dev"]);
    expect(&mut terminal, "❯ develop");
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "✔ Base branch · develop\r\n");
    let printed = finish(terminal);

    assert!(
        printed.contains("added `frontend (fe)` to deeptree"),
        "{printed}"
    );
    let repos: serde_json::Value =
        serde_json::from_str(&env.stdout(&["repo", "ls", "--json"])).unwrap();
    assert_eq!(repos["repos"][0]["key"], "frontend");
    assert_eq!(repos["repos"][0]["alias"], "fe");
    assert_eq!(repos["repos"][0]["base"], "develop");
    assert_eq!(repos["repos"][0]["location"], "local");
}

#[test]
fn repo_add_at_a_terminal_with_enter_on_everything_saves_what_the_flags_would() {
    let asked = Env::new();
    let plain = Env::new();
    for env in [&asked, &plain] {
        env.octok(&["project", "init", "deeptree", "--base", "main"])
            .assert()
            .success();
    }
    let url = asked.remote("frontend");

    let mut terminal = asked.terminal(&["repo", "add", &url]);
    type_line(&mut terminal, "? Alias (frontend)", "");
    expect(&mut terminal, "✔ Alias · frontend\r\n");
    expect(&mut terminal, "❯ local (project default)");
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "❯ main (project default)");
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "✔ Base branch · main\r\n");
    finish(terminal);
    plain.octok(&["repo", "add", &url]).assert().success();

    assert_eq!(
        asked.read("projects/deeptree.yaml"),
        plain.read("projects/deeptree.yaml")
    );
}

#[test]
fn repo_add_at_a_terminal_asks_again_after_an_answer_it_cannot_use() {
    let env = Env::with_repos(&["frontend"]);
    let key = env.describe_machine_to_ssh();
    let url = env.remote("backend");
    env.write_ssh_config("Host vm other-vm\nHost *.internal\n");

    // Wide enough for the ssh summary, whose key path is in a temporary folder, on one row.
    let mut terminal = env.terminal_sized(200, &["repo", "add", &url]);
    type_line(&mut terminal, "? Alias (backend)", "frontend");
    expect(&mut terminal, "  ▲ alias `frontend` is already used");
    press(&mut terminal, &[&"\x7f".repeat("frontend".len())]);
    type_line(&mut terminal, "? Alias (backend)", "be");
    expect(&mut terminal, "✔ Alias · be\r\n");
    expect(
        &mut terminal,
        "❯ local (project default)\r\n  vm\r\n  other-vm\r\n  Another machine…\r\n",
    );
    press(&mut terminal, &[DOWN, DOWN, DOWN, ENTER]);
    expect(
        &mut terminal,
        &format!("✔ Location · Another machine…\r\n{ANSWER_ERASED}"),
    );
    type_line(&mut terminal, "? Machine", "unreachable");
    expect(
        &mut terminal,
        &format!(
            "✔ Machine · unreachable\r\n{ANSWER_ERASED}  \
             ▲ cannot run commands on `unreachable` over ssh"
        ),
    );
    expect(&mut terminal, "❯ local (project default)");
    press(&mut terminal, &[DOWN, ENTER]);
    terminal
        .exp_string(&format!(
            "ssh reaches `vm` as ubuntu@10.0.0.5, port 2222, key {}",
            key.display()
        ))
        .unwrap();
    expect(&mut terminal, "✔ Cloned backend\r\n");
    expect(
        &mut terminal,
        "❯ main (project default)\r\n  Another branch…\r\n",
    );
    press(&mut terminal, &[DOWN, ENTER]);
    expect(
        &mut terminal,
        &format!("✔ Base branch · Another branch…\r\n{ANSWER_ERASED}"),
    );
    type_line(&mut terminal, "? Branch", "not a branch");
    expect(&mut terminal, "  ▲ invalid branch `not a branch`");
    press(&mut terminal, &[&"\x7f".repeat("not a branch".len())]);
    type_line(&mut terminal, "? Branch", "main");
    expect(&mut terminal, "✔ Branch · main\r\n");
    let printed = finish(terminal);

    assert!(
        printed.contains("added `backend (be)` to deeptree"),
        "{printed}"
    );
    assert!(
        env.machine_root()
            .join("cache/deeptree/backend.git")
            .is_dir()
    );
    let log = fs::read_to_string(env.machine_file("ssh.log")).unwrap();
    assert!(log.contains("for-each-ref"), "{log}");
}

#[test]
fn repo_add_at_a_terminal_never_asks_for_the_name() {
    let env = Env::with_repos(&["frontend"]);
    let url = env.remote_url("frontend");

    let mut terminal = env.terminal(&["repo", "add", &url]);
    let printed = terminal.exp_eof().unwrap();
    assert!(
        printed.contains("repo `frontend` is already registered"),
        "{printed}"
    );
    assert!(printed.contains("--name"), "{printed}");
    assert!(!printed.contains("? "), "{printed}");

    let mut terminal = env.terminal(&["repo", "add", &url, "--name", "second"]);
    type_line(&mut terminal, "? Alias (second)", "");
    expect(&mut terminal, "❯ local (project default)");
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "❯ main (project default)");
    press(&mut terminal, &[ENTER]);
    let printed = finish(terminal);
    assert!(printed.contains("added `second` to deeptree"), "{printed}");
}

#[test]
fn repo_add_at_a_terminal_with_every_flag_asks_nothing() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    let url = env.remote("frontend");

    let terminal = env.terminal(&[
        "repo",
        "add",
        &url,
        "--name",
        "dashboard",
        "--alias",
        "fe",
        "--base",
        "main",
        "--location",
        "local",
    ]);
    let printed = finish(terminal);

    assert!(!printed.contains("? "), "{printed}");
    assert!(
        printed.contains("added `dashboard (fe)` to deeptree"),
        "{printed}"
    );
}

#[test]
fn repo_add_at_a_terminal_shows_a_spinner_instead_of_git_progress() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    let url = env.remote_with_branch("frontend", "develop");

    let printed = finish(env.terminal(&[
        "repo",
        "add",
        &url,
        "--alias",
        "fe",
        "--base",
        "main",
        "--location",
        "local",
    ]));

    assert!(printed.contains("✔ Cloned frontend\r\n"), "{printed}");
    assert!(!printed.contains("[new branch]"), "{printed}");
    assert!(!printed.contains("From "), "{printed}");
}

#[test]
fn repo_add_at_a_terminal_says_which_clone_failed() {
    let env = Env::with_repos(&[]);
    let url = env.remote_url("missing");

    let terminal = env.terminal(&["repo", "add", &url, "--alias", "m", "--location", "local"]);
    let (code, printed) = finish_with_code(terminal);

    assert_eq!(code, 1, "{printed}");
    assert!(
        printed.contains("✖ Could not clone missing\r\n"),
        "{printed}"
    );
    assert!(printed.contains("error: "), "{printed}");
    assert!(printed.contains("git fetch"), "{printed}");
}

#[test]
fn repo_add_at_a_terminal_asks_before_using_a_base_missing_on_the_remote() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    let url = env.remote("frontend");
    let flags = ["--alias", "fe", "--location", "local"];
    let question =
        "? branch `release` is not on the remote of `frontend`. Use it as base\r\n  anyway?";

    let mut terminal = env.terminal(&[&["repo", "add", url.as_str()], &flags[..]].concat());
    expect(&mut terminal, "  Another branch…\r\n");
    press(&mut terminal, &[DOWN, ENTER]);
    type_line(&mut terminal, "? Branch", "release");
    expect(&mut terminal, question);
    expect(&mut terminal, "No");
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "has no branch `release` on its remote");
    let (code, printed) = finish_with_code(terminal);
    assert_eq!(code, 3, "{printed}");
    assert!(!env.read("projects/deeptree.yaml").contains("frontend"));
    assert!(!env.dir.path().join("cache/deeptree/frontend.git").exists());

    let mut terminal = env.terminal(
        &[
            &["repo", "add", url.as_str(), "--base", "release"],
            &flags[..],
        ]
        .concat(),
    );
    wait_for_the_whole_question(&mut terminal, question);
    press(&mut terminal, &["y"]);
    expect(&mut terminal, "Use it as base\r\n  anyway? · Yes\r\n");
    finish(terminal);
    assert!(env.read("projects/deeptree.yaml").contains("base: release"));
}

#[test]
fn repo_add_at_a_terminal_checks_the_flags_before_asking() {
    let env = Env::with_repos(&["frontend"]);
    let url = env.remote("backend");

    let (code, printed) =
        finish_with_code(env.terminal(&["repo", "add", &url, "--base", "not a branch"]));
    assert_eq!(code, 2, "{printed}");
    assert!(
        printed.contains("error: invalid branch `not a branch`"),
        "{printed}"
    );

    let (code, used) =
        finish_with_code(env.terminal(&["repo", "add", &url, "--alias", "frontend"]));
    assert_eq!(code, 5, "{used}");
    assert!(
        used.contains("error: alias `frontend` is already used"),
        "{used}"
    );

    for shown in [printed, used] {
        assert!(!shown.contains("? "), "{shown}");
        assert!(!shown.contains("Cloning"), "{shown}");
        assert!(!shown.contains("Could not clone"), "{shown}");
    }
    assert!(!env.dir.path().join("cache/deeptree/backend.git").exists());
}

#[test]
fn repo_set_at_a_terminal_asks_before_using_a_base_missing_on_the_remote() {
    let env = Env::with_repos(&["frontend"]);
    let question =
        "? branch `release` is not on the remote of `frontend`. Use it as base\r\n  anyway?";

    let mut terminal = env.terminal(&["repo", "set", "frontend", "--base", "release"]);
    wait_for_the_whole_question(&mut terminal, question);
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "Use it as base\r\n  anyway? · No\r\n");
    let (code, printed) = finish_with_code(terminal);
    assert_eq!(code, 3, "{printed}");
    assert!(
        printed.contains("has no branch `release` on its remote"),
        "{printed}"
    );
    assert!(!env.read("projects/deeptree.yaml").contains("release"));

    let mut terminal = env.terminal(&["repo", "set", "frontend", "--base", "release"]);
    wait_for_the_whole_question(&mut terminal, question);
    press(&mut terminal, &["y"]);
    expect(&mut terminal, "Use it as base\r\n  anyway? · Yes\r\n");
    finish(terminal);
    assert!(env.read("projects/deeptree.yaml").contains("base: release"));
}

#[test]
fn ctrl_c_at_the_base_question_leaves_no_clone() {
    let env = Env::with_repos(&[]);
    let url = env.remote("frontend");

    let mut terminal = env.terminal(&["repo", "add", &url, "--alias", "fe", "--location", "local"]);
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[CTRL_C]);
    expect(&mut terminal, "✖ Base branch · cancelled");
    let (code, rest) = finish_with_code(terminal);

    assert_eq!(code, 130, "{rest:?}");
    assert!(!rest.contains("error:"), "{rest:?}");
    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"],
        serde_json::json!([])
    );
    assert!(!env.dir.path().join("cache/deeptree/frontend.git").exists());
}

#[test]
fn ctrl_c_while_cloning_leaves_the_cursor_visible_and_nothing_registered() {
    let env = Env::with_repos(&[]);
    let url = env.remote("frontend");

    let args = ["repo", "add", &url, "--alias", "fe", "--location", "local"];
    let mut terminal = env.terminal_with_slow("git", "fetch", &args);
    expect(&mut terminal, "Cloning frontend…");
    press(&mut terminal, &[CTRL_C]);
    let (code, rest) = finish_with_code(terminal);

    assert_eq!(code, 130, "{rest:?}");
    assert!(
        rest.ends_with("\r\x1b[2K\x1b[31m✖ Cloning frontend… · cancelled\x1b[0m\r\n\x1b[?25h"),
        "{rest:?}"
    );
    assert!(!rest.contains("^C"), "{rest:?}");
    assert!(!rest.contains("error:"), "{rest:?}");
    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"],
        serde_json::json!([])
    );
    assert!(!env.dir.path().join("cache/deeptree/frontend.git").exists());
    env.octok(&["repo", "add", &url]).assert().success();
}

/// A `program` in `bin` that waits 5 seconds on each call with `word`, then runs the one of `path`.
/// `octok` run by a shell that first makes the terminal `columns` wide.
fn sized(columns: u16, octok: Command) -> Command {
    let mut sized = Command::new("sh");
    sized
        .args(["-c", "stty cols \"$0\" rows 40 && exec \"$@\""])
        .arg(columns.to_string())
        .arg(octok.get_program())
        .args(octok.get_args());
    for (name, value) in octok.get_envs() {
        match value {
            Some(value) => sized.env(name, value),
            None => sized.env_remove(name),
        };
    }
    sized
}

fn write_slow(bin: &Path, program: &str, word: &str, path: &OsStr) {
    let real = Command::new("sh")
        .args(["-c", &format!("command -v {program}")])
        .env("PATH", path)
        .output()
        .unwrap();
    let real = String::from_utf8(real.stdout).unwrap();
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in *\" {word} \"*) sleep 5 ;; esac\nexec '{}' \"$@\"\n",
        real.trim()
    );
    fs::create_dir_all(bin).unwrap();
    let fake = bin.join(program);
    fs::write(&fake, script).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn project_init_at_a_terminal_asks_for_the_base_and_the_location() {
    let env = Env::new();
    let key = env.describe_machine_to_ssh();
    env.write_ssh_config("Host vm other-vm\nHost *.internal\n");

    // Wide enough for the ssh summary, whose key path is in a temporary folder, on one row.
    let mut terminal = env.terminal_sized(200, &["project", "init", "deeptree"]);
    type_line(&mut terminal, "? Base branch (staging)", "not a branch");
    expect(&mut terminal, "  ▲ invalid branch `not a branch`");
    press(&mut terminal, &[&"\x7f".repeat("not a branch".len())]);
    type_line(&mut terminal, "? Base branch (staging)", "main");
    expect(&mut terminal, "✔ Base branch · main");
    expect(
        &mut terminal,
        "❯ local (default)\r\n  vm\r\n  other-vm\r\n  Another machine…\r\n",
    );
    expect(&mut terminal, "↑↓ move · type to filter · enter select");
    press(&mut terminal, &[DOWN, ENTER]);
    expect(&mut terminal, "✔ Location · vm");
    terminal
        .exp_string(&format!(
            "ssh reaches `vm` as ubuntu@10.0.0.5, port 2222, key {}",
            key.display()
        ))
        .unwrap();
    let printed = finish(terminal);

    assert!(
        printed.contains("created project `deeptree` (base: main)"),
        "{printed}"
    );
    assert!(
        printed.contains(&format!("its repos live at {}", env.machine_location("vm"))),
        "{printed}"
    );
    assert!(env.machine_root().is_dir());
}

#[test]
fn project_init_at_a_terminal_types_another_machine() {
    let env = Env::new();
    env.describe_machine_to_ssh();
    env.write_ssh_config("Host vm\n");

    let mut terminal = env.terminal(&["project", "init", "deeptree"]);
    type_line(&mut terminal, "? Base branch (staging)", "");
    expect(&mut terminal, "  Another machine…\r\n");
    press(&mut terminal, &[DOWN, DOWN, ENTER]);
    expect(
        &mut terminal,
        &format!("✔ Location · Another machine…\r\n{ANSWER_ERASED}"),
    );
    type_line(&mut terminal, "? Machine", "  ");
    expect(
        &mut terminal,
        "  ▲ invalid location ``: the host is missing",
    );
    press(&mut terminal, &["\x7f\x7f"]);
    type_line(&mut terminal, "? Machine", "vm:projects");
    expect(&mut terminal, "✔ Machine · vm:projects");
    terminal.exp_string("ssh reaches `vm` as ubuntu@").unwrap();
    let printed = finish(terminal);

    let location = format!("vm:{}", env.machine_home().join("projects").display());
    assert!(
        printed.contains(&format!("its repos live at {location}")),
        "{printed}"
    );
}

#[test]
fn project_init_at_a_terminal_asks_the_location_again_when_a_machine_is_unreachable() {
    let env = Env::new();
    env.describe_machine_to_ssh();
    env.write_ssh_config("Host unreachable vm\n");

    let mut terminal = env.terminal(&["project", "init", "deeptree"]);
    type_line(&mut terminal, "? Base branch (staging)", "");
    expect(&mut terminal, "  Another machine…\r\n");
    press(&mut terminal, &[DOWN, ENTER]);
    expect(&mut terminal, "✔ Location · unreachable");
    expect(
        &mut terminal,
        "  ▲ cannot run commands on `unreachable` over ssh",
    );
    expect(
        &mut terminal,
        "❯ local (default)\r\n  unreachable\r\n  vm\r\n",
    );
    press(&mut terminal, &[DOWN, DOWN, ENTER]);
    expect(&mut terminal, "✔ Location · vm");
    let printed = finish(terminal);

    assert!(
        printed.contains(&format!("its repos live at {}", env.machine_location("vm"))),
        "{printed}"
    );
}

#[test]
fn project_init_at_a_terminal_with_no_ssh_config_lists_local_and_another_machine() {
    let env = Env::new();

    let mut terminal = env.terminal(&["project", "init", "deeptree"]);
    type_line(&mut terminal, "? Base branch (staging)", "   ");
    expect(&mut terminal, "✔ Base branch · staging\r\n");
    expect(
        &mut terminal,
        "❯ local (default)\r\n  Another machine…\r\n  ↑↓ move",
    );
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "✔ Location · local");
    let printed = finish(terminal);

    assert!(printed.contains("(base: staging)"), "{printed}");
    assert!(!env.read("projects/deeptree.yaml").contains("location"));
}

#[test]
fn project_init_at_a_terminal_with_every_flag_asks_nothing() {
    let env = Env::new();

    let terminal = env.terminal(&[
        "project",
        "init",
        "deeptree",
        "--base",
        "main",
        "--location",
        "local",
    ]);
    let printed = finish(terminal);

    assert!(!printed.contains("]: "), "{printed}");
    assert!(printed.contains("(base: main)"), "{printed}");
}

#[test]
fn project_init_without_a_terminal_uses_staging_and_this_machine() {
    let env = Env::new();

    env.octok(&["project", "init", "deeptree"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "created project `deeptree` (base: staging)",
        ));

    let project = env.read("projects/deeptree.yaml");
    assert!(project.contains("base: staging"), "{project}");
    assert!(!project.contains("location"), "{project}");
}

#[test]
fn ctrl_c_at_a_question_ends_with_a_red_line_and_creates_nothing() {
    let env = Env::new();

    let mut terminal = env.terminal_in_color(&["project", "init", "deeptree"]);
    wait_for_the_whole_question(&mut terminal, "Base branch");
    press(&mut terminal, &[CTRL_C]);
    expect(&mut terminal, "\x1b[31m✖ Base branch · cancelled\x1b[0m");
    let (code, rest) = finish_with_code(terminal);

    assert_eq!(code, 130, "{rest:?}");
    assert!(rest.ends_with("\x1b[?25h"), "{rest:?}");
    assert!(!rest.contains("error:"), "{rest:?}");
    assert!(!env.dir.path().join("projects/deeptree.yaml").exists());
}

#[test]
fn sigint_at_a_question_shows_the_cursor_again_and_creates_nothing() {
    let env = Env::new();

    let mut terminal = env.terminal(&["project", "init", "deeptree"]);
    wait_for_the_whole_question(&mut terminal, "? Base branch (staging)");
    terminal.process_mut().signal(Signal::SIGINT).unwrap();
    let (code, rest) = finish_with_code(terminal);

    assert_eq!(code, 130, "{rest:?}");
    assert!(rest.ends_with("\x1b[?25h"), "{rest:?}");
    assert!(!rest.contains("error:"), "{rest:?}");
    assert!(!env.dir.path().join("projects/deeptree.yaml").exists());
}

#[test]
fn project_init_at_a_terminal_without_stderr_asks_nothing() {
    let env = Env::new();
    let stderr = fs::File::create(env.machine_file("stderr.log")).unwrap();

    let mut octok = env.terminal_command(&["project", "init", "deeptree"]);
    octok.stderr(stderr);
    let printed = finish(spawn_command(octok, Some(TERMINAL_TIMEOUT_MS)).unwrap());

    assert!(
        printed.contains("created project `deeptree` (base: staging)"),
        "{printed}"
    );
    assert!(!env.read("projects/deeptree.yaml").contains("location"));
    assert_eq!(
        fs::read_to_string(env.machine_file("stderr.log")).unwrap(),
        ""
    );
}

#[test]
fn no_color_at_a_terminal_prints_no_colour() {
    let env = Env::new();

    let mut terminal = env.terminal(&["project", "init", "deeptree"]);
    let mut shown = expect(&mut terminal, "? Base branch (staging)");
    press(&mut terminal, &[ENTER]);
    shown += &expect(&mut terminal, "❯ local (default)");
    press(&mut terminal, &[ENTER]);
    shown += &finish(terminal);

    let colour = predicate::str::is_match("\x1b\\[[0-9;]*m").unwrap();
    assert!(!colour.eval(&shown), "{shown:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_terminal_without_utf8_shows_ascii_symbols() {
    let env = Env::new();

    let mut terminal = env.terminal_with(&[("LANG", "C")], &["project", "init", "deeptree"]);
    type_line(&mut terminal, "? Base branch (staging)", "main");
    terminal.exp_string("v Base branch - main").unwrap();
    terminal.exp_string("> local (default)").unwrap();
    terminal
        .exp_string("up/down move - type to filter - enter select")
        .unwrap();
    press(&mut terminal, &[ENTER]);
    finish(terminal);
}

/// Prints `ready` once it has started a `sleep` and written its pid to `sleep.pid`.
const SLEEP_IN_BACKGROUND: &str = "sleep 300 & echo $! > sleep.pid; echo ready; wait";

/// An `octok up` left running, with what it prints on stdout.
struct Up {
    octok: Child,
    stdout: BufReader<ChildStdout>,
}

impl Up {
    fn start(env: &Env) -> Self {
        Self::start_with(env, &["up", "--branch", "feat/login"])
    }

    fn start_with(env: &Env, args: &[&str]) -> Self {
        let mut octok = env
            .octok(args)
            // Not the terminal of whoever runs the tests.
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(octok.stdout.take().unwrap());
        Self { octok, stdout }
    }

    fn wait_for_line(&mut self, wanted: &str) {
        self.wait_for_lines(&[wanted]);
    }

    /// Waits for every line of `wanted`, in any order.
    fn wait_for_lines(&mut self, wanted: &[&str]) {
        let mut missing = wanted.to_vec();
        let mut line = String::new();
        while !missing.is_empty() {
            line.clear();
            let read = self.stdout.read_line(&mut line).unwrap();
            assert_ne!(read, 0, "octok ended before printing {missing:?}");
            missing.retain(|wanted| line.trim_end() != *wanted);
        }
    }

    fn signal(&self, signal: &str) {
        let pid = self.octok.id().to_string();
        let sent = Command::new("kill").args([signal, &pid]).status().unwrap();
        assert!(sent.success());
    }

    /// Waits for `octok` to end and returns its exit code and what it printed on stderr.
    fn finish(self) -> (Option<i32>, String) {
        let output = self.octok.wait_with_output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        (output.status.code(), stderr)
    }
}

/// The workspace `feat-login` with one repo that sleeps once `octok up` has started it.
struct Sleeping {
    env: Env,
    repo: &'static str,
    /// Holds the pid of the `sleep` that the run command started.
    pid_file: PathBuf,
}

impl Sleeping {
    /// The repo `frontend`, on this machine.
    fn here() -> Self {
        let env = Env::with_repos(&["frontend"]);
        let pid_file = env.workspace_dir("feat-login").join("frontend/sleep.pid");
        Self::new(env, "frontend", pid_file)
    }

    /// The repo `backend`, on the other machine.
    fn on_the_other_machine() -> Self {
        let env = Env::with_repos(&[]);
        env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
            .assert()
            .success();
        let checkouts = env.machine_root().join("workspaces/deeptree/feat-login");
        Self::new(env, "backend", checkouts.join("backend/sleep.pid"))
    }

    fn new(env: Env, repo: &'static str, pid_file: PathBuf) -> Self {
        env.octok(&["repo", "set", repo, "--run", SLEEP_IN_BACKGROUND])
            .assert()
            .success();
        env.octok(&["branch", "feat/login"]).assert().success();
        Self {
            env,
            repo,
            pid_file,
        }
    }

    /// Starts `octok up` and waits for the repo to say `ready`.
    fn up(&self) -> Up {
        let mut up = Up::start(&self.env);
        up.wait_for_line(&format!("{} | ready", self.repo));
        up
    }

    fn is_running(&self) -> bool {
        let pid = fs::read_to_string(&self.pid_file).unwrap();
        Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    /// The `sleep` is gone, at the latest a moment from now.
    fn assert_stopped(&self) {
        self.assert_stopped_within(Duration::from_secs(5));
    }

    fn assert_stopped_within(&self, limit: Duration) {
        let deadline = Instant::now() + limit;
        while self.is_running() {
            assert!(Instant::now() < deadline, "the sleep is still running");
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// `signal` sent to `octok up` stops the repo, and octok says so.
    fn assert_stopped_by(&self, signal: &str) {
        let up = self.up();
        up.signal(signal);
        let (code, stderr) = up.finish();

        assert_eq!(code, Some(130), "{signal}: {stderr}");
        let stopped = format!("stopping...\n{} | stopped\n", self.repo);
        assert!(stderr.contains(&stopped), "{signal}: {stderr}");
        self.assert_stopped();
    }

    /// The repo stops by itself when `octok up` is killed, with no chance to stop it.
    fn assert_stopped_when_octok_is_killed(&self) {
        let up = self.up();
        up.signal("-KILL");
        up.finish();

        self.assert_stopped();
    }
}

/// `octok up` of the repo `frontend` with the log path `logs`, whose copies wait for the test:
/// the `n`th copy writes a line to `copies.log`, then waits for the file `go-<n>`.
/// The `rsync` that a local copy starts as its other end, `--server`, does not wait.
struct SlowCopies {
    env: Env,
    dir: TempDir,
}

impl SlowCopies {
    fn new(run: &str) -> Self {
        let env = Env::with_repos(&["frontend"]);
        env.octok(&["repo", "set", "frontend", "--run", run, "--log", "logs"])
            .assert()
            .success();
        env.octok(&["branch", "feat/login"]).assert().success();
        let slow = Self {
            env,
            dir: TempDir::new().unwrap(),
        };
        slow.install_rsync();
        slow
    }

    fn install_rsync(&self) {
        let real = Command::new("sh")
            .args(["-c", "command -v rsync"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap();
        let dir = self.dir.path().display();
        let script = format!(
            "#!/bin/sh\ncase $1 in --version | --server) exec '{real}' \"$@\" ;; esac\n\
             echo copy >> '{dir}/copies.log'\nn=$(wc -l < '{dir}/copies.log')\n\
             until [ -e \"{dir}/go-$((n))\" ]; do sleep 0.1; done\nexec '{real}' \"$@\"\n",
            real = real.trim_end(),
        );
        let fake = self.dir.path().join("bin/rsync");
        fs::create_dir_all(fake.parent().unwrap()).unwrap();
        fs::write(&fake, script).unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Starts `octok <args>` in a process group of its own, as a shell does, with its output in files.
    fn start(&self, args: &[&str]) -> Child {
        let mut path = OsString::from(self.dir.path().join("bin"));
        path.push(":");
        path.push(env::var_os("PATH").unwrap_or_default());
        self.env
            .octok(args)
            .env("PATH", path)
            .stdin(Stdio::null())
            .stdout(fs::File::create(self.dir.path().join("stdout")).unwrap())
            .stderr(fs::File::create(self.dir.path().join("stderr")).unwrap())
            .process_group(0)
            .spawn()
            .unwrap()
    }

    fn wait_for_copy(&self, n: usize) {
        self.wait_until(|| self.read("copies.log").lines().count() >= n, "copy");
    }

    fn wait_for_stopping(&self) {
        self.wait_until(|| self.read("stderr").contains("stopping..."), "stopping");
    }

    fn let_copy_end(&self, n: usize) {
        fs::write(self.dir.path().join(format!("go-{n}")), "").unwrap();
    }

    /// Waits for `octok` to end, killing its group if it does not within the limit of `wait_until`.
    fn finish(&self, octok: &mut Child) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while octok.try_wait().unwrap().is_none() {
            if Instant::now() > deadline {
                signal_group(octok, "-KILL");
                panic!("octok did not end: {}", self.read("stderr"));
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }

    fn wait_until(&self, done: impl Fn() -> bool, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(
                Instant::now() < deadline,
                "no {what}: {}",
                self.read("stderr")
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Sends `signal` to every process of the group `octok`, as a terminal does at Ctrl-C.
fn signal_group(octok: &Child, signal: &str) {
    let group = format!("-{}", octok.id());
    let sent = Command::new("kill")
        .args([signal, "--", &group])
        .status()
        .unwrap();
    assert!(sent.success());
}

#[test]
fn ctrl_c_during_a_copy_of_the_log_files_does_not_cut_it() {
    let slow = SlowCopies::new("mkdir -p logs && echo call > logs/a.log && sleep 300");
    let mut octok = slow.start(&["up", "--branch", "feat/login"]);

    slow.wait_for_copy(1);
    signal_group(&octok, "-INT");
    slow.wait_for_stopping();
    slow.let_copy_end(1);
    slow.wait_for_copy(2);
    signal_group(&octok, "-INT");
    slow.let_copy_end(2);
    slow.finish(&mut octok);

    let stderr = slow.read("stderr");
    assert!(!stderr.contains("warning"), "{stderr}");
    let copied = last_run_dir(&slow.env).join("repos/frontend/files/logs/a.log");
    assert_eq!(fs::read_to_string(copied).unwrap(), "call\n");
}

#[test]
fn a_stop_during_the_last_copy_keeps_how_the_repo_ended() {
    let slow = SlowCopies::new("mkdir -p logs && echo call > logs/a.log; exit 3");
    let mut octok = slow.start(&["up", "--branch", "feat/login", "--json"]);
    slow.wait_for_copy(1);

    let pid = octok.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-INT", &pid])
            .status()
            .unwrap()
            .success()
    );
    slow.wait_for_stopping();
    slow.let_copy_end(1);
    slow.finish(&mut octok);

    let stdout = slow.read("stdout");
    let exited = stdout
        .lines()
        .find(|line| line.contains(r#""event":"exited""#))
        .unwrap_or_else(|| panic!("no exited event: {stdout}"));
    let exited: serde_json::Value = serde_json::from_str(exited).unwrap();
    assert_eq!(exited["outcome"], "failed", "{exited}");
    assert_eq!(exited["code"], 3);
    let logs = slow.env.json(&["--json", "logs", "--branch", "feat/login"]);
    assert_eq!(logs["repos"][0]["outcome"], "failed");
}

#[test]
fn repo_set_changes_the_setup_and_run_commands() {
    let env = Env::with_repos(&["frontend"]);

    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--setup",
        "npm ci",
        "--run",
        "npm run dev -- --port 3000",
    ])
    .assert()
    .success();
    let yaml = env.read("projects/deeptree.yaml");
    assert!(yaml.contains("    setup: npm ci\n"), "{yaml}");
    assert!(
        yaml.contains("    run: npm run dev -- --port 3000\n"),
        "{yaml}"
    );

    env.octok(&["repo", "set", "frontend", "--no-setup", "--no-run"])
        .assert()
        .success();
    let yaml = env.read("projects/deeptree.yaml");
    assert!(!yaml.contains("setup"), "{yaml}");
    assert!(!yaml.contains("run"), "{yaml}");

    env.octok(&["repo", "set", "frontend", "--run", "x", "--no-run"])
        .assert()
        .code(2);
}

#[test]
fn repo_set_changes_the_build_and_the_inputs_and_checks_of_setup_and_build() {
    let env = Env::with_repos(&["frontend"]);

    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--setup",
        "npm ci",
        "--setup-inputs",
        "package-lock.json",
        "--setup-check",
        "test -d node_modules",
        "--build",
        "npm run build",
        "--build-inputs",
        ".,.env,app/",
        "--build-check",
        "test -f .next/BUILD_ID",
    ])
    .assert()
    .success()
    .stdout("updated `frontend` in deeptree\n");
    let yaml = env.read("projects/deeptree.yaml");
    assert!(
        yaml.contains("    setup: npm ci\n    setup_inputs:\n    - package-lock.json\n    setup_check: test -d node_modules\n    build: npm run build\n    build_inputs:\n    - '.'\n    - .env\n    - app\n    build_check: test -f .next/BUILD_ID\n"),
        "{yaml}"
    );

    env.octok(&["repo", "set", "frontend", "--build-inputs", "src"])
        .assert()
        .success();
    assert!(
        env.read("projects/deeptree.yaml")
            .contains("    build_inputs:\n    - src\n    build_check")
    );

    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--no-build-inputs",
        "--no-build-check",
    ])
    .assert()
    .success();
    let yaml = env.read("projects/deeptree.yaml");
    assert!(!yaml.contains("build_"), "{yaml}");
    assert!(yaml.contains("    build: npm run build\n"), "{yaml}");

    env.octok(&["repo", "set", "frontend", "--no-setup", "--no-build"])
        .assert()
        .success();
    let yaml = env.read("projects/deeptree.yaml");
    assert!(!yaml.contains("setup") && !yaml.contains("build"), "{yaml}");
}

#[test]
fn repo_set_refuses_inputs_and_checks_without_their_command() {
    let env = Env::with_repos(&["frontend"]);

    for (flag, value, setting, command) in [
        ("--setup-inputs", ".", "setup_inputs", "setup"),
        ("--setup-check", "true", "setup_check", "setup"),
        ("--build-inputs", ".", "build_inputs", "build"),
        ("--build-check", "true", "build_check", "build"),
    ] {
        env.octok(&["repo", "set", "frontend", flag, value])
            .assert()
            .code(2)
            .stderr(format!("error: repo `frontend` has `{setting}` but no `{command}` command: set one with `octok repo set frontend --{command} <command>`\n"));
        env.octok(&[
            "repo",
            "set",
            "frontend",
            flag,
            value,
            &format!("--no-{command}"),
        ])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(format!(
            "cannot be used with '--no-{command}'"
        )));
    }
    assert!(!env.read("projects/deeptree.yaml").contains("build"));
}

#[test]
fn repo_set_refuses_an_unusable_input_path() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "set", "frontend", "--build", "npm run build"])
        .assert()
        .success();

    for (paths, refused, reason) in [
        ("/etc", "/etc", "must be relative to the checkout"),
        ("src,../shared", "../shared", "must not contain `..`"),
        ("src,,app", "", "must not be empty"),
        ("", "", "must not be empty"),
    ] {
        env.octok(&["repo", "set", "frontend", "--build-inputs", paths])
            .assert()
            .code(2)
            .stderr(format!(
                "error: invalid input path `{refused}` of repo `frontend`: {reason}\n"
            ));
    }
    assert!(!env.read("projects/deeptree.yaml").contains("build_inputs"));
}

#[test]
fn repo_set_settings_of_setup_and_build_cannot_be_for_one_branch() {
    let env = Env::with_repos(&["frontend"]);

    for args in [
        &["--build", "npm run build"][..],
        &["--no-build"],
        &["--setup-inputs", "."],
        &["--no-setup-inputs"],
        &["--setup-check", "true"],
        &["--no-setup-check"],
        &["--build-inputs", "."],
        &["--no-build-inputs"],
        &["--build-check", "true"],
        &["--no-build-check"],
    ] {
        let mut command = vec!["repo", "set", "frontend", "--run", "x"];
        command.extend_from_slice(args);
        command.extend_from_slice(&["--branch", "feat/login"]);
        env.octok(&command)
            .assert()
            .code(2)
            .stderr(predicate::str::contains(
                "cannot be used with '--branch <BRANCH>'",
            ));
    }
    let yaml = env.read("projects/deeptree.yaml");
    assert!(
        !yaml.contains("build") && !yaml.contains("workspaces"),
        "{yaml}"
    );
}

#[test]
fn repo_set_with_a_branch_changes_the_run_command_of_that_workspace_only() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--alias",
        "web",
        "--run",
        "echo 3000",
    ])
    .assert()
    .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    env.octok(&["branch", "feat/other"]).assert().success();
    let up = |branch: &str| env.stdout(&["up", "--branch", branch]);

    env.octok(&[
        "repo",
        "set",
        "web",
        "--run",
        "echo 3001",
        "--branch",
        "feat/login",
    ])
    .assert()
    .success()
    .stdout("updated `frontend` in workspace `feat/login` of deeptree\n");
    let yaml = env.read("projects/deeptree.yaml");
    assert!(
        yaml.contains(
            "workspaces:\n  feat-login:\n    repos:\n      frontend:\n        run: echo 3001\n"
        ),
        "{yaml}"
    );
    assert!(up("feat/login").contains("web | 3001\n"));
    assert!(up("feat/other").contains("web | 3000\n"));

    env.octok(&["repo", "set", "web", "--no-run", "--branch", "feat/login"])
        .assert()
        .success();
    assert!(up("feat/login").contains("web | 3000\n"));
    assert!(!env.read("projects/deeptree.yaml").contains("workspaces"));

    env.octok(&["repo", "set", "web", "--branch", "feat/login"])
        .assert()
        .code(2);
    env.octok(&[
        "repo",
        "set",
        "web",
        "--run",
        "x",
        "--alias",
        "w",
        "--branch",
        "feat/login",
    ])
    .assert()
    .code(2);
}

#[test]
fn repo_set_changes_the_env_of_a_repo_and_of_a_workspace() {
    let env = Env::with_repos(&["frontend"]);
    let run = r#"printf '%s %s\n' "$PORT" "$URL""#;
    env.octok(&["repo", "set", "frontend", "--alias", "web", "--run", run])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    let up = |branch: &str| env.stdout(&["up", "--branch", branch]);

    env.octok(&[
        "repo",
        "set",
        "web",
        "--env",
        "PORT=9008",
        "--env",
        "URL=http://x/?a=b",
    ])
    .assert()
    .success()
    .stdout("updated `frontend (web)` in deeptree\n");
    assert!(
        env.read("projects/deeptree.yaml")
            .contains("    env:\n      PORT: \"9008\"\n      URL: http://x/?a=b\n"),
        "{}",
        env.read("projects/deeptree.yaml")
    );
    assert!(up("feat/login").contains("web | 9008 http://x/?a=b\n"));

    env.octok(&["repo", "set", "web", "--no-env", "URL"])
        .assert()
        .success();
    env.octok(&[
        "repo",
        "set",
        "web",
        "--env",
        "PORT=9009",
        "--branch",
        "feat/login",
    ])
    .assert()
    .success()
    .stdout("updated `frontend` in workspace `feat/login` of deeptree\n");
    let yaml = env.read("projects/deeptree.yaml");
    assert!(
        yaml.contains(
            "workspaces:\n  feat-login:\n    repos:\n      frontend:\n        env:\n          PORT: \"9009\"\n"
        ),
        "{yaml}"
    );
    assert!(up("feat/login").contains("web | 9009 \n"));

    env.octok(&[
        "repo",
        "set",
        "web",
        "--no-env",
        "PORT",
        "--branch",
        "feat/login",
    ])
    .assert()
    .success();
    assert!(up("feat/login").contains("web | 9008 \n"));
    assert!(!env.read("projects/deeptree.yaml").contains("workspaces"));
}

#[test]
fn repo_set_rejects_a_bad_env() {
    let env = Env::with_repos(&["frontend"]);

    env.octok(&["repo", "set", "frontend", "--env", "PORT"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "invalid value 'PORT' for '--env <NAME=VALUE>': expected `<name>=<value>`, e.g. `PORT=9008`",
        ));
    env.octok(&["repo", "set", "frontend", "--env", "1X=y"])
        .assert()
        .code(2)
        .stderr("error: invalid env `1X` of repo `frontend`: must start with a letter or `_` and contain only letters, digits and `_`\n");
    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--env",
        "API={{ repo.backend.env.PORT }}",
    ])
    .assert()
    .code(2)
    .stderr("error: invalid env `API` of repo `frontend`: uses an unknown variable\n");
    env.octok(&["repo", "set", "frontend", "--env", "A=1", "--no-env", "A"])
        .assert()
        .code(2)
        .stderr("error: invalid env `A` of repo `frontend`: is both set and removed\n");
    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--env",
        "A=1",
        "--alias",
        "w",
        "--branch",
        "feat/login",
    ])
    .assert()
    .code(2);
    assert!(!env.read("projects/deeptree.yaml").contains("env"));
}

#[test]
fn repo_set_json_never_shows_env_values() {
    let env = Env::with_repos(&["frontend"]);

    for args in [
        &["repo", "set", "frontend", "--env", "TOKEN=s3cr3t", "--json"][..],
        &[
            "repo",
            "set",
            "frontend",
            "--env",
            "TOKEN=s3cr3t",
            "--branch",
            "feat/login",
            "--json",
        ],
        &["repo", "ls", "--json"],
    ] {
        let (code, document) = env.document(args);
        assert_eq!(code, Some(0), "{document}");
        assert!(!document.to_string().contains("s3cr3t"), "{document}");
    }
}

#[test]
fn repo_set_adds_and_removes_log_paths() {
    let env = Env::with_repos(&["agent"]);

    env.octok(&["repo", "set", "agent", "--log", "logs"])
        .assert()
        .success()
        .stdout("updated `agent` in deeptree\n");
    let document = env.json(&["repo", "set", "agent", "--log", "./server.log", "--json"]);
    assert_eq!(
        document["repo"]["logs"],
        serde_json::json!(["logs", "./server.log"])
    );
    let yaml = env.read("projects/deeptree.yaml");
    assert!(
        yaml.contains("logs:\n") && yaml.contains("- logs\n") && yaml.contains("- ./server.log\n"),
        "{yaml}"
    );

    env.octok(&[
        "repo",
        "set",
        "agent",
        "--no-log",
        "logs",
        "--no-log",
        "./server.log",
    ])
    .assert()
    .success();
    assert!(!env.read("projects/deeptree.yaml").contains("logs"));
    assert_eq!(
        env.json(&["repo", "ls", "--json"])["repos"][0]["logs"],
        serde_json::json!([])
    );
}

#[test]
fn repo_set_reads_a_log_path_with_a_trailing_slash_as_the_same_path() {
    let env = Env::with_repos(&["agent"]);

    env.octok(&["repo", "set", "agent", "--log", "logs/"])
        .assert()
        .success();
    env.octok(&["repo", "set", "agent", "--log", "logs"])
        .assert()
        .success();
    let yaml = env.read("projects/deeptree.yaml");
    assert!(yaml.contains("logs:\n    - logs\n"), "{yaml}");
    assert_eq!(yaml.matches("- logs").count(), 1, "{yaml}");

    env.octok(&["repo", "set", "agent", "--log", "logs/", "--no-log", "logs"])
        .assert()
        .code(2)
        .stderr("error: invalid log path `logs` of repo `agent`: is both added and removed\n");
    env.octok(&["repo", "set", "agent", "--no-log", "logs/"])
        .assert()
        .success();
    assert!(!env.read("projects/deeptree.yaml").contains("logs"));
}

#[test]
fn repo_set_accepts_a_log_path_that_starts_with_a_hyphen() {
    let env = Env::with_repos(&["agent"]);

    let document = env.json(&["repo", "set", "agent", "--log", "-odd", "--json"]);
    assert_eq!(document["repo"]["logs"], serde_json::json!(["-odd"]));

    env.octok(&["repo", "set", "agent", "--no-log", "-odd"])
        .assert()
        .success();
    assert!(!env.read("projects/deeptree.yaml").contains("logs"));
}

#[test]
fn repo_set_refuses_an_unusable_log_path() {
    let env = Env::with_repos(&["agent"]);

    env.octok(&["repo", "set", "agent", "--log", "/var/log"])
        .assert()
        .code(2)
        .stderr("error: invalid log path `/var/log` of repo `agent`: must be relative to the checkout\n");
    env.octok(&["repo", "set", "agent", "--log", "/var/log/"])
        .assert()
        .code(2)
        .stderr("error: invalid log path `/var/log/` of repo `agent`: must be relative to the checkout\n");
    env.octok(&["repo", "set", "agent", "--log", "logs", "--no-log", "logs"])
        .assert()
        .code(2)
        .stderr("error: invalid log path `logs` of repo `agent`: is both added and removed\n");
    assert!(!env.read("projects/deeptree.yaml").contains("logs"));
}

#[test]
fn repo_set_log_cannot_be_for_one_branch() {
    let env = Env::with_repos(&["agent"]);

    for flag in ["--log", "--no-log"] {
        env.octok(&[
            "repo",
            "set",
            "agent",
            flag,
            "logs",
            "--branch",
            "feat/login",
        ])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "cannot be used with '--branch <BRANCH>'",
        ));
    }
    assert!(!env.read("projects/deeptree.yaml").contains("logs"));
}

#[test]
fn up_passes_the_env_to_a_repo_on_the_other_machine() {
    let env = Env::with_repos(&[]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    env.octok(&[
        "repo",
        "set",
        "backend",
        "--run",
        r#"printf '%s|%s\n' "$PORT" "$TOKEN""#,
        "--env",
        "PORT=9008",
        "--env",
        "TOKEN=s3cr3t 'quoted' $HOME",
    ])
    .assert()
    .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    let printed = env.stdout(&["up", "--branch", "feat/login"]);

    assert!(
        printed.ends_with("backend | 9008|s3cr3t 'quoted' $HOME\n"),
        "{printed}"
    );
    let ssh_log = fs::read_to_string(env.machine_file("ssh.log")).unwrap();
    assert!(!ssh_log.contains("s3cr3t"), "{ssh_log}");
}

#[test]
fn env_values_never_become_arguments_of_a_process() {
    let env = Env::with_repos(&["frontend"]);
    let log = env.machine_dir().join("env-args.log");
    let fake_env = env.machine_dir().join("bin/env");
    fs::write(
        &fake_env,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexec /usr/bin/env \"$@\"\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake_env, fs::Permissions::from_mode(0o755)).unwrap();
    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--run",
        r#"printf '%s\n' "$TOKEN""#,
        "--env",
        "TOKEN=s3cr3t",
    ])
    .assert()
    .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    let printed = env.stdout(&["up", "--branch", "feat/login"]);

    assert!(printed.ends_with("frontend | s3cr3t\n"), "{printed}");
    let arguments = fs::read_to_string(&log).unwrap_or_default();
    assert!(!arguments.contains("s3cr3t"), "{arguments}");
}

#[test]
fn up_with_an_undefined_variable_fails_before_starting() {
    let env = Env::with_repos(&["frontend", "backend"]);
    env.octok(&["repo", "set", "backend", "--run", "echo started > started"])
        .assert()
        .success();
    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--run",
        "echo started > started",
        "--env",
        "API=http://localhost:{{repos.backend.env.PORT}}",
    ])
    .assert()
    .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    let message =
        "env `API` of repo `frontend` uses `{{ repos.backend.env.PORT }}`, which is not defined";

    env.octok(&["up", "--branch", "feat/login"])
        .assert()
        .code(3)
        .stdout("")
        .stderr(format!("error: {message}\n"));
    let (code, failure) = env.document(&["up", "--branch", "feat/login", "--json"]);
    assert_eq!(code, Some(3));
    assert_eq!(failure["error"]["code"], "undefined_variable");
    assert_eq!(failure["error"]["message"], message);
    assert_eq!(failure["error"]["variable"], "repos.backend.env.PORT");
    let workspace = env.dir.path().join("workspaces/deeptree/feat-login");
    for repo in ["frontend", "backend"] {
        assert!(!workspace.join(repo).join("started").exists(), "{repo}");
    }
}

#[test]
fn up_prefixes_every_line_with_its_repo_and_ends_with_the_commands() {
    let env = Env::with_repos(&["frontend", "backend", "docs"]);
    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--alias",
        "web",
        "--run",
        "echo hello",
    ])
    .assert()
    .success();
    env.octok(&["repo", "set", "backend", "--run", "echo hi; echo oops >&2"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    env.octok(&["up", "--branch", "feat/login"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("web     | $ echo hello\n")
                .and(predicate::str::contains("web     | hello\n"))
                .and(predicate::str::contains("backend | hi\n"))
                .and(predicate::str::contains("backend | oops\n"))
                .and(predicate::str::contains("docs").not()),
        )
        .stderr(
            predicate::str::contains("web     | ended (exit status: 0)\n").and(
                predicate::str::contains("backend | ended (exit status: 0)\n"),
            ),
        );
}

#[test]
fn up_starts_only_the_repos_it_is_given_after_their_setup() {
    let env = Env::with_repos(&["frontend", "backend"]);
    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--alias",
        "web",
        "--setup",
        "echo installing",
        "--run",
        "echo hello",
    ])
    .assert()
    .success();
    env.octok(&["repo", "set", "backend", "--run", "echo hi"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    let first = env.stdout(&["up", "web", "--branch", "feat/login"]);
    assert_eq!(
        first,
        "web | $ echo installing\nweb | installing\nweb | $ echo hello\nweb | hello\n"
    );
    let second = env.stdout(&["up", "web", "--branch", "feat/login"]);
    assert_eq!(second, "web | $ echo hello\nweb | hello\n");

    env.octok(&["up", "nope", "--branch", "feat/login"])
        .assert()
        .code(3)
        .stderr(predicate::str::contains("nope"));
}

#[test]
fn up_build_and_up_setup_run_them_even_when_they_are_up_to_date() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--setup",
        "echo installing",
        "--build",
        "echo building",
        "--build-inputs",
        ".",
        "--run",
        "echo hello",
    ])
    .assert()
    .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    let all = "frontend | $ echo installing\nfrontend | installing\nfrontend | $ echo building\nfrontend | building\nfrontend | $ echo hello\nfrontend | hello\n";

    assert_eq!(env.stdout(&["up", "--branch", "feat/login"]), all);
    let skipped = env.stdout(&["up", "--branch", "feat/login"]);
    assert_eq!(skipped, "frontend | $ echo hello\nfrontend | hello\n");
    let built = env.stdout(&["up", "--build", "--branch", "feat/login"]);
    assert_eq!(
        built,
        "frontend | $ echo building\nfrontend | building\nfrontend | $ echo hello\nfrontend | hello\n"
    );
    assert_eq!(
        env.stdout(&["up", "--setup", "--branch", "feat/login"]),
        all
    );
}

#[test]
fn up_build_without_a_build_command_starts_nothing() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "set", "frontend", "--run", "echo hello"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    env.octok(&["up", "--build", "--branch", "feat/login"])
        .assert()
        .code(3)
        .stdout("")
        .stderr(predicate::str::contains(
            "octok repo set <repo> --build <command>",
        ));
    let (code, failure) = env.document(&["up", "--setup", "--branch", "feat/login", "--json"]);
    assert_eq!(code, Some(3));
    assert_eq!(failure["error"]["code"], "nothing_to_force");
    assert_eq!(failure["error"]["step"], "setup");
    assert_eq!(failure["error"]["workspace"], "feat-login");
}

#[test]
fn up_uses_the_workspace_of_the_current_directory_and_fails_with_a_command() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "set", "frontend", "--run", "exit 3"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    let out = env
        .octok(&["up"])
        .current_dir(env.workspace_dir("feat-login").join("frontend"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8(out.stderr).unwrap();
    let (logs, ended) = stderr.split_once('\n').unwrap();
    let workspace_logs = env.dir.path().join("logs/deeptree/feat-login");
    assert!(
        logs.starts_with(&format!("logs: {}/", workspace_logs.display())),
        "{stderr}"
    );
    assert_eq!(ended, "frontend | ended (exit status: 3)\n");
    env.octok(&["up"])
        .current_dir(env.dir.path())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("octok up --branch <branch>"));
}

#[test]
fn up_says_where_its_logs_are() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "set", "frontend", "--run", "echo hello"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    let out = env
        .octok(&["up", "--branch", "feat/login"])
        .output()
        .unwrap();

    assert!(out.status.success());
    let stderr = String::from_utf8(out.stderr).unwrap();
    let logs = stderr
        .lines()
        .find_map(|line| line.strip_prefix("logs: "))
        .unwrap_or_else(|| panic!("no logs line: {stderr}"));
    let workspace_logs = env.dir.path().join("logs/deeptree/feat-login");
    assert_eq!(Path::new(logs).parent(), Some(workspace_logs.as_path()));
    assert!(Path::new(logs).join("run.json").is_file(), "{logs}");
}

/// Prints in red only at a terminal, then the `TERM` it sees.
const RED_AT_A_TERMINAL: &str =
    r#"test -t 0 && test -t 1 && test -t 2 && printf '\033[31mred\033[0m\n'; echo "term=$TERM""#;

/// The repo `frontend` in the workspace `feat-login`, which runs `RED_AT_A_TERMINAL`.
fn env_printing_red_at_a_terminal() -> Env {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "set", "frontend", "--run", RED_AT_A_TERMINAL])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    env
}

#[test]
fn up_runs_the_commands_at_a_terminal_and_keeps_their_colors_in_the_terminal_log() {
    let env = env_printing_red_at_a_terminal();

    let printed = env.stdout(&["up", "--branch", "feat/login"]);

    assert_eq!(
        printed,
        format!(
            "frontend | $ {RED_AT_A_TERMINAL}\nfrontend | red\nfrontend | term=xterm-256color\n"
        )
    );
    let run = last_run_dir(&env);
    let terminal_log = fs::read_to_string(run.join("repos/frontend/terminal.log")).unwrap();
    assert!(
        terminal_log.contains("\x1b[31mred\x1b[0m\n"),
        "{terminal_log:?}"
    );
    let timeline = fs::read_to_string(run.join("timeline.log")).unwrap();
    assert!(timeline.contains(" frontend | red\n"), "{timeline:?}");
    let logs = env.stdout(&["logs", "frontend", "--branch", "feat/login"]);
    assert!(logs.contains("\nred\n"), "{logs:?}");
}

#[test]
fn up_gives_the_commands_its_term_unless_it_is_unset_or_dumb() {
    let env = env_printing_red_at_a_terminal();

    for (term, seen) in [
        (None, "xterm-256color"),
        (Some("dumb"), "xterm-256color"),
        (Some("screen"), "screen"),
    ] {
        let mut up = env.octok(&["up", "--branch", "feat/login"]);
        match term {
            Some(term) => up.env("TERM", term),
            None => up.env_remove("TERM"),
        };
        let out = up.output().unwrap();

        let printed = String::from_utf8(out.stdout).unwrap();
        assert!(
            printed.contains(&format!("frontend | term={seen}\n")),
            "{term:?}: {printed}"
        );
    }
}

#[test]
fn up_shows_the_colors_of_the_commands_at_a_terminal() {
    let env = env_printing_red_at_a_terminal();

    let printed = finish(env.terminal(&["up", "--branch", "feat/login"]));

    assert!(
        printed.contains("frontend | \x1b[31mred\x1b[0m"),
        "{printed:?}"
    );
}

#[test]
fn up_json_prints_the_output_of_the_commands_without_colors() {
    let env = env_printing_red_at_a_terminal();

    let printed = env.stdout(&["up", "--branch", "feat/login", "--json"]);

    assert!(
        printed.contains(r#"{"schema":1,"event":"output","repo":"frontend","line":"red"}"#),
        "{printed}"
    );
}

#[test]
fn up_runs_the_commands_on_the_other_machine_at_a_terminal() {
    let env = Env::with_repos(&[]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    env.octok(&["repo", "set", "backend", "--run", RED_AT_A_TERMINAL])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    let out = env
        .octok(&["up", "--branch", "feat/login"])
        .env_remove("TERM")
        .output()
        .unwrap();

    let printed = String::from_utf8(out.stdout).unwrap();
    assert!(
        printed.ends_with("backend | red\nbackend | term=xterm-256color\n"),
        "{printed}"
    );
}

#[test]
fn up_without_script_runs_the_commands_without_a_terminal() {
    let env = env_printing_red_at_a_terminal();
    let tools = ["git", "sh", "cat", "mkfifo", "mktemp", "rm", "sleep", "wc"];

    let out = env
        .octok(&["up", "--branch", "feat/login"])
        .env("PATH", path_with_only(&env, &tools))
        .env("TERM", "dumb")
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed = String::from_utf8(out.stdout).unwrap();
    assert!(printed.ends_with("frontend | term=dumb\n"), "{printed}");
}

#[test]
fn up_warns_once_when_its_run_folder_cannot_be_written() {
    let env = Env::with_repos(&["frontend"]);
    let workspace_logs = env.dir.path().join("logs/deeptree/feat-login");
    let run = format!("rm -r '{}'; echo hello", workspace_logs.display());
    env.octok(&["repo", "set", "frontend", "--run", &run])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    let out = env
        .octok(&["up", "--branch", "feat/login"])
        .output()
        .unwrap();

    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.ends_with("frontend | hello\n"), "{stdout}");
    let stderr = String::from_utf8(out.stderr).unwrap();
    let (first, _) = stderr.split_once('\n').unwrap();
    let logs = first.strip_prefix("logs: ").unwrap();
    let warnings: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("warning: "))
        .collect();
    assert_eq!(
        warnings,
        [format!(
            "warning: {logs}/run.json: No such file or directory (os error 2)"
        )],
        "{stderr}"
    );
}

#[test]
fn up_without_a_run_command_says_how_to_set_one() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["branch", "feat/login"]).assert().success();

    env.octok(&["up", "--branch", "feat/login"])
        .assert()
        .code(3)
        .stdout("")
        .stderr(predicate::str::contains("octok repo set <repo> --run"));
}

#[test]
fn up_stops_every_command_on_ctrl_c_and_when_it_is_told_to_end() {
    let sleeping = Sleeping::here();

    for signal in ["-INT", "-TERM", "-HUP"] {
        sleeping.assert_stopped_by(signal);
    }
}

#[test]
fn up_stops_every_command_on_ctrl_c_at_a_terminal() {
    let sleeping = Sleeping::here();

    let mut terminal = sleeping.env.terminal(&["up", "--branch", "feat/login"]);
    terminal.exp_string("frontend | ready").unwrap();
    terminal.send_control('c').unwrap();
    let printed = terminal.exp_eof().unwrap();
    let status = terminal.process().wait().unwrap();

    assert!(matches!(status, WaitStatus::Exited(_, 130)), "{status:?}");
    assert!(printed.contains("frontend | stopped"), "{printed}");
    sleeping.assert_stopped();
}

#[test]
fn r_at_the_terminal_of_up_stops_every_command_and_starts_it_again() {
    let sleeping = Sleeping::here();

    let mut terminal = sleeping.env.terminal(&["up", "--branch", "feat/login"]);
    expect(&mut terminal, "r restart · s status\r\n");
    expect(&mut terminal, "frontend | ready");
    let first_sleep = fs::read_to_string(&sleeping.pid_file).unwrap();
    let first_run = last_run_dir(&sleeping.env);
    press(&mut terminal, &["r"]);
    expect(&mut terminal, "restarting...");
    expect(&mut terminal, "frontend | stopped");
    expect(&mut terminal, "r restart · s status\r\n");
    expect(&mut terminal, "frontend | ready");

    assert_ne!(fs::read_to_string(&sleeping.pid_file).unwrap(), first_sleep);
    assert_ne!(last_run_dir(&sleeping.env), first_run);
    terminal.send_control('c').unwrap();
    let (code, printed) = finish_with_code(terminal);
    assert_eq!(code, 130, "{printed}");
    assert!(printed.contains("frontend | stopped"), "{printed}");
    sleeping.assert_stopped();
}

#[test]
fn r_builds_again_only_when_the_inputs_changed_and_reads_the_project_again() {
    let sleeping = Sleeping::here();
    let set = ["repo", "set", "frontend", "--build", "echo building"];
    sleeping
        .env
        .octok(&set)
        .args(["--build-inputs", "page.txt"])
        .assert()
        .success();
    let page = sleeping.pid_file.with_file_name("page.txt");

    let mut terminal = sleeping.env.terminal(&["up", "--branch", "feat/login"]);
    let built = expect(&mut terminal, "frontend | ready");
    press(&mut terminal, &["r"]);
    let unchanged = expect(&mut terminal, "frontend | ready");
    fs::write(page, "new").unwrap();
    press(&mut terminal, &["r"]);
    let changed = expect(&mut terminal, "frontend | ready");
    let run = format!("echo from the new command; {SLEEP_IN_BACKGROUND}");
    sleeping
        .env
        .octok(&["repo", "set", "frontend", "--run", &run])
        .assert()
        .success();
    press(&mut terminal, &["r"]);
    let edited = expect(&mut terminal, "frontend | ready");

    assert!(built.contains("frontend | building"), "{built}");
    assert!(!unchanged.contains("frontend | building"), "{unchanged}");
    assert!(changed.contains("frontend | building"), "{changed}");
    assert!(
        edited.contains("frontend | from the new command"),
        "{edited}"
    );
    terminal.send_control('c').unwrap();
    finish_with_code(terminal);
}

#[test]
fn r_repeats_the_setup_and_the_build_that_the_command_line_forces() {
    let sleeping = Sleeping::here();
    let set = ["repo", "set", "frontend", "--setup", "echo installing"];
    sleeping
        .env
        .octok(&set)
        .args(["--build", "echo building", "--build-inputs", "page.txt"])
        .assert()
        .success();

    let mut terminal =
        sleeping
            .env
            .terminal(&["up", "--branch", "feat/login", "--setup", "--build"]);
    expect(&mut terminal, "frontend | ready");
    press(&mut terminal, &["r"]);
    let restarted = expect(&mut terminal, "frontend | ready");

    assert!(restarted.contains("frontend | installing"), "{restarted}");
    assert!(restarted.contains("frontend | building"), "{restarted}");
    terminal.send_control('c').unwrap();
    finish_with_code(terminal);
}

#[test]
fn s_shows_where_the_repos_of_this_up_run_and_of_no_other() {
    let env = Env::with_repos(&["frontend", "backend", "docs"]);
    for (repo, run, port) in [
        ("frontend", SLEEP_IN_BACKGROUND, "PORT=3000"),
        ("backend", "exit 3", "PORT=9005"),
        ("docs", SLEEP_IN_BACKGROUND, "PORT=4000"),
    ] {
        env.octok(&["repo", "set", repo, "--run", run, "--env", port])
            .assert()
            .success();
    }
    env.octok(&["branch", "feat/login"]).assert().success();
    let mut other = Up::start_with(&env, &["up", "docs", "--branch", "feat/login"]);
    other.wait_for_line("docs | ready");

    let mut terminal = env.terminal(&["up", "frontend", "backend", "--branch", "feat/login"]);
    expect(&mut terminal, "backend  | ended (exit status: 3)");
    press(&mut terminal, &["s"]);
    expect(&mut terminal, "[deeptree]  feat/login\r\n");
    let rows = expect(&mut terminal, "failed (exit code 3)\r\n");
    assert_eq!(
        rows,
        "  frontend  local  running               localhost:3000\r\n  backend   local  "
    );
    terminal.send_control('c').unwrap();
    let (code, printed) = finish_with_code(terminal);

    assert_eq!(code, 130, "{printed}");
    assert!(!printed.contains("docs"), "{printed}");
    assert!(printed.contains("frontend | stopped"), "{printed}");
    other.signal("-INT");
    other.finish();
}

#[test]
fn ctrl_c_during_a_restart_ends_up() {
    let env = Env::with_repos(&["frontend"]);
    let run = "trap 'sleep 1; exit' TERM; echo ready; while :; do sleep 0.1; done";
    env.octok(&["repo", "set", "frontend", "--run", run])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    let mut terminal = env.terminal(&["up", "--branch", "feat/login"]);
    expect(&mut terminal, "frontend | ready");
    press(&mut terminal, &["r"]);
    expect(&mut terminal, "restarting...");
    terminal.send_control('c').unwrap();
    let (code, printed) = finish_with_code(terminal);

    assert_eq!(code, 130, "{printed}");
    assert!(printed.contains("stopping..."), "{printed}");
    assert!(!printed.contains("ready"), "{printed}");
}

#[test]
fn a_restart_that_cannot_start_ends_up_with_the_error() {
    let sleeping = Sleeping::here();

    let mut terminal = sleeping.env.terminal(&["up", "--branch", "feat/login"]);
    expect(&mut terminal, "frontend | ready");
    sleeping
        .env
        .octok(&["repo", "set", "frontend", "--no-run"])
        .assert()
        .success();
    press(&mut terminal, &["r"]);
    let (code, printed) = finish_with_code(terminal);

    assert_eq!(code, 3, "{printed}");
    assert!(printed.contains("frontend | stopped"), "{printed}");
    assert!(printed.contains("error: no repo of workspace"), "{printed}");
    sleeping.assert_stopped();
}

/// Runs `octok up` from the shell `script`, as its arguments, at a terminal.
fn up_from_a_script(env: &Env, script: &str) -> PtySession {
    up_from_a_shell(env, &["sh", "-c", script, "sh"])
}

/// Runs `shell` at a terminal, with the command line of `octok up` as its last arguments.
fn up_from_a_shell(env: &Env, shell: &[&str]) -> PtySession {
    let octok = env.terminal_command(&["up", "--branch", "feat/login"]);
    let (program, args) = shell.split_first().unwrap();
    let mut shell = Command::new(program);
    shell.args(args);
    shell.arg(octok.get_program()).args(octok.get_args());
    for (name, value) in octok.get_envs() {
        match value {
            Some(value) => shell.env(name, value),
            None => shell.env_remove(name),
        };
    }
    if let Some(dir) = octok.get_current_dir() {
        shell.current_dir(dir);
    }
    spawn_command(shell, Some(TERMINAL_TIMEOUT_MS)).unwrap()
}

#[test]
fn up_leaves_the_terminal_as_it_was() {
    let sleeping = Sleeping::here();

    // macOS sets `pendin` itself when a terminal goes back to whole lines, until the next read.
    let script = r#"trap : INT; settings() { stty -a | sed 's/-*pendin//'; }
        before=$(settings); "$@"; [ "$before" = "$(settings)" ] && echo same"#;
    let mut terminal = up_from_a_script(&sleeping.env, script);
    expect(&mut terminal, "frontend | ready");
    terminal.send_control('c').unwrap();
    let (code, printed) = finish_with_code(terminal);

    assert_eq!(code, 0, "{printed}");
    assert!(printed.contains("same"), "{printed}");
}

#[test]
fn r_works_again_after_a_shell_suspended_up() {
    let sleeping = Sleeping::here();

    // An interactive shell takes its own settings back, and leaves them at `fg`.
    let shell = ["bash", "--noprofile", "--norc", "-i", "-s"];
    let mut terminal = up_from_a_shell(&sleeping.env, &shell);
    press(&mut terminal, &["\"$@\"\n"]);
    expect(&mut terminal, "frontend | ready");
    terminal.send_control('z').unwrap();
    expect(&mut terminal, "Stopped");
    press(&mut terminal, &["fg\n"]);
    thread::sleep(Duration::from_secs(1));
    press(&mut terminal, &["r"]);
    expect(&mut terminal, "restarting...");
    expect(&mut terminal, "frontend | ready");
    terminal.send_control('c').unwrap();
    expect(&mut terminal, "frontend | stopped");
    press(&mut terminal, &["exit\n"]);
    terminal.exp_eof().unwrap();

    sleeping.assert_stopped();
}

#[test]
fn up_in_the_background_of_a_shell_leaves_the_terminal_alone() {
    let env = env_with_two_printing_repos(0);

    let script = r#"set -m; "$@" & wait $!; echo "ended with $?""#;
    let printed = finish(up_from_a_script(&env, script));

    assert!(printed.contains("frontend | from-frontend"), "{printed}");
    assert!(printed.contains("ended with 0"), "{printed}");
    assert!(!printed.contains("r restart"), "{printed}");
}

#[test]
fn the_commands_stop_when_octok_is_killed() {
    Sleeping::here().assert_stopped_when_octok_is_killed();
}

#[test]
fn up_runs_the_commands_of_a_repo_on_the_other_machine_in_its_checkout() {
    let env = Env::with_repos(&[]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    env.octok(&[
        "repo",
        "set",
        "backend",
        "--setup",
        r#"echo "it's set up""#,
        "--run",
        "pwd -P; echo done",
    ])
    .assert()
    .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    let checkout = env
        .machine_root()
        .join("workspaces/deeptree/feat-login/backend");

    let printed = env.stdout(&["up", "--branch", "feat/login"]);

    assert_eq!(
        printed,
        format!(
            "backend | $ echo \"it's set up\"\nbackend | it's set up\nbackend | $ pwd -P; echo done\nbackend | {}\nbackend | done\n",
            checkout.display()
        )
    );
    let again = env.stdout(&["up", "--branch", "feat/login"]);
    assert!(!again.contains("set up"), "the setup runs once: {again}");
    let logs = env.json(&["--json", "logs", "--branch", "feat/login"]);
    assert_eq!(logs["repos"][0]["location"], env.machine_location("vm"));
    let ssh_log = fs::read_to_string(env.machine_file("ssh.log")).unwrap();
    assert!(ssh_log.contains("ServerAliveInterval=5"), "{ssh_log}");
}

/// The repo `backend` on the other machine, whose run writes `my logs/a.log`.
fn env_with_logs_on_the_other_machine() -> Env {
    let env = Env::with_repos(&[]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    env.octok(&[
        "repo",
        "set",
        "backend",
        "--run",
        "mkdir -p 'my logs' && echo call > 'my logs/a.log'",
        "--log",
        "my logs",
    ])
    .assert()
    .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    env
}

/// The ssh options of each call whose remote command has `text`.
fn ssh_options_of_calls_with(env: &Env, text: &str) -> Vec<String> {
    let ssh_log = fs::read_to_string(env.machine_file("ssh.log")).unwrap();
    let calls = ssh_log.split("-o ControlMaster=auto").skip(1);
    let matching = calls.filter(|call| call.contains(text));
    matching
        .map(|call| call.split(" -- ").next().unwrap().to_string())
        .collect()
}

#[test]
fn up_copies_the_log_files_of_a_repo_on_the_other_machine() {
    let env = env_with_logs_on_the_other_machine();

    env.octok(&["up", "--branch", "feat/login"])
        .assert()
        .success()
        .stderr(predicate::str::contains("warning").not());

    let copied = last_run_dir(&env).join("repos/backend/files/my logs/a.log");
    assert_eq!(fs::read_to_string(copied).unwrap(), "call\n");
    let ssh_log = fs::read_to_string(env.machine_file("ssh.log")).unwrap();
    let rsync = ssh_log
        .lines()
        .find(|line| line.contains("rsync --server"))
        .unwrap_or_else(|| panic!("no rsync: {ssh_log}"));
    assert!(rsync.contains("-o BatchMode=yes"), "{rsync}");
}

#[test]
fn up_at_a_terminal_lists_the_log_files_unattended() {
    let env = env_with_logs_on_the_other_machine();

    finish(env.terminal(&["up", "--branch", "feat/login"]));

    let listings = ssh_options_of_calls_with(&env, "-type f -newer");
    assert!(!listings.is_empty());
    for options in listings {
        assert!(options.contains("-o BatchMode=yes"), "{options}");
        assert!(options.contains("-o ServerAliveInterval=5"), "{options}");
    }
    // The start of the run happens before anything runs, where a question can be answered.
    let marks = ssh_options_of_calls_with(&env, "--absolute-git-dir");
    assert_eq!(marks.len(), 1);
    assert!(!marks[0].contains("BatchMode"), "{}", marks[0]);
}

#[test]
fn up_without_find_fails_at_the_start_of_the_logs_and_starts_nothing() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--run",
        "echo started > started",
        "--log",
        "logs",
    ])
    .assert()
    .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    let out = env
        .octok(&["up", "--branch", "feat/login", "--json"])
        .env("PATH", path_with_only(&env, &["git", "sh", "rsync", "rm"]))
        .output()
        .unwrap();

    assert_ne!(out.status.code(), Some(0));
    let failure: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(failure["error"]["code"], "command_failed");
    let message = failure["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("sh (mark logs)") && message.contains("find"),
        "{message}"
    );
    let checkout = env.workspace_dir("feat-login").join("frontend");
    assert!(!checkout.join("started").exists());
    assert!(!env.dir.path().join("logs").exists());
    let git_dir = git(&checkout, &["rev-parse", "--absolute-git-dir"]);
    assert!(!Path::new(&git_dir).join("octok-logs-since.tick").exists());
}

#[test]
fn up_without_rsync_starts_nothing_when_a_repo_has_logs() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&[
        "repo",
        "set",
        "frontend",
        "--run",
        "echo started > started",
        "--log",
        "logs",
    ])
    .assert()
    .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    let out = env
        .octok(&["up", "--branch", "feat/login", "--json"])
        .env("PATH", path_with_only(&env, &["git", "sh"]))
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(7));
    let failure: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(failure["error"]["code"], "tool_not_found");
    assert_eq!(failure["error"]["tool"], "rsync");
    let checkout = env.workspace_dir("feat-login").join("frontend");
    assert!(!checkout.join("started").exists());
    assert!(!env.dir.path().join("logs").exists());
}

const IN_WEZTERM: &[(&str, &str)] = &[("WEZTERM_PANE", "7")];

/// The workspace `feat-login` with `frontend`, which prints and ends with `frontend_exit`,
/// and `backend`, aliased `api`, which prints and ends well.
fn env_with_two_printing_repos(frontend_exit: u8) -> Env {
    let env = Env::with_repos(&["frontend", "backend"]);
    let frontend_run = format!("echo from-frontend; exit {frontend_exit}");
    env.octok(&["repo", "set", "frontend", "--run", &frontend_run])
        .assert()
        .success();
    env.octok(&[
        "repo",
        "set",
        "backend",
        "--alias",
        "api",
        "--run",
        "echo from-backend",
    ])
    .assert()
    .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    env
}

/// Waits for `octok` to end and returns its exit code and what it printed.
fn finish_with_code(mut terminal: PtySession) -> (i32, String) {
    let printed = decode(&terminal.exp_eof().unwrap());
    match terminal.process().wait().unwrap() {
        WaitStatus::Exited(_, code) => (code, printed),
        status => panic!("{status:?}: {printed}"),
    }
}

/// The calls of the fake `wezterm`, each as its first words joined by spaces.
fn wezterm_heads(env: &Env, words: usize) -> Vec<String> {
    let calls = env.terminal_calls("wezterm.log");
    let heads = calls
        .iter()
        .map(|call| call[..words.min(call.len())].join(" "));
    heads.collect()
}

#[test]
fn up_in_wezterm_opens_a_pane_per_repo_and_keeps_their_output_out_of_this_one() {
    let env = env_with_two_printing_repos(0);

    let (code, printed) =
        finish_with_code(env.terminal_with(IN_WEZTERM, &["up", "--branch", "feat/login"]));

    assert_eq!(code, 0, "{printed}");
    assert!(printed.contains("logs: "), "{printed}");
    assert!(
        printed.contains("frontend | ended (exit status: 0)"),
        "{printed}"
    );
    assert!(
        printed.contains("api      | ended (exit status: 0)"),
        "{printed}"
    );
    assert!(!printed.contains("from-"), "{printed}");
    let run = last_run_dir(&env);
    let calls = env.terminal_calls("wezterm.log");
    assert_eq!(calls.len(), 5, "{calls:?}");
    for (call, (title, key)) in calls
        .iter()
        .zip([("frontend", "frontend"), ("api", "backend")])
    {
        let terminal_log = run.join("repos").join(key).join("terminal.log");
        let tail = [
            "tail",
            "-n",
            "+1",
            "-f",
            &terminal_log.display().to_string(),
        ]
        .map(String::from);
        assert!(call.ends_with(&tail), "{call:?}");
        assert_eq!(call[call.len() - 6], title, "{call:?}");
    }
    assert_eq!(
        wezterm_heads(&env, 4)[2..],
        [
            "cli activate-pane --pane-id 7",
            "cli kill-pane --pane-id 101",
            "cli kill-pane --pane-id 102",
        ]
    );
}

#[test]
fn up_in_wezterm_leaves_the_pane_of_a_failed_repo_open() {
    let env = env_with_two_printing_repos(3);

    let (code, printed) =
        finish_with_code(env.terminal_with(IN_WEZTERM, &["up", "--branch", "feat/login"]));

    assert_eq!(code, 1, "{printed}");
    let kills: Vec<String> = wezterm_heads(&env, 4)
        .into_iter()
        .filter(|call| call.contains("kill-pane"))
        .collect();
    // `frontend` failed in pane 101; `backend` ended well in pane 102.
    assert_eq!(kills, ["cli kill-pane --pane-id 102"]);
}

#[test]
fn up_in_wezterm_closes_every_pane_after_ctrl_c() {
    let sleeping = Sleeping::here();

    let mut terminal = sleeping
        .env
        .terminal_with(IN_WEZTERM, &["up", "--branch", "feat/login"]);
    terminal.exp_string("logs: ").unwrap();
    while !sleeping.pid_file.exists() {
        thread::sleep(Duration::from_millis(20));
    }
    terminal.send_control('c').unwrap();
    let (code, printed) = finish_with_code(terminal);

    assert_eq!(code, 130, "{printed}");
    assert!(printed.contains("frontend | stopped"), "{printed}");
    assert!(!printed.contains("ready"), "{printed}");
    assert_eq!(
        wezterm_heads(&sleeping.env, 4)[1..],
        [
            "cli activate-pane --pane-id 7",
            "cli kill-pane --pane-id 101"
        ]
    );
    sleeping.assert_stopped();
}

#[test]
fn r_in_wezterm_opens_new_panes_in_place_of_the_old_ones() {
    let sleeping = Sleeping::here();
    let wait_for_the_sleep = || {
        while !sleeping.pid_file.exists() {
            thread::sleep(Duration::from_millis(20));
        }
    };

    let mut terminal = sleeping
        .env
        .terminal_with(IN_WEZTERM, &["up", "--branch", "feat/login"]);
    expect(&mut terminal, "r restart");
    wait_for_the_sleep();
    fs::remove_file(&sleeping.pid_file).unwrap();
    press(&mut terminal, &["r"]);
    expect(&mut terminal, "r restart");
    wait_for_the_sleep();
    terminal.send_control('c').unwrap();
    let (code, printed) = finish_with_code(terminal);

    assert_eq!(code, 130, "{printed}");
    let calls = wezterm_heads(&sleeping.env, 4);
    let panes: Vec<&String> = calls
        .iter()
        .filter(|call| !call.contains("activate-pane"))
        .collect();
    assert_eq!(panes.len(), 4, "{calls:?}");
    assert!(panes[0].starts_with("cli split-pane"), "{calls:?}");
    assert_eq!(panes[1], "cli kill-pane --pane-id 101");
    assert!(panes[2].starts_with("cli split-pane"), "{calls:?}");
    assert_eq!(panes[3], "cli kill-pane --pane-id 102");
}

#[test]
fn up_inline_opens_no_pane() {
    let env = env_with_two_printing_repos(0);

    let (code, printed) = finish_with_code(
        env.terminal_with(IN_WEZTERM, &["up", "--branch", "feat/login", "--inline"]),
    );

    assert_eq!(code, 0, "{printed}");
    assert!(printed.contains("frontend | from-frontend"), "{printed}");
    assert!(env.terminal_calls("wezterm.log").is_empty());
}

#[test]
fn up_without_a_terminal_or_with_json_opens_no_pane() {
    let env = env_with_two_printing_repos(0);

    env.octok(&["up", "--branch", "feat/login"])
        .env("WEZTERM_PANE", "7")
        .assert()
        .success()
        .stdout(predicate::str::contains("frontend | from-frontend"));
    let (code, printed) = finish_with_code(
        env.terminal_with(IN_WEZTERM, &["--json", "up", "--branch", "feat/login"]),
    );

    assert_eq!(code, 0, "{printed}");
    assert!(printed.contains(r#""line":"from-frontend""#), "{printed}");
    assert!(env.terminal_calls("wezterm.log").is_empty());
}

#[test]
fn up_falls_back_to_the_merged_output_when_a_pane_cannot_be_opened() {
    let env = env_with_two_printing_repos(3);

    let (code, printed) = finish_with_code(env.terminal_with(
        &[("WEZTERM_PANE", "7"), ("FAKE_WEZTERM_FAIL_AT", "2")],
        &["up", "--branch", "feat/login"],
    ));

    assert_eq!(code, 1, "{printed}");
    assert!(
        printed.contains("warning: cannot open a pane per repo: "),
        "{printed}"
    );
    assert!(printed.contains("cannot split"), "{printed}");
    assert!(printed.contains("frontend | from-frontend"), "{printed}");
    assert!(printed.contains("api      | from-backend"), "{printed}");
    assert_eq!(
        wezterm_heads(&env, 4)[2..],
        ["cli kill-pane --pane-id 101"],
        "the pane opened before is closed"
    );
}

#[test]
fn up_in_wezterm_without_the_wezterm_binary_warns_and_goes_on() {
    let env = env_with_two_printing_repos(0);
    let real_path = env::var_os("PATH").unwrap_or_default();
    let dirs = env::split_paths(&real_path).filter(|dir| !dir.join("wezterm").exists());
    let path = env::join_paths(dirs).unwrap().into_string().unwrap();

    let (code, printed) = finish_with_code(env.terminal_with(
        &[("WEZTERM_PANE", "7"), ("PATH", &path)],
        &["up", "--branch", "feat/login"],
    ));

    assert_eq!(code, 0, "{printed}");
    assert!(
        printed.contains("warning: cannot open a pane per repo: `wezterm` not found"),
        "{printed}"
    );
    assert!(printed.contains("frontend | from-frontend"), "{printed}");
}

#[cfg(target_os = "macos")]
#[test]
fn up_in_ghostty_opens_a_pane_per_repo_from_the_terminal_it_runs_in() {
    let env = env_with_two_printing_repos(0);

    let (code, printed) = finish_with_code(env.terminal_with(
        &[("TERM_PROGRAM", "ghostty")],
        &["up", "--branch", "feat/login"],
    ));

    assert_eq!(code, 0, "{printed}");
    assert!(!printed.contains("from-"), "{printed}");
    let calls = env.terminal_calls("osascript.log");
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert_eq!(calls[0][0], "split");
    assert!(calls[0][1].starts_with("/dev/tty"), "{calls:?}");
    let terminal_log = last_run_dir(&env).join("repos/backend/terminal.log");
    assert!(
        calls[0][3].ends_with(&format!("tail -n +1 -f {}", terminal_log.display())),
        "{calls:?}"
    );
    assert_eq!(calls[1], ["close", "201"]);
    assert_eq!(calls[2], ["close", "202"]);
}

#[test]
fn up_stops_the_commands_on_the_other_machine_on_ctrl_c() {
    Sleeping::on_the_other_machine().assert_stopped_by("-INT");
}

#[test]
fn the_commands_on_the_other_machine_stop_when_octok_is_killed() {
    Sleeping::on_the_other_machine().assert_stopped_when_octok_is_killed();
}

#[test]
fn the_commands_on_the_other_machine_stop_when_octok_goes_silent() {
    let sleeping = Sleeping::on_the_other_machine();

    let up = sleeping.up();
    // Frozen, octok keeps the connection open and says nothing: what a network that died
    // without closing the connection looks like from the other machine.
    up.signal("-STOP");
    thread::sleep(Duration::from_secs(10));
    assert!(
        sleeping.is_running(),
        "stopped before 30 seconds of silence"
    );

    sleeping.assert_stopped_within(Duration::from_secs(40));
    up.signal("-KILL");
    up.finish();
}

/// The workspace `feat-login` with `frontend` (alias `web`), `backend` and `docs`, each run
/// once by `octok up` with a command that ends in its own way.
/// Kills the shell that runs the command: the first ancestor that leads its process group
/// without leading a session, as the shell at the terminal of the command does.
const KILL_THE_SHELL_OF_OCTOK: &str = r#"p=$PPID
while [ "$p" -gt 1 ]; do
    set -- $(ps -o pgid= -o stat= -p "$p")
    case $2 in *s*) ;; *) [ "$1" = "$p" ] && exec kill -9 "$p" ;; esac
    p=$(ps -o ppid= -p "$p" | tr -d ' ')
done
exit 1"#;

fn env_with_a_run() -> Env {
    let env = Env::with_repos(&["frontend", "backend", "docs"]);
    let commands = [
        ("frontend", "echo hello"),
        ("backend", "exit 3"),
        // Kills the shell of octok that runs the command, as the OOM killer would.
        ("docs", KILL_THE_SHELL_OF_OCTOK),
    ];
    for (repo, run) in commands {
        env.octok(&["repo", "set", repo, "--run", run])
            .assert()
            .success();
    }
    env.octok(&["repo", "set", "frontend", "--alias", "web"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    env.octok(&["up", "--branch", "feat/login"])
        .assert()
        .code(1);
    env
}

/// The folder of the last run of `feat-login`, as `latest` points at it.
fn last_run_dir(env: &Env) -> PathBuf {
    let runs = env.dir.path().join("logs/deeptree/feat-login");
    runs.join(fs::read_link(runs.join("latest")).unwrap())
}

#[test]
fn logs_shows_how_each_repo_of_the_last_run_ended() {
    let env = env_with_a_run();
    let run = last_run_dir(&env).display().to_string();

    let stdout = env.stdout(&["logs", "--branch", "feat/login"]);

    assert_eq!(
        stdout.replace(&run, "<run>"),
        "web      succeeded             <run>/repos/frontend/terminal.log\n\
         backend  failed (exit code 3)  <run>/repos/backend/terminal.log\n\
         docs     failed (signal 9)     <run>/repos/docs/terminal.log\n\
         <run>\n"
    );
}

#[test]
fn logs_says_which_repos_are_running_and_which_were_interrupted() {
    let sleeping = Sleeping::here();
    let up = sleeping.up();
    // The label and how the repo ended, from the row of the repo.
    let how = || -> Vec<String> {
        let stdout = sleeping.env.stdout(&["logs", "--branch", "feat/login"]);
        let row = stdout.lines().next().unwrap();
        row.split("  ").take(2).map(String::from).collect()
    };

    assert_eq!(how(), ["frontend", "running"]);
    up.signal("-KILL");
    up.finish();
    assert_eq!(how(), ["frontend", "interrupted"]);
    sleeping.assert_stopped();
}

#[test]
fn logs_of_a_repo_prints_its_terminal_log() {
    let env = env_with_a_run();

    let stdout = env.stdout(&["logs", "web", "--branch", "feat/login"]);

    assert_eq!(stdout, "$ echo hello\nhello\nended (exit status: 0)\n");
}

#[test]
fn rm_keeps_the_logs_until_rm_with_logs_deletes_them() {
    let env = env_with_a_run();
    let run = last_run_dir(&env);

    env.octok(&["rm", "feat/login"]).assert().success();
    assert!(run.is_dir());
    let stdout = env.stdout(&["logs", "web", "--branch", "feat/login"]);
    assert_eq!(stdout, "$ echo hello\nhello\nended (exit status: 0)\n");

    env.octok(&["rm", "--logs", "feat/login"])
        .assert()
        .success()
        .stdout("removed workspace `feat/login` from deeptree\n");
    assert!(!env.dir.path().join("logs/deeptree/feat-login").exists());
    env.octok(&["rm", "--logs", "feat/login"])
        .assert()
        .code(3)
        .stderr(predicate::str::contains("no workspace for `feat/login`"));
}

#[test]
fn logs_takes_a_run_and_refuses_one_that_does_not_exist() {
    let env = env_with_a_run();
    let first = last_run_dir(&env);
    env.octok(&["repo", "set", "web", "--run", "echo again"])
        .assert()
        .success();
    env.octok(&["up", "web", "--branch", "feat/login"])
        .assert()
        .success();
    let id = first.file_name().unwrap().to_str().unwrap();

    let stdout = env.stdout(&["logs", "web", "--branch", "feat/login", "--run", id]);
    assert_eq!(stdout, "$ echo hello\nhello\nended (exit status: 0)\n");
    env.octok(&["logs", "--branch", "feat/login", "--run", "nope"])
        .assert()
        .code(3)
        .stdout("")
        .stderr("error: workspace `feat/login` has no run `nope`\n");
    let latest = last_run_dir(&env);
    let latest = latest.file_name().unwrap().to_str().unwrap();
    let args = [
        "--json",
        "logs",
        "backend",
        "--branch",
        "feat/login",
        "--run",
        latest,
    ];
    let (code, document) = env.document(&args);
    assert_eq!(code, Some(3));
    assert_eq!(
        document["error"],
        serde_json::json!({
            "code": "run_not_found",
            "message": format!("run `{latest}` of workspace `feat/login` did not start repo `backend`"),
            "workspace": "feat-login",
            "run": latest,
            "repo": "backend",
        })
    );
}

#[test]
fn logs_json_describes_the_run_without_its_output() {
    let env = env_with_a_run();
    let run = last_run_dir(&env);
    let terminal = |repo: &str| run.join("repos").join(repo).join("terminal.log");

    let out = env
        .octok(&["--json", "logs", "--branch", "feat/login"])
        .output()
        .unwrap();
    let web = env.json(&["--json", "logs", "web", "--branch", "feat/login"]);

    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(!stdout.contains("hello"), "{stdout}");
    let document: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let names: Vec<&String> = document.as_object().unwrap().keys().collect();
    assert_eq!(
        names,
        [
            "schema",
            "run",
            "project",
            "workspace",
            "branch",
            "started",
            "stopped",
            "ended",
            "repos",
            "state",
            "path"
        ]
    );
    assert_eq!(document["run"], run.file_name().unwrap().to_str().unwrap());
    assert_eq!(document["project"], "deeptree");
    assert_eq!(document["workspace"], "feat-login");
    assert_eq!(document["branch"], "feat/login");
    assert_eq!(document["state"], "ended");
    assert_eq!(document["path"], run.display().to_string());
    let repos = document["repos"].as_array().unwrap();
    let keys: Vec<&str> = repos
        .iter()
        .map(|repo| repo["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["frontend", "backend", "docs"]);
    for repo in repos {
        let key = repo["key"].as_str().unwrap();
        assert_eq!(repo["terminal"], terminal(key).display().to_string());
    }
    assert_eq!(repos[0]["alias"], "web");
    assert_eq!(repos[0]["location"], "local");
    let checkout = env.workspace_dir("feat-login").join("frontend");
    assert_eq!(repos[0]["head"], git(&checkout, &["rev-parse", "HEAD"]));
    assert_eq!(repos[0].get("commit"), None);
    assert_eq!(repos[1]["outcome"], "failed");
    assert_eq!(repos[1]["code"], 3);
    assert_eq!(web["repos"].as_array().unwrap().len(), 1);
    assert_eq!(web["repos"][0]["key"], "frontend");
    assert_eq!(web["path"], document["path"]);
}

#[test]
fn logs_json_says_where_the_copied_files_are() {
    let env = Env::with_repos(&["frontend", "backend"]);
    let run = "mkdir -p logs && echo call > logs/a.log";
    env.octok(&["repo", "set", "frontend", "--run", run, "--log", "logs"])
        .assert()
        .success();
    env.octok(&["repo", "set", "backend", "--run", "echo hi"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    env.octok(&["up", "--branch", "feat/login"])
        .assert()
        .success();

    let document = env.json(&["--json", "logs", "--branch", "feat/login"]);

    let files = last_run_dir(&env).join("repos/frontend/files");
    let repos = &document["repos"];
    assert_eq!(repos[0]["logs"], serde_json::json!(["logs"]));
    assert_eq!(repos[0]["files"], files.display().to_string());
    assert_eq!(
        fs::read_to_string(files.join("logs/a.log")).unwrap(),
        "call\n"
    );
    assert_eq!(repos[1]["logs"], serde_json::json!([]));
    assert_eq!(repos[1]["files"], serde_json::Value::Null);
}

#[test]
fn logs_without_a_run_says_how_to_start_one() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["branch", "feat/login"]).assert().success();

    env.octok(&["logs", "--branch", "feat/login"])
        .assert()
        .code(3)
        .stdout("")
        .stderr("error: workspace `feat/login` has no run: start one with `octok up`\n");
    let (code, document) = env.document(&["--json", "logs", "frontend", "--branch", "feat/login"]);
    assert_eq!(code, Some(3));
    assert_eq!(document["error"]["code"], "no_runs");
    assert_eq!(document["error"]["workspace"], "feat-login");
    assert_eq!(document["error"]["repo"], "frontend");
}

#[test]
fn logs_of_a_workspace_that_does_not_exist_says_so() {
    let env = Env::with_repos(&["frontend"]);

    let (code, document) = env.document(&["--json", "logs", "--branch", "feat/nope"]);

    assert_eq!(code, Some(3));
    assert_eq!(document["error"]["code"], "workspace_not_found");
    assert_eq!(document["error"]["workspace"], "feat-nope");
}

#[test]
fn logs_uses_the_workspace_of_the_current_directory() {
    let env = env_with_a_run();
    let run = last_run_dir(&env);

    let out = env
        .octok(&["logs"])
        .current_dir(env.workspace_dir("feat-login").join("frontend"))
        .output()
        .unwrap();

    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.ends_with(&format!("\n{}\n", run.display())),
        "{stdout}"
    );
    env.octok(&["logs"])
        .current_dir(env.dir.path())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("octok logs --branch <branch>"));
}

#[test]
fn open_opens_every_repo_of_the_workspace_in_its_own_window() {
    let env = env_with_workspace_on_two_machines();

    env.octok(&["open", "code", "--branch", "feat/login"])
        .assert()
        .success();

    assert_eq!(
        env.editor_calls(),
        [
            vec!["code".to_string(), local_worktree(&env, "frontend")],
            vec![
                "code".into(),
                "--remote".into(),
                "ssh-remote+vm".into(),
                remote_worktree(&env, "backend"),
            ],
        ]
    );
}

#[test]
fn open_without_branch_opens_the_workspace_of_the_current_directory() {
    let env = env_with_workspace_on_two_machines();
    let subfolder = env.workspace_dir("feat-login").join("frontend/src");
    fs::create_dir(&subfolder).unwrap();

    env.octok(&["open", "cursor"])
        .current_dir(subfolder)
        .assert()
        .success();

    assert_eq!(env.editor_calls().len(), 2);
    assert!(env.editor_calls().iter().all(|call| call[0] == "cursor"));
}

#[test]
fn open_without_branch_from_the_workspace_folder_opens_every_repo() {
    let env = env_with_workspace_on_two_machines();

    env.octok(&["open", "code"])
        .current_dir(env.workspace_dir("feat-login"))
        .assert()
        .success();

    assert_eq!(
        env.editor_calls()
            .iter()
            .map(|call| call.last().unwrap().clone())
            .collect::<Vec<_>>(),
        [
            local_worktree(&env, "frontend"),
            remote_worktree(&env, "backend")
        ]
    );
}

#[test]
fn open_lets_git_ask_for_credentials_in_the_terminals_of_the_editor() {
    let env = env_with_workspace_on_two_machines();

    env.octok(&["open", "code", "--branch", "feat/login"])
        .env_remove("GIT_TERMINAL_PROMPT")
        .assert()
        .success();

    let editor_env = fs::read_to_string(env.machine_file("editor env.log")).unwrap();
    assert_eq!(
        editor_env,
        "GIT_TERMINAL_PROMPT unset\nGIT_TERMINAL_PROMPT unset\n"
    );
}

#[test]
fn open_of_some_repos_opens_only_those() {
    let env = env_with_workspace_on_two_machines();

    env.octok(&["open", "code", "backend", "--branch", "feat/login"])
        .assert()
        .success();

    let calls = env.editor_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].last(), Some(&remote_worktree(&env, "backend")));
}

#[test]
fn open_takes_the_branch_as_b() {
    let env = env_with_workspace_on_two_machines();

    env.octok(&["open", "code", "-b", "feat/login"])
        .assert()
        .success();

    assert_eq!(env.editor_calls().len(), 2);
}

#[test]
fn open_of_a_repo_without_worktree_opens_nothing() {
    let env = env_with_workspace_on_two_machines();
    env.octok(&["repo", "add", &env.remote("agent")])
        .assert()
        .success();

    env.octok(&["open", "code", "--branch", "feat/login"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "has no worktree in workspace `feat/login`",
        ));

    assert!(env.editor_calls().is_empty());
}

#[test]
fn open_of_an_unknown_repo_opens_nothing() {
    let env = env_with_workspace_on_two_machines();

    env.octok(&["open", "code", "nope", "--branch", "feat/login"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("repo `nope` is not registered"));

    assert!(env.editor_calls().is_empty());
}

#[test]
fn open_reports_each_repo_and_a_failing_one_does_not_stop_the_others() {
    let env = env_with_workspace_on_two_machines();

    let out = env
        .octok(&["open", "code", "--branch", "feat/login"])
        .env("FAKE_EDITOR_FAIL", "frontend")
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(6));
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!(
            "frontend  failed\nbackend   opened vm:{}\n",
            remote_worktree(&env, "backend")
        )
    );
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.starts_with("error: frontend: "), "{stderr}");
    assert!(stderr.contains("cannot open"), "{stderr}");
    assert_eq!(env.editor_calls().len(), 2);
}

#[test]
fn open_with_an_editor_that_is_not_installed_fails_once() {
    let env = env_with_workspace_on_two_machines();
    let mut path = OsString::from(env.machine_dir().join("bin"));
    path.push(":/usr/bin:/bin");

    let out = env
        .octok(&["open", "windsurf", "--branch", "feat/login"])
        .env("PATH", path)
        .output()
        .unwrap();

    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8(out.stderr).unwrap();
    let not_found = "`windsurf` not found: install it or add it to PATH";
    assert_eq!(stderr.matches(not_found).count(), 1, "{stderr}");
}

#[test]
fn open_of_an_unknown_editor_lists_the_editors() {
    let env = Env::new();

    env.octok(&["open", "zed"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "[possible values: code, cursor, windsurf, codium]",
        ));
}

#[test]
fn open_json_reports_the_path_of_each_repo() {
    let env = env_with_workspace_on_two_machines();

    let report = env.json(&["open", "code", "--branch", "feat/login", "--json"]);

    assert_eq!(report["project"], "deeptree");
    assert_eq!(report["workspace"], "feat-login");
    assert_eq!(report["repos"][0]["key"], "frontend");
    assert_eq!(
        report["repos"][0]["outcome"]["path"],
        local_worktree(&env, "frontend")
    );
    assert_eq!(report["repos"][1]["key"], "backend");
    assert_eq!(
        report["repos"][1]["outcome"]["path"],
        format!("vm:{}", remote_worktree(&env, "backend"))
    );
}

/// The workspace `feat-login` of a frontend on this machine and a backend on `vm`.
fn env_with_workspace_on_two_machines() -> Env {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    env
}

/// The worktree of `repo` in `feat-login` on this machine.
fn local_worktree(env: &Env, repo: &str) -> String {
    env.workspace_dir("feat-login")
        .join(repo)
        .display()
        .to_string()
}

/// The worktree of `repo` in `feat-login` on the other machine.
fn remote_worktree(env: &Env, repo: &str) -> String {
    env.machine_root()
        .join("workspaces/deeptree/feat-login")
        .join(repo)
        .display()
        .to_string()
}

const APP_PY: &str = "import os\n\n\ndef main():\n    return os.name\n\n\nrun(port=8000)\n";

/// A project whose repo `backend` tracks `app.py`, and the workspace `feat-login`.
/// `location` is where the repo lives: `None` is this machine.
fn env_with_app(location: Option<&str>) -> Env {
    let env = Env::with_repos(&[]);
    let url = env.remote("backend");
    commit_file(&env.remote_dir("backend"), "app.py", APP_PY);
    let mut add = vec!["repo", "add", &url];
    add.extend(
        location
            .iter()
            .flat_map(|location| ["--location", location]),
    );
    env.octok(&add).assert().success();
    env.octok(&["branch", "feat/login"]).assert().success();
    env
}

fn commit_file(repo: &Path, file: &str, content: &str) {
    fs::write(repo.join(file), content).unwrap();
    git(repo, &["add", "--all"]);
    commit(repo, "change a file");
}

/// Dev changes made in the checkout of `feat-login` are saved, shown, and found again in
/// a new workspace. `workspaces` is the folder of the workspaces of the project.
fn assert_dev_changes_reach_a_new_workspace(env: &Env, workspaces: &Path) {
    let login = workspaces.join("feat-login/backend");
    fs::write(
        login.join("app.py"),
        APP_PY.replace("port=8000", "port=9005"),
    )
    .unwrap();
    fs::write(login.join(".env"), "TOKEN=secret\n").unwrap();

    env.octok(&["dev", "save", "--file", ".env", "--branch", "feat/login"])
        .assert()
        .success()
        .stdout("backend\n  changed  app.py\n  new      .env\n");
    env.octok(&["dev", "show"]).assert().success().stdout(
        predicate::str::contains("  changed  app.py\n  new      .env\n")
            .and(predicate::str::contains(
                "-run(port=8000)\n+run(port=9005)\n",
            ))
            .and(predicate::str::contains("secret").not()),
    );
    assert_eq!(git(&login, &["status", "--porcelain"]), "");

    env.octok(&["branch", "feat/other"]).assert().success();
    let other = workspaces.join("feat-other/backend");
    let app = fs::read_to_string(other.join("app.py")).unwrap();
    assert!(app.contains("port=9005"), "{app}");
    assert_eq!(
        fs::read_to_string(other.join(".env")).unwrap(),
        "TOKEN=secret\n"
    );
    assert_eq!(git(&other, &["status", "--porcelain"]), "");
}

#[test]
fn dev_save_keeps_the_changes_of_a_checkout_for_every_new_workspace() {
    let env = env_with_app(None);

    assert_dev_changes_reach_a_new_workspace(&env, &env.dir.path().join("workspaces/deeptree"));
}

#[test]
fn dev_changes_work_for_a_repo_on_the_other_machine() {
    let env = env_with_app(Some("vm"));

    assert_dev_changes_reach_a_new_workspace(&env, &env.machine_root().join("workspaces/deeptree"));
}

#[test]
fn dev_save_uses_the_workspace_of_the_current_directory_and_says_when_nothing_is_saved() {
    let env = env_with_app(None);
    let checkout = env.workspace_dir("feat-login").join("backend");

    env.octok(&["dev", "save"])
        .current_dir(&checkout)
        .assert()
        .success()
        .stdout("backend\n  no dev changes\n");
    env.octok(&["dev", "save"])
        .current_dir(env.dir.path())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("octok dev save --branch <branch>"));
    env.octok(&["dev", "save", "--file", "nope.env"])
        .current_dir(&checkout)
        .assert()
        .code(3)
        .stderr(predicate::str::contains(
            "no checkout has the file `nope.env`",
        ));
}

#[test]
fn branch_is_refused_when_the_dev_changes_no_longer_apply_unless_allowed() {
    let env = env_with_app(None);
    let login = env.workspace_dir("feat-login").join("backend");
    fs::write(
        login.join("app.py"),
        APP_PY.replace("port=8000", "port=9005"),
    )
    .unwrap();
    env.octok(&["dev", "save", "--branch", "feat/login"])
        .assert()
        .success();
    let upstream = APP_PY.replace("port=8000", "port=8080");
    commit_file(&env.remote_dir("backend"), "app.py", &upstream);

    env.octok(&["branch", "feat/other"])
        .assert()
        .code(5)
        .stdout("")
        .stderr(
            predicate::str::contains("the dev changes of `backend` no longer apply to: app.py")
                .and(predicate::str::contains("--allow-stale-dev")),
        );
    assert!(!env.workspace_dir("feat-other").exists());

    env.octok(&["checkout", "-b", "feat/other", "--allow-stale-dev"])
        .assert()
        .success();
    let other = env.workspace_dir("feat-other").join("backend");
    assert_eq!(fs::read_to_string(other.join("app.py")).unwrap(), upstream);
}

#[test]
fn the_saved_dev_changes_do_not_follow_a_repo_to_another_machine() {
    let env = env_with_app(None);
    let login = env.workspace_dir("feat-login").join("backend");
    fs::write(
        login.join("app.py"),
        APP_PY.replace("port=8000", "port=9005"),
    )
    .unwrap();
    env.octok(&["dev", "save", "--branch", "feat/login"])
        .assert()
        .success();
    env.octok(&["rm", "feat/login"]).assert().success();
    let saved = env.dir.path().join("dev/deeptree/backend");
    assert!(saved.is_dir());

    env.octok(&["repo", "set", "backend", "--location", "vm"])
        .assert()
        .success();

    assert!(!saved.exists());
    env.octok(&["dev", "show"])
        .assert()
        .success()
        .stdout("backend\n  no dev changes\n");
}

#[test]
fn dev_show_json_lists_the_saved_files_and_the_diff_of_each_repo() {
    let env = env_with_app(None);
    let login = env.workspace_dir("feat-login").join("backend");
    fs::write(
        login.join("app.py"),
        APP_PY.replace("port=8000", "port=9005"),
    )
    .unwrap();
    fs::write(login.join(".env"), "TOKEN=secret\n").unwrap();
    env.octok(&["dev", "save", "--file", ".env", "--branch", "feat/login"])
        .assert()
        .success();

    let shown = env.json(&["dev", "show", "--json"]);

    assert_eq!(shown["schema"], 1);
    assert_eq!(shown["project"], "deeptree");
    let backend = &shown["repos"][0];
    assert_eq!(backend["key"], "backend");
    assert_eq!(backend["alias"], serde_json::Value::Null);
    assert_eq!(backend["changed"], serde_json::json!(["app.py"]));
    assert_eq!(backend["new"], serde_json::json!([".env"]));
    let diff = backend["diff"].as_str().unwrap();
    assert!(diff.contains("-run(port=8000)\n+run(port=9005)"), "{diff}");
    assert!(!shown.to_string().contains("secret"), "{shown}");
}

fn current_branch(checkout: &Path) -> String {
    git(checkout, &["branch", "--show-current"])
}

#[test]
fn pr_review_puts_each_repo_on_its_pull_request_or_branch_and_the_others_on_the_base() {
    let env = Env::with_a_pull_request();
    let path = env.workspace_dir("pr-backend-12");

    env.octok(&[
        "pr",
        "review",
        "--branch",
        "agent=fix/prompt",
        "--pr",
        "backend=12",
    ])
    .assert()
    .success()
    .stdout(format!("{}\n", path.display()))
    .stderr(
        "backend: pull request #12 is the branch `feat/login`\n\
         created workspace `pr-backend-12` in deeptree\n  \
         branch from the remote: backend, agent\n  \
         new branch from the base: frontend\n",
    );

    assert_eq!(current_branch(&path.join("backend")), "feat/login");
    assert_eq!(current_branch(&path.join("agent")), "fix/prompt");
    assert_eq!(current_branch(&path.join("frontend")), "pr-backend-12");
    assert_eq!(
        git(&path.join("backend"), &["rev-parse", "HEAD"]),
        git(&env.remote_dir("backend"), &["rev-parse", "feat/login"])
    );
    env.octok(&["pull", "pr-backend-12"])
        .assert()
        .success()
        .stdout(predicate::str::contains("backend   up to date"));
    env.octok(&["rm", "pr-backend-12"]).assert().success();
    assert!(!path.exists());
}

#[test]
fn pr_review_names_the_workspace_after_the_pull_request_the_branch_or_the_given_name() {
    let env = Env::with_a_pull_request();
    env.octok(&["repo", "set", "backend", "--alias", "api"])
        .assert()
        .success();
    let path = |name: &str| format!("{}\n", env.workspace_dir(name).display());

    assert_eq!(
        env.stdout(&["pr", "review", "--pr", "api=#12"]),
        path("pr-api-12")
    );
    env.octok(&["rm", "pr-api-12"]).assert().success();
    assert_eq!(
        env.stdout(&["pr", "review", "--branch", "agent=fix/prompt"]),
        path("fix-prompt")
    );
    assert_eq!(
        env.stdout(&[
            "pr",
            "review",
            "--pr",
            "backend=12",
            "--name",
            "review/login"
        ]),
        path("review-login")
    );

    let named = env.workspace_dir("review-login");
    assert_eq!(current_branch(&named.join("backend")), "feat/login");
    assert_eq!(current_branch(&named.join("frontend")), "review/login");
    assert_eq!(
        current_branch(&env.workspace_dir("fix-prompt").join("frontend")),
        "fix/prompt"
    );
}

#[test]
fn pr_review_refuses_what_it_cannot_review_and_creates_nothing() {
    let env = Env::with_a_pull_request();
    env.pull_request("backend", 13, "patch-1", true);
    let refused = |code: i32, args: &[&str], message: &str| {
        env.octok(args)
            .assert()
            .code(code)
            .stdout("")
            .stderr(predicate::str::contains(message));
    };

    refused(
        2,
        &["pr", "review"],
        "error: nothing to review: choose a pull request or a branch for at least one repo",
    );
    refused(
        1,
        &["pr", "review", "--pr", "backend=13"],
        "error: pull request #13 of `backend` comes from a fork",
    );
    refused(
        1,
        &["pr", "review", "--pr", "backend=99"],
        "Could not resolve to a PullRequest with the number of 99",
    );
    refused(
        2,
        &[
            "pr",
            "review",
            "--pr",
            "backend=12",
            "--branch",
            "backend=x",
        ],
        "error: repo `backend` is given more than once",
    );
    refused(
        3,
        &["pr", "review", "--pr", "billing=12"],
        "error: repo `billing` is not registered",
    );
    refused(
        3,
        &["pr", "review", "--branch", "frontend=feat/login"],
        "error: repo `frontend` has no branch `feat/login` on its remote",
    );
    let misuse = |args: &[&str], message: &str| refused(2, args, message);
    let number = "expected `<repo>=<number>`, e.g. `backend=12`";
    misuse(&["pr", "review", "--pr", "backend"], number);
    misuse(&["pr", "review", "--pr", "backend=twelve"], number);
    misuse(
        &["pr", "review", "--branch", "agent="],
        "expected `<repo>=<branch>`, e.g. `agent=fix/prompt`",
    );

    assert!(!env.dir.path().join("workspaces").exists());
}

#[test]
fn pr_review_checks_every_flag_before_it_asks_gh_anything() {
    let env = Env::with_a_pull_request();

    env.octok(&["pr", "review", "--pr", "backend=12", "--branch", "nope=x"])
        .assert()
        .code(3)
        .stderr("error: repo `nope` is not registered\n");
}

#[test]
fn pr_review_remembers_what_a_workspace_reviews() {
    let env = Env::with_a_pull_request();
    env.pull_request("agent", 7, "fix/prompt", false);
    let path = env.workspace_dir("pr-backend-12");
    env.octok(&["pr", "review", "--pr", "backend=12"])
        .assert()
        .success();
    let project_file = env.read("projects/deeptree.yaml");
    assert!(
        project_file.contains(
            "workspaces:\n  pr-backend-12:\n    branch: pr-backend-12\n    repos:\n      \
             backend:\n        branch: feat/login\n"
        ),
        "{project_file}"
    );

    env.octok(&[
        "pr",
        "review",
        "--pr",
        "backend=12",
        "--pr",
        "agent=7",
        "--name",
        "pr-backend-12",
    ])
    .assert()
    .code(5)
    .stdout("")
    .stderr(predicate::str::contains(
        "error: workspace `pr-backend-12` already reviews other branches: backend=feat/login\n\
         remove it with `octok rm pr-backend-12`, or choose another name with `--name`\n",
    ));
    assert_eq!(current_branch(&path.join("agent")), "pr-backend-12");

    // Any command that completes the workspace puts back the branch it reviews.
    fs::remove_dir_all(path.join("backend")).unwrap();
    env.octok(&["status"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "backend   no worktree: add it with `octok checkout pr-backend-12`\n",
        ));
    env.octok(&["checkout", "pr-backend-12"])
        .assert()
        .success()
        .stderr(
            "completed workspace `pr-backend-12` in deeptree\n  \
             branch restored from the cache: backend\n",
        );
    assert_eq!(current_branch(&path.join("backend")), "feat/login");

    env.octok(&["rm", "pr-backend-12"]).assert().success();
    assert!(!env.read("projects/deeptree.yaml").contains("workspaces"));
}

#[test]
fn pr_review_refuses_a_branch_that_another_workspace_has() {
    let env = Env::with_a_pull_request();
    let own = env.workspace_dir("feat-login");
    env.octok(&["checkout", "feat/login"]).assert().success();

    env.octok(&["pr", "review", "--pr", "backend=12"])
        .assert()
        .code(5)
        .stderr(predicate::str::contains(format!(
            "error: branch `feat/login` of `backend` is already checked out in {}",
            // git names the folder by its real path.
            own.join("backend").canonicalize().unwrap().display()
        )));

    assert!(!env.workspace_dir("pr-backend-12").exists());
}

#[test]
fn pr_review_at_a_terminal_asks_what_to_take_for_each_repo() {
    let env = Env::with_a_pull_request();
    env.pull_request("backend", 13, "patch-1", true);

    let mut terminal = env.terminal(&["pr", "review"]);
    expect(&mut terminal, "✔ No open pull requests of frontend\r\n");
    expect(&mut terminal, "? Pull request of frontend");
    expect(
        &mut terminal,
        "  Another branch…\r\n❯ None, stay on base `main`\r\n",
    );
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[ENTER]);
    expect(
        &mut terminal,
        "✔ Pull request of frontend · None, stay on base `main`\r\n",
    );
    expect(&mut terminal, "✔ 2 open pull requests of backend\r\n");
    expect(
        &mut terminal,
        "  #12  Change 12 (feat/login, alice)\r\n  \
         #13  Change 13 (patch-1, alice, from a fork)\r\n  \
         Another branch…\r\n\
         ❯ None, stay on base `main`\r\n",
    );
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[UP, UP, ENTER]);
    expect(
        &mut terminal,
        &format!(
            "✔ Pull request of backend · #13 Change 13\r\n{ANSWER_ERASED}  \
             ▲ pull request #13 of `backend` comes from a fork: octok can only review a\r\n    \
             branch of the repo itself\r\n"
        ),
    );
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[UP, UP, UP, ENTER]);
    expect(
        &mut terminal,
        "✔ Pull request of backend · #12 Change 12\r\n",
    );
    expect(
        &mut terminal,
        "• backend: pull request #12 is the branch `feat/login`\r\n",
    );
    expect(&mut terminal, "✔ No open pull requests of agent\r\n");
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[UP, ENTER]);
    expect(
        &mut terminal,
        &format!("✔ Pull request of agent · Another branch…\r\n{ANSWER_ERASED}"),
    );
    type_line(&mut terminal, "? Branch of agent", "fix/nope");
    expect(
        &mut terminal,
        &format!(
            "✔ Branch of agent · fix/nope\r\n{ANSWER_ERASED}  \
             ▲ repo `agent` has no branch `fix/nope` on its remote\r\n"
        ),
    );
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[UP, ENTER]);
    type_line(&mut terminal, "? Branch of agent", "fix/prompt");
    expect(&mut terminal, "✔ Branch of agent · fix/prompt\r\n");
    let printed = finish(terminal);

    assert!(
        printed.contains("created workspace `pr-backend-12` in deeptree"),
        "{printed}"
    );
    let path = env.workspace_dir("pr-backend-12");
    assert_eq!(current_branch(&path.join("frontend")), "pr-backend-12");
    assert_eq!(current_branch(&path.join("backend")), "feat/login");
    assert_eq!(current_branch(&path.join("agent")), "fix/prompt");
}

#[test]
fn pr_review_at_a_terminal_with_nothing_chosen_creates_nothing() {
    let env = Env::with_repos(&["frontend"]);

    let mut terminal = env.terminal(&["pr", "review"]);
    expect(&mut terminal, "✔ No open pull requests of frontend\r\n");
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[ENTER]);
    expect(
        &mut terminal,
        "✔ Pull request of frontend · None, stay on base `main`\r\n",
    );
    expect(&mut terminal, "error: nothing to review");
    terminal.exp_eof().unwrap();

    assert!(!env.dir.path().join("workspaces").exists());
}

#[test]
fn pr_review_lists_a_long_or_hostile_title_on_one_line() {
    let env = Env::with_repos(&["backend"]);
    let title = format!(
        "Fix\u{1b}[31m the\tcolours of {}",
        "the whole login flow ".repeat(10)
    );
    for (number, title, author, from_fork) in [
        (
            7,
            "Fix the colours",
            serde_json::json!({"login": "bob"}),
            false,
        ),
        (120, title.as_str(), serde_json::Value::Null, true),
    ] {
        let pull_request = serde_json::json!({
            "number": number,
            "title": title,
            "headRefName": "feat/x",
            "author": author,
            "isCrossRepository": from_fork,
        });
        env.gh_file(
            "backend",
            &format!("{number}.json"),
            &pull_request.to_string(),
        );
    }

    let mut terminal = env.terminal_sized(200, &["pr", "review"]);
    let shown = expect(
        &mut terminal,
        "  #120  Fix [31m the colours of the whole login flow the whole login flow the... \
         (feat/x, from a fork)\r\n  \
         #7    Fix the colours (feat/x, bob)\r\n",
    );
    assert!(!shown.contains("\u{1b}[31m"), "{shown:?}");
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "error: nothing to review");
    terminal.exp_eof().unwrap();
}

#[test]
fn pr_review_fits_each_pull_request_on_one_row_of_the_terminal() {
    let env = Env::with_repos(&["backend"]);
    let title = "Rework the session handling so that tokens are refreshed before expiry.x";
    assert_eq!(title.len(), 72);
    for (number, title, author, from_fork) in [
        (7, "Fix typo", serde_json::json!({"login": "bob"}), false),
        (120, title, serde_json::Value::Null, true),
    ] {
        let pull_request = serde_json::json!({
            "number": number,
            "title": title,
            "headRefName": "feat/x",
            "author": author,
            "isCrossRepository": from_fork,
        });
        env.gh_file(
            "backend",
            &format!("{number}.json"),
            &pull_request.to_string(),
        );
    }

    let mut terminal = env.terminal_sized(80, &["pr", "review"]);
    // 79 columns: the title gives way to the hint, and the short one keeps all of it.
    expect(
        &mut terminal,
        "  #120  Rework the session handling so that tokens are... (feat/x, from a fork)\r\n  \
         #7    Fix typo (feat/x, bob)\r\n",
    );
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[UP, UP, UP, ENTER]);
    // The answer takes two rows of 80 columns, and both are erased.
    expect(
        &mut terminal,
        "✔ Pull request of backend · #120 Rework the session handling so that tokens\r\n  \
         are...\r\n\
         \x1b[?25h\x1b[2A\r\x1b[2K\x1b[1B\r\x1b[2K\x1b[1B\x1b[2A  \
         ▲ pull request #120 of `backend` comes from a fork: octok can only review a\r\n    \
         branch of the repo itself\r\n",
    );
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "error: nothing to review");
    terminal.exp_eof().unwrap();
}

#[test]
fn a_refusal_wraps_between_words_under_its_text_in_a_narrow_terminal() {
    let env = Env::with_a_pull_request();
    env.pull_request("backend", 13, "patch-1", true);

    let mut terminal = env.terminal_sized(40, &["pr", "review"]);
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "? Pull request of backend");
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[UP, UP, ENTER]);
    expect(
        &mut terminal,
        "✔ Pull request of backend · #13 Change\r\n  13\r\n\
         \x1b[?25h\x1b[2A\r\x1b[2K\x1b[1B\r\x1b[2K\x1b[1B\x1b[2A  \
         ▲ pull request #13 of `backend` comes\r\n    \
         from a fork: octok can only review a\r\n    \
         branch of the repo itself\r\n",
    );
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[CTRL_C]);
    let (code, _) = finish_with_code(terminal);

    assert_eq!(code, 130);
}

#[test]
fn a_refusal_breaks_only_at_spaces_in_a_narrow_terminal() {
    let env = Env::with_a_pull_request();

    let mut terminal = env.terminal_sized(40, &["pr", "review"]);
    for repo in ["frontend", "backend"] {
        expect(&mut terminal, &format!("? Pull request of {repo}"));
        wait_for_the_whole_question(&mut terminal, "enter select");
        press(&mut terminal, &[ENTER]);
    }
    expect(&mut terminal, "? Pull request of agent");
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[UP, ENTER]);
    type_line(&mut terminal, "? Branch of agent", "fix/nope");
    expect(
        &mut terminal,
        "  ▲ repo `agent` has no branch\r\n    `fix/nope` on its remote\r\n",
    );
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[CTRL_C]);
    let (code, _) = finish_with_code(terminal);

    assert_eq!(code, 130);
}

#[test]
fn a_key_hint_wraps_between_keys_in_a_narrow_terminal() {
    let env = Env::new();
    let mut terminal = env.terminal_sized(40, &["project", "init", "deeptree"]);
    type_line(&mut terminal, "? Base branch", "");
    expect(
        &mut terminal,
        "  ↑↓ move · type to filter\r\n  enter select\r\n",
    );
    press(&mut terminal, &[CTRL_C]);
    assert_eq!(finish_with_code(terminal).0, 130);

    let env = env_across_machines();
    let mut terminal = env.terminal_sized(40, &["branch", "feat/x"]);
    expect(
        &mut terminal,
        "  ↑↓ move · space toggle\r\n  type to filter · enter confirm\r\n",
    );
    press(&mut terminal, &[CTRL_C]);
    assert_eq!(finish_with_code(terminal).0, 130);
}

#[test]
fn a_long_question_and_its_answer_wrap_between_words_in_a_narrow_terminal() {
    let env = Env::new();
    env.octok(&["project", "init", "deeptree", "--base", "main"])
        .assert()
        .success();
    let url = env.remote("frontend");
    let args = ["repo", "add", url.as_str(), "--alias", "fe"];
    let args = [&args[..], &["--location", "local", "--base", "release"]].concat();
    let question = "? branch `release` is not on the remote\r\n  \
                    of `frontend`. Use it as base\r\n  \
                    anyway? (y/n) › No\r\n";

    let mut terminal = env.terminal_sized(40, &args);
    expect(&mut terminal, question);
    thread::sleep(Duration::from_millis(200));
    press(&mut terminal, &[CTRL_C]);
    expect(
        &mut terminal,
        "✖ branch `release` is not on the remote\r\n  \
         of `frontend`. Use it as base\r\n  \
         anyway? · cancelled\r\n",
    );
    assert_eq!(finish_with_code(terminal).0, 130);

    let mut terminal = env.terminal_sized(40, &args);
    expect(&mut terminal, question);
    thread::sleep(Duration::from_millis(200));
    press(&mut terminal, &["y"]);
    expect(
        &mut terminal,
        "✔ branch `release` is not on the remote\r\n  \
         of `frontend`. Use it as base\r\n  \
         anyway? · Yes\r\n",
    );
    finish(terminal);
}

#[test]
fn a_long_spinner_line_question_and_answer_wrap_between_words_in_a_narrow_terminal() {
    let env = Env::with_repos(&["shop-frontend"]);
    env.octok(&["repo", "set", "shop-frontend", "--alias", "frontend"])
        .assert()
        .success();

    let mut terminal = env.terminal_sized(40, &["pr", "review"]);
    expect(
        &mut terminal,
        "✔ No open pull requests of shop-frontend\r\n  (frontend)\r\n",
    );
    expect(
        &mut terminal,
        "? Pull request of shop-frontend\r\n  (frontend) ▏\r\n",
    );
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[ENTER]);
    expect(
        &mut terminal,
        "✔ Pull request of shop-frontend\r\n  (frontend) · None, stay on base `main`\r\n",
    );
    expect(&mut terminal, "error: nothing to review");
    terminal.exp_eof().unwrap();
}

#[test]
fn pr_review_still_asks_for_a_repo_whose_pull_requests_cannot_be_listed() {
    let env = Env::with_a_pull_request();
    env.gh_file("frontend", "error", "error connecting to api.github.com\n");

    let mut terminal = env.terminal(&["pr", "review"]);
    expect(
        &mut terminal,
        "✖ Cannot list the pull requests of frontend\r\n",
    );
    expect(&mut terminal, "error connecting to api.github.com");
    expect(&mut terminal, "? Pull request of frontend");
    expect(
        &mut terminal,
        "  Another branch…\r\n❯ None, stay on base `main`\r\n",
    );
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "✔ 1 open pull request of backend\r\n");
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[UP, UP, ENTER]);
    expect(
        &mut terminal,
        "✔ Pull request of backend · #12 Change 12\r\n",
    );
    wait_for_the_whole_question(&mut terminal, "? Pull request of agent");
    press(&mut terminal, &[ENTER]);
    let printed = finish(terminal);

    assert!(
        printed.contains("created workspace `pr-backend-12` in deeptree"),
        "{printed}"
    );
}

#[test]
fn ctrl_c_at_the_pull_request_list_creates_nothing() {
    let env = Env::with_a_pull_request();

    let mut terminal = env.terminal_in_color(&["pr", "review"]);
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[ENTER]);
    expect(&mut terminal, "Pull request of backend");
    wait_for_the_whole_question(&mut terminal, "enter select");
    press(&mut terminal, &[CTRL_C]);
    expect(
        &mut terminal,
        "\x1b[31m✖ Pull request of backend · cancelled\x1b[0m",
    );
    let (code, rest) = finish_with_code(terminal);

    assert_eq!(code, 130, "{rest:?}");
    assert!(rest.ends_with("\x1b[?25h"), "{rest:?}");
    assert!(!rest.contains("error:"), "{rest:?}");
    assert!(!env.dir.path().join("workspaces").exists());
}

#[test]
fn ctrl_c_while_reading_the_pull_requests_leaves_the_cursor_visible_and_creates_nothing() {
    let env = Env::with_a_pull_request();

    let mut terminal = env.terminal_with_slow("gh", "list", &["pr", "review"]);
    expect(&mut terminal, "Reading the pull requests of frontend…");
    press(&mut terminal, &[CTRL_C]);
    let (code, rest) = finish_with_code(terminal);

    assert_eq!(code, 130, "{rest:?}");
    assert!(
        rest.ends_with(
            "\r\x1b[2K\x1b[31m✖ Reading the pull requests of frontend… · cancelled\x1b[0m\r\n\x1b[?25h"
        ),
        "{rest:?}"
    );
    assert!(!rest.contains("^C"), "{rest:?}");
    assert!(!rest.contains("error:"), "{rest:?}");
    assert!(!env.dir.path().join("workspaces").exists());
}

#[test]
fn ctrl_c_while_a_spinner_line_wraps_replaces_each_of_its_rows() {
    let env = Env::with_a_pull_request();
    env.octok(&["repo", "set", "frontend", "--alias", "web"])
        .assert()
        .success();
    let mut slow = sized(40, env.slow_command("gh", "list", &["pr", "review"]));
    slow.env("NO_COLOR", "1");

    let mut terminal = spawn_command(slow, Some(TERMINAL_TIMEOUT_MS)).unwrap();
    expect(
        &mut terminal,
        "Reading the pull requests of frontend (web)…",
    );
    press(&mut terminal, &[CTRL_C]);
    let (code, rest) = finish_with_code(terminal);

    assert_eq!(code, 130, "{rest:?}");
    assert!(
        rest.ends_with(
            "\r\x1b[2K\x1b[1A\x1b[2K✖ Reading the pull requests of frontend\r\n  \
             (web)… · cancelled\r\n\x1b[?25h"
        ),
        "{rest:?}"
    );
}

#[test]
fn pr_review_stops_before_any_question_when_it_cannot_succeed() {
    let empty = Env::with_repos(&[]);
    let env = Env::with_a_pull_request();

    let mut terminal = empty.terminal(&["pr", "review"]);
    terminal
        .exp_string("error: project `deeptree` has no repos")
        .unwrap();
    terminal.exp_eof().unwrap();
    let mut terminal = env.terminal(&["pr", "review", "--name", "my review"]);
    terminal
        .exp_string("error: invalid branch `my review`")
        .unwrap();
    let rest = terminal.exp_eof().unwrap();

    assert!(!rest.contains("Pull request of"), "{rest}");
}

#[test]
fn json_is_accepted_before_and_after_any_command() {
    let env = Env::with_repos(&["frontend"]);

    for args in [["--json", "status"], ["status", "--json"]] {
        let (code, status) = env.document(&args);
        assert_eq!(code, Some(0));
        assert_eq!(status["schema"], 1);
        assert_eq!(status["project"], "deeptree");
    }
}

#[test]
fn project_commands_print_the_resulting_project_as_json() {
    let env = Env::new();
    let file = env.dir.path().join("projects/deeptree.yaml");
    let project = |base: &str| {
        serde_json::json!({
            "schema": 1,
            "project": "deeptree",
            "base": base,
            "location": "local",
            "ports": {},
            "file": file,
        })
    };

    let created = env.document(&["project", "init", "deeptree", "--base", "main", "--json"]);
    assert_eq!(created, (Some(0), project("main")));
    let changed = env.document(&["project", "set", "--base", "develop", "--json"]);
    assert_eq!(changed, (Some(0), project("develop")));
    let used = env.document(&["project", "use", "deeptree", "--json"]);
    assert_eq!(
        used,
        (
            Some(0),
            serde_json::json!({"schema": 1, "default": "deeptree"})
        )
    );
    let removed = env.document(&["project", "rm", "deeptree", "--json"]);
    assert_eq!(
        removed,
        (
            Some(0),
            serde_json::json!({"schema": 1, "removed": "deeptree", "default": null})
        )
    );
}

#[test]
fn project_set_location_json_reports_the_repos_cloned_again() {
    let env = Env::with_repos(&["frontend"]);

    let (code, moved) = env.document(&["project", "set", "--location", "vm", "--json"]);

    assert_eq!(code, Some(0));
    assert_eq!(moved["location"], env.machine_location("vm"));
    assert_eq!(
        moved["repos"],
        serde_json::json!([{"key": "frontend", "outcome": "cloned"}])
    );
}

#[test]
fn repo_commands_print_the_resulting_repo_as_json() {
    let env = Env::with_repos(&[]);
    let url = env.remote_with_branch("frontend", "develop");
    let repo = |alias: Option<&str>, base: &str| {
        serde_json::json!({
            "key": "frontend",
            "alias": alias,
            "url": url,
            "base": base,
            "location": "local",
            "logs": [],
        })
    };

    let added = env.document(&["repo", "add", &url, "--alias", "web", "--json"]);
    assert_eq!(
        added,
        (
            Some(0),
            serde_json::json!({"schema": 1, "project": "deeptree", "repo": repo(Some("web"), "main")})
        )
    );
    let changed = env.document(&[
        "repo",
        "set",
        "web",
        "--no-alias",
        "--base",
        "develop",
        "--json",
    ]);
    assert_eq!(
        changed,
        (
            Some(0),
            serde_json::json!({"schema": 1, "project": "deeptree", "repo": repo(None, "develop")})
        )
    );
    let in_workspace = env.document(&[
        "repo",
        "set",
        "frontend",
        "--run",
        "TOKEN=secret npm start",
        "--branch",
        "feat/login",
        "--json",
    ]);
    assert_eq!(
        in_workspace,
        (
            Some(0),
            serde_json::json!({
                "schema": 1,
                "project": "deeptree",
                "workspace": "feat-login",
                "repo": repo(None, "develop"),
            })
        )
    );
    let removed = env.document(&["repo", "rm", "frontend", "--json"]);
    assert_eq!(
        removed,
        (
            Some(0),
            serde_json::json!({"schema": 1, "project": "deeptree", "removed": "frontend"})
        )
    );
}

#[test]
fn fetch_json_reports_every_repo_and_exits_6_when_one_fails() {
    let env = Env::with_repos(&["frontend", "backend"]);
    fs::remove_dir_all(env.dir.path().join("cache/deeptree/backend.git")).unwrap();

    let fetched = env.document(&["fetch", "--json"]);
    assert_eq!(
        fetched,
        (
            Some(0),
            serde_json::json!({
                "schema": 1,
                "project": "deeptree",
                "repos": [
                    {"key": "frontend", "outcome": "fetched"},
                    {"key": "backend", "outcome": "cloned"},
                ],
            })
        )
    );

    fs::remove_dir_all(env.remote_dir("frontend")).unwrap();
    let out = env.octok(&["fetch", "--json"]).output().unwrap();
    let failed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(6));
    assert_eq!(failed["repos"][0]["key"], "frontend");
    assert_eq!(failed["repos"][0]["error"]["code"], "command_failed");
    let message = failed["repos"][0]["error"]["message"].as_str().unwrap();
    assert!(message.contains("git fetch"), "{message}");
    assert_eq!(
        failed["repos"][1],
        serde_json::json!({"key": "backend", "outcome": "fetched"})
    );
    // What git itself says is for people: the document already has the error.
    assert!(!String::from_utf8_lossy(&out.stderr).contains("error: frontend"));
}

#[test]
fn branch_and_checkout_json_describe_the_workspace_and_each_checkout() {
    let env = Env::with_repos(&["frontend", "backend"]);
    commit_on_new_branch(&env.remote_dir("backend"), "feat/shared", COMMIT_DATE);
    let workspace = |name: &str, frontend: &str, backend: &str| {
        let path = env.workspace_dir(name);
        serde_json::json!({
            "schema": 1,
            "project": "deeptree",
            "workspace": name,
            "path": path,
            "repos": [
                {"key": "frontend", "path": path.join("frontend"), "outcome": frontend},
                {"key": "backend", "path": path.join("backend"), "outcome": backend},
            ],
        })
    };

    let out = env
        .octok(&["branch", "feat/login", "--json"])
        .output()
        .unwrap();
    let created: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(created, workspace("feat-login", "created", "created"));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("created workspace"));

    let kept = env.document(&["checkout", "feat/login", "--json"]);
    assert_eq!(kept, (Some(0), workspace("feat-login", "kept", "kept")));

    fs::remove_dir_all(env.workspace_dir("feat-login").join("frontend")).unwrap();
    let restored = env.document(&["checkout", "feat/login", "--json"]);
    assert_eq!(
        restored,
        (Some(0), workspace("feat-login", "restored", "kept"))
    );

    let tracked = env.document(&["checkout", "feat/shared", "--json"]);
    assert_eq!(
        tracked,
        (Some(0), workspace("feat-shared", "created", "tracked"))
    );
}

#[test]
fn checkout_json_gives_the_path_of_a_checkout_on_another_machine() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();

    let (code, created) = env.document(&["checkout", "-b", "feat/login", "--json"]);

    assert_eq!(code, Some(0));
    let here = env.workspace_dir("feat-login");
    let there = env.machine_root().join("workspaces/deeptree/feat-login");
    assert_eq!(created["path"], serde_json::json!(here));
    assert_eq!(
        created["repos"][0]["path"],
        serde_json::json!(here.join("frontend"))
    );
    assert_eq!(
        created["repos"][1]["path"],
        format!("vm:{}", there.join("backend").display())
    );
}

#[test]
fn pr_review_json_describes_the_workspace() {
    let env = Env::with_a_pull_request();

    let (code, review) = env.document(&["pr", "review", "--pr", "backend=12", "--json"]);

    assert_eq!(code, Some(0));
    assert_eq!(review["workspace"], "pr-backend-12");
    assert_eq!(
        review["path"],
        serde_json::json!(env.workspace_dir("pr-backend-12"))
    );
    let outcomes: Vec<&str> = review["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|repo| repo["outcome"].as_str().unwrap())
        .collect();
    assert_eq!(outcomes, ["created", "tracked", "created"]);
}

#[test]
fn pull_json_reports_the_outcome_of_each_repo() {
    let env = Env::with_repos(&["frontend", "backend", "agent"]);
    env.octok(&["branch", "feat/login"]).assert().success();
    for name in ["frontend", "agent"] {
        git(
            &env.remote_dir(name),
            &["checkout", "--quiet", "-b", "feat/login"],
        );
    }
    commit(&env.remote_dir("frontend"), "pushed by a teammate");
    fs::remove_dir_all(env.remote_dir("backend")).unwrap();

    let out = env
        .octok(&["pull", "feat/login", "--json"])
        .output()
        .unwrap();

    let pulled: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(6));
    assert_eq!(pulled["schema"], 1);
    assert_eq!(pulled["project"], "deeptree");
    assert_eq!(pulled["workspace"], "feat-login");
    assert_eq!(
        pulled["repos"][0],
        serde_json::json!({"key": "frontend", "outcome": "updated"})
    );
    assert_eq!(pulled["repos"][1]["error"]["code"], "command_failed");
    assert_eq!(
        pulled["repos"][2],
        serde_json::json!({"key": "agent", "outcome": "up_to_date"})
    );
}

#[test]
fn rm_json_says_what_was_removed_or_why_it_was_refused() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["branch", "feat/login"]).assert().success();
    fs::write(
        env.workspace_dir("feat-login").join("frontend/draft.txt"),
        "wip",
    )
    .unwrap();

    let out = env.octok(&["rm", "feat/login", "--json"]).output().unwrap();
    let refused: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(out.stderr, b"");
    assert_eq!(refused["schema"], 1);
    let error = &refused["error"];
    assert_eq!(error["code"], "workspace_has_work");
    assert_eq!(error["workspace"], "feat-login");
    assert_eq!(
        error["reasons"],
        serde_json::json!(["frontend: uncommitted changes"])
    );
    let message = error["message"].as_str().unwrap();
    assert!(
        message.starts_with("workspace `feat/login` has work"),
        "{message}"
    );

    let removed = env.document(&["rm", "--force", "feat/login", "--json"]);
    assert_eq!(
        removed,
        (
            Some(0),
            serde_json::json!({"schema": 1, "project": "deeptree", "removed": "feat-login"})
        )
    );
    let (code, missing) = env.document(&["rm", "feat/login", "--json"]);
    assert_eq!(code, Some(3));
    assert_eq!(missing["error"]["code"], "workspace_not_found");
    // The name of the workspace, as `octok pull` gives it, not the branch as typed.
    assert_eq!(missing["error"]["workspace"], "feat-login");
    let (code, missing) = env.document(&["pull", "feat/login", "--json"]);
    assert_eq!(code, Some(3));
    assert_eq!(missing["error"]["workspace"], "feat-login");
}

#[test]
fn a_failure_exits_with_the_code_of_its_class() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["branch", "feat/login"]).assert().success();
    let code_of = |args: &[&str]| env.document(args).1["error"]["code"].clone();

    // 2: the command is not written the way octok takes it.
    env.octok(&["repo", "add", "not-a-url"]).assert().code(2);
    assert_eq!(
        code_of(&["repo", "add", "not-a-url", "--json"]),
        "invalid_url"
    );
    env.octok(&["pull"])
        .current_dir(env.dir.path())
        .assert()
        .code(2);
    // 3: what it names is not there.
    env.octok(&["repo", "rm", "nope"]).assert().code(3);
    assert_eq!(code_of(&["repo", "rm", "nope", "--json"]), "repo_not_found");
    env.octok(&["-p", "nope", "status"]).assert().code(3);
    // 5: it conflicts with what exists.
    env.octok(&["project", "init", "deeptree"]).assert().code(5);
    env.octok(&["branch", "feat/login"]).assert().code(5);
    assert_eq!(
        code_of(&["branch", "feat/login", "--json"]),
        "workspace_exists"
    );
    env.octok(&["repo", "rm", "frontend"]).assert().code(5);
    // 7: a machine or a program cannot be reached.
    env.octok(&["project", "set", "--location", "unreachable"])
        .assert()
        .code(7);
    let unreachable = ["project", "set", "--location", "unreachable", "--json"];
    assert_eq!(env.document(&unreachable).1["error"]["host"], "unreachable");
    // 1: anything else.
    env.octok(&["repo", "add", &env.remote_url("missing")])
        .assert()
        .code(1);
}

#[test]
fn a_failure_in_text_stays_on_stderr() {
    let env = Env::with_repos(&[]);

    env.octok(&["repo", "rm", "nope"])
        .assert()
        .code(3)
        .stdout("")
        .stderr("error: repo `nope` is not registered\n");
}

#[test]
fn a_command_octok_cannot_read_is_a_json_failure_too() {
    let env = Env::with_repos(&["frontend"]);

    for args in [
        vec!["--json", "nope"],
        vec!["repo", "set", "frontend", "--json"],
        vec!["status", "--json", "--nope"],
        vec!["status", "--json=true"],
    ] {
        let out = env.octok(&args).output().unwrap();
        let failure: serde_json::Value =
            serde_json::from_slice(&out.stdout).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(out.stderr, b"", "{args:?}");
        assert_eq!(failure["schema"], 1);
        assert_eq!(failure["error"]["code"], "usage");
        let message = failure["error"]["message"].as_str().unwrap();
        assert!(message.contains("Usage: octok"), "{message}");
        assert!(!message.starts_with("error: "), "{message}");
    }
    env.octok(&["nope"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::starts_with("error: "));
    env.octok(&["--help", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("octotask: "));
}

#[test]
fn json_at_a_terminal_asks_nothing() {
    let env = Env::new();

    let printed = finish(env.terminal(&["project", "init", "deeptree", "--json"]));
    assert_eq!(last_document(&printed)["base"], "staging");

    let url = env.remote_with_branch("frontend", "staging");
    let printed = finish(env.terminal(&["repo", "add", &url, "--json"]));
    assert_eq!(last_document(&printed)["repo"]["key"], "frontend");
    assert_eq!(
        last_document(&printed)["repo"]["alias"],
        serde_json::Value::Null
    );

    let mut terminal = env.terminal(&["pr", "review", "--json"]);
    let printed = terminal.exp_eof().unwrap();
    assert_eq!(
        last_document(&printed)["error"]["code"],
        "nothing_to_review"
    );
}

#[test]
fn json_at_a_terminal_refuses_a_base_missing_on_the_remote_without_asking() {
    let env = Env::with_repos(&[]);
    let url = env.remote("frontend");

    let mut terminal = env.terminal(&["repo", "add", &url, "--base", "nope", "--json"]);
    let printed = terminal.exp_eof().unwrap();

    let failure = last_document(&printed);
    assert_eq!(failure["error"]["code"], "base_not_found");
    assert_eq!(failure["error"]["repo"], "frontend");
    assert_eq!(failure["error"]["base"], "nope");
}

#[test]
fn json_at_a_terminal_keeps_ssh_from_asking() {
    let env = Env::with_repos(&[]);

    finish(env.terminal(&["project", "set", "--location", "vm", "--json"]));

    let log = fs::read_to_string(env.machine_file("ssh.log")).unwrap();
    let connections: Vec<&str> = log.lines().filter(|line| line.contains("-- vm ")).collect();
    assert!(!connections.is_empty(), "{log}");
    for connection in connections {
        assert!(connection.contains("BatchMode=yes"), "{connection}");
    }
}

#[test]
fn set_ssh_passphrase_is_refused_with_json() {
    let env = Env::with_repos(&[]);

    let (code, refused) = env.document(&["set-ssh-passphrase", "vm", "--json"]);

    assert_eq!(code, Some(2));
    assert_eq!(refused["error"]["code"], "needs_terminal");
    assert!(!env.machine_file("ssh-add.log").exists());
    assert!(!env.machine_file("ssh.log").exists());
}

#[test]
fn dev_save_json_is_the_document_of_dev_show() {
    let env = env_with_app(None);
    let login = env.workspace_dir("feat-login").join("backend");
    fs::write(
        login.join("app.py"),
        APP_PY.replace("port=8000", "port=9005"),
    )
    .unwrap();
    fs::write(login.join(".env"), "TOKEN=secret\n").unwrap();

    let saved = env.document(&[
        "dev",
        "save",
        "--file",
        ".env",
        "--branch",
        "feat/login",
        "--json",
    ]);

    assert_eq!(saved.0, Some(0));
    assert_eq!(saved, env.document(&["dev", "show", "--json"]));
    assert_eq!(saved.1["repos"][0]["new"], serde_json::json!([".env"]));
    assert!(!saved.1.to_string().contains("secret"), "{}", saved.1);
}

#[test]
fn up_json_prints_one_event_per_line() {
    let env = Env::with_repos(&["frontend", "backend"]);
    env.octok(&["repo", "set", "frontend", "--run", "echo hello; exit 3"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();

    let out = env
        .octok(&["up", "--branch", "feat/login", "--json"])
        .output()
        .unwrap();

    let mut events: Vec<serde_json::Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stderr, b"");
    let logs = events[0].as_object_mut().unwrap().remove("logs").unwrap();
    let logs = Path::new(logs.as_str().unwrap());
    let workspace_logs = env.dir.path().join("logs/deeptree/feat-login");
    assert_eq!(logs.parent(), Some(workspace_logs.as_path()));
    assert_eq!(
        events,
        [
            serde_json::json!({
                "schema": 1,
                "event": "started",
                "project": "deeptree",
                "workspace": "feat-login",
                "repos": ["frontend"],
                "ports": {},
            }),
            serde_json::json!({
                "schema": 1,
                "event": "output",
                "repo": "frontend",
                "line": "$ echo hello; exit 3",
            }),
            serde_json::json!({
                "schema": 1,
                "event": "output",
                "repo": "frontend",
                "line": "hello",
            }),
            serde_json::json!({
                "schema": 1,
                "event": "exited",
                "repo": "frontend",
                "code": 3,
                "signal": null,
                "outcome": "failed",
            }),
        ]
    );
}

#[test]
fn up_json_reports_a_repo_stopped_on_ctrl_c_with_the_exit_code_of_its_signal() {
    let sleeping = Sleeping::here();
    let mut up = Up::start_with(&sleeping.env, &["up", "--branch", "feat/login", "--json"]);
    up.wait_for_line(r#"{"schema":1,"event":"output","repo":"frontend","line":"ready"}"#);

    up.signal("-INT");
    let mut rest = String::new();
    std::io::Read::read_to_string(&mut up.stdout, &mut rest).unwrap();
    let (code, _stderr) = up.finish();

    assert_eq!(code, Some(130));
    let exited: serde_json::Value = serde_json::from_str(rest.lines().last().unwrap()).unwrap();
    assert_eq!(
        exited,
        serde_json::json!({
            "schema": 1,
            "event": "exited",
            "repo": "frontend",
            // 128 + SIGTERM, as a shell reports a command that a signal ended.
            "code": 143,
            "signal": null,
            "outcome": "stopped",
        })
    );
    sleeping.assert_stopped();
}

#[test]
fn up_json_fails_with_a_document_when_nothing_can_start() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["branch", "feat/login"]).assert().success();

    let (code, failure) = env.document(&["up", "--branch", "feat/login", "--json"]);

    assert_eq!(code, Some(3));
    assert_eq!(failure["error"]["code"], "nothing_to_run");
    assert_eq!(failure["error"]["workspace"], "feat-login");
}

#[test]
fn status_json_says_why_a_checkout_cannot_be_read_as_an_error_document() {
    let env = Env::with_repos(&["frontend", "backend"]);
    env.octok(&["branch", "feat/login"]).assert().success();
    fs::remove_dir_all(env.dir.path().join("cache/deeptree/backend.git/worktrees")).unwrap();

    let (code, status) = env.document(&["status", "--json"]);

    assert_eq!(code, Some(0));
    let checkouts = &status["workspaces"][0]["checkouts"];
    assert_eq!(checkouts[0]["error"], serde_json::Value::Null);
    assert_eq!(checkouts[1]["commit"], serde_json::Value::Null);
    assert_eq!(checkouts[1]["error"]["code"], "command_failed");
    let message = checkouts[1]["error"]["message"].as_str().unwrap();
    assert!(message.contains("fatal: "), "{message}");
}

#[test]
fn a_reader_that_goes_away_ends_octok_quietly() {
    let env = Env::with_repos(&["frontend"]);
    let run = "echo ready; sleep 1; echo more; echo more; sleep 300";
    env.octok(&["repo", "set", "frontend", "--run", run])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    let mut up = Up::start_with(&env, &["up", "--branch", "feat/login", "--json"]);
    up.wait_for_line(r#"{"schema":1,"event":"output","repo":"frontend","line":"ready"}"#);

    drop(up.stdout);
    let output = up.octok.wait_with_output().unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&output.status),
        Some(13),
        "ended by SIGPIPE, as any command whose reader went away: {stderr}"
    );
}

/// A port nothing listens on now.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The workspace `feat-login` with the repos `api` and `web`, where `api` listens on
/// `{{ports.api}}` and `web` reads it, and `api` may take `allowed`.
fn with_a_port(allowed: &str, api_run: &str) -> Env {
    let env = Env::with_repos(&["api", "web"]);
    let port = format!("api={allowed}");
    env.octok(&["project", "set", "--port", &port])
        .assert()
        .success();
    env.octok(&[
        "repo",
        "set",
        "api",
        "--run",
        api_run,
        "--env",
        "PORT={{ports.api}}",
    ])
    .assert()
    .success();
    env.octok(&[
        "repo",
        "set",
        "web",
        "--run",
        "echo \"url $API_URL\"",
        "--env",
        "API_URL=http://127.0.0.1:{{ ports.api }}",
    ])
    .assert()
    .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    env
}

#[test]
fn up_gives_the_same_port_to_every_repo_that_reads_it() {
    let port = free_port();
    let env = with_a_port(&port.to_string(), "echo \"port $PORT\"");
    let output = env
        .octok(&["up", "--branch", "feat/login"])
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains(&format!("ports: api={port}\n")), "{stderr}");
    assert!(stdout.contains(&format!("api | port {port}\n")), "{stdout}");
    assert!(
        stdout.contains(&format!("web | url http://127.0.0.1:{port}\n")),
        "{stdout}"
    );

    let output = env
        .octok(&["up", "--branch", "feat/login", "--json"])
        .output()
        .unwrap();
    let started: serde_json::Value = serde_json::from_str(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(started["ports"], serde_json::json!({"api": port}));
}

#[test]
fn up_skips_a_port_in_use() {
    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy_port = busy.local_addr().unwrap().port();
    let port = free_port();
    let env = with_a_port(&format!("{busy_port},{port}"), "echo \"port $PORT\"");
    let stdout = env.stdout(&["up", "api", "--branch", "feat/login"]);
    assert!(stdout.contains(&format!("port {port}\n")), "{stdout}");
}

#[test]
fn up_fails_when_no_allowed_port_is_free() {
    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy_port = busy.local_addr().unwrap().port();
    let env = with_a_port(&busy_port.to_string(), "echo \"port $PORT\"");
    let (code, document) = env.document(&["up", "--branch", "feat/login", "--json"]);
    assert_eq!(code, Some(5));
    assert_eq!(document["error"]["code"], "no_free_port");
    assert_eq!(document["error"]["name"], "api");
}

#[test]
fn ups_at_once_get_different_ports_and_keep_them() {
    let (first, second) = (free_port(), free_port());
    let env = with_a_port(
        &format!("{first},{second}"),
        "echo \"port $PORT\"; exec sleep 60",
    );
    env.octok(&["branch", "feat/cart"]).assert().success();

    let mut login = Up::start_with(&env, &["up", "api", "--branch", "feat/login"]);
    login.wait_for_line(&format!("api | port {first}"));
    let mut cart = Up::start_with(&env, &["up", "api", "--branch", "feat/cart"]);
    cart.wait_for_line(&format!("api | port {second}"));
    login.signal("-INT");
    cart.signal("-INT");
    assert_eq!(login.finish().0, Some(130));
    assert_eq!(cart.finish().0, Some(130));

    let mut cart = Up::start_with(&env, &["up", "api", "--branch", "feat/cart"]);
    cart.wait_for_line(&format!("api | port {second}"));
    cart.signal("-INT");
    assert_eq!(cart.finish().0, Some(130));
}

#[test]
fn up_skips_a_port_in_use_on_the_machine_of_the_repo() {
    // The other machine of the tests is this one, reached through the fake `ssh`.
    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy_port = busy.local_addr().unwrap().port();
    let port = free_port();
    let env = Env::with_repos(&[]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    let allowed = format!("api={busy_port},{port}");
    env.octok(&["project", "set", "--port", &allowed])
        .assert()
        .success();
    env.octok(&[
        "repo",
        "set",
        "backend",
        "--run",
        "echo \"port $PORT\"",
        "--env",
        "PORT={{ports.api}}",
    ])
    .assert()
    .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    let stdout = env.stdout(&["up", "--branch", "feat/login"]);
    assert!(
        stdout.contains(&format!("backend | port {port}\n")),
        "{stdout}"
    );
    let ssh_log = fs::read_to_string(env.machine_file("ssh.log")).unwrap();
    assert!(
        ssh_log.contains("netstat") || ssh_log.contains("/proc/net/tcp"),
        "{ssh_log}"
    );
}

#[test]
fn status_services_lists_the_live_runs_of_every_project() {
    let port = free_port();
    let env = with_a_port(&port.to_string(), "echo \"port $PORT\"; exec sleep 60");
    env.octok(&["project", "init", "side", "--base", "main"])
        .assert()
        .success();
    env.octok(&["repo", "add", &env.remote("tool")])
        .assert()
        .success();
    env.octok(&["repo", "set", "tool", "--run", "echo ready; exec sleep 60"])
        .assert()
        .success();
    env.octok(&["branch", "feat/x"]).assert().success();
    let mut login = Up::start_with(
        &env,
        &["up", "api", "-p", "deeptree", "--branch", "feat/login"],
    );
    login.wait_for_line(&format!("api | port {port}"));
    let mut side = Up::start_with(&env, &["up", "--branch", "feat/x"]);
    side.wait_for_line("tool | ready");

    let text = env.stdout(&["status", "--services"]);
    assert!(
        text.contains(&format!(
            "[deeptree]  feat/login\n  api  local  running  localhost:{port}\n"
        )),
        "{text}"
    );
    assert!(text.contains("[side]  feat/x\n"), "{text}");
    assert!(text.contains("  tool  local  running\n"), "{text}");

    let services = env.json(&["status", "--services", "--json"]);
    let runs = services["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2, "{services}");
    assert_eq!(runs[0]["project"], "deeptree");
    assert_eq!(runs[0]["ports"], serde_json::json!({"api": port}));
    assert_eq!(runs[0]["state"], "running");
    assert_eq!(runs[1]["project"], "side");

    login.signal("-INT");
    side.signal("-INT");
    login.finish();
    side.finish();
    assert_eq!(
        env.json(&["status", "--services", "--json"])["runs"],
        serde_json::json!([])
    );
}

#[test]
fn status_services_names_the_ports_of_no_listed_repo() {
    let port = free_port();
    let env = with_a_port(&port.to_string(), "exec sleep 60");
    env.octok(&["repo", "set", "web", "--run", "echo ready; exec sleep 60"])
        .assert()
        .success();
    let mut up = Up::start_with(&env, &["up", "web", "--branch", "feat/login"]);
    up.wait_for_line("web | ready");

    assert_eq!(
        env.stdout(&["status", "--services"]),
        format!("[deeptree]  feat/login  ports: api={port}\n  web  local  running\n")
    );

    up.signal("-INT");
    up.finish();
}

#[test]
fn status_services_needs_no_project() {
    let env = Env::new();
    env.octok(&["status", "--services"])
        .assert()
        .success()
        .stdout("no `octok up` is running\n");
}

#[test]
fn up_of_another_repo_of_a_running_workspace_gets_its_ports() {
    let (first, second) = (free_port(), free_port());
    let env = with_a_port(
        &format!("{first},{second}"),
        "echo \"port $PORT\"; exec sleep 60",
    );
    let mut api = Up::start_with(&env, &["up", "api", "--branch", "feat/login"]);
    api.wait_for_line(&format!("api | port {first}"));

    let stdout = env.stdout(&["up", "web", "--branch", "feat/login"]);
    assert!(
        stdout.contains(&format!("url http://127.0.0.1:{first}\n")),
        "{stdout}"
    );
    api.signal("-INT");
    assert_eq!(api.finish().0, Some(130));
}

#[test]
fn statusline_shows_the_branch_the_session_opened_last() {
    let env = Env::with_a_pull_request();
    let elsewhere = env.machine_dir();
    assert_eq!(env.statusline("s1", &elsewhere), "");

    env.octok_in_session("s1", &["branch", "feat/cart", "--json"])
        .assert()
        .success();
    assert_eq!(
        env.statusline("s1", &elsewhere),
        "octok: \u{1b}[36mfeat/cart\u{1b}[0m\n"
    );
    assert_eq!(env.statusline("s2", &elsewhere), "");

    env.octok_in_session("s1", &["pr", "review", "--pr", "backend=12"])
        .assert()
        .success();
    assert_eq!(
        env.statusline("s1", &elsewhere),
        "octok: \u{1b}[36mpr-backend-12\u{1b}[0m\n"
    );

    env.octok_in_session("s1", &["checkout", "feat/cart"])
        .assert()
        .success();
    env.octok_in_session("s1", &["checkout", "feat/unknown"])
        .assert()
        .failure();
    assert_eq!(
        env.statusline("s1", &elsewhere),
        "octok: \u{1b}[36mfeat/cart\u{1b}[0m\n"
    );

    env.octok(&["rm", "feat/cart"]).assert().success();
    assert_eq!(env.statusline("s1", &elsewhere), "");
}

#[test]
fn statusline_falls_back_to_the_workspace_of_the_folder() {
    let env = Env::with_repos(&["frontend"]);
    env.octok(&["branch", "feat/login"]).assert().success();

    assert_eq!(
        env.statusline("s1", &env.workspace_dir("feat-login")),
        "octok: \u{1b}[36mfeat/login\u{1b}[0m\n"
    );
}

#[test]
fn statusline_shows_where_each_service_runs() {
    let env = Env::with_repos(&["web", "tool"]);
    env.octok(&["repo", "add", &env.remote("backend"), "--location", "vm"])
        .assert()
        .success();
    for (repo, port) in [("web", "PORT=3000"), ("backend", "PORT=9005")] {
        env.octok(&["repo", "set", repo, "--run", "echo ready; exec sleep 60"])
            .assert()
            .success();
        env.octok(&["repo", "set", repo, "--env", port])
            .assert()
            .success();
    }
    env.octok(&["repo", "set", "backend", "--alias", "api"])
        .assert()
        .success();
    env.octok(&["repo", "set", "tool", "--run", "echo ready; exec sleep 60"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    env.octok(&["branch", "feat/cart"]).assert().success();
    let login = env.workspace_dir("feat-login");
    let branch = "octok: \u{1b}[36mfeat/login\u{1b}[0m\n";

    let mut first = Up::start_with(&env, &["up", "web", "api", "-b", "feat/login"]);
    first.wait_for_lines(&["web | ready", "api | ready"]);
    let mut second = Up::start_with(&env, &["up", "tool", "-b", "feat/login"]);
    second.wait_for_line("tool | ready");

    let text = env.statusline("s1", &login);
    let mut services: Vec<&str> = text.strip_prefix(branch).unwrap().lines().collect();
    services.sort();
    assert_eq!(
        services,
        [
            "api: running at vm:9005",
            "tool: running",
            "web: running at localhost:3000"
        ]
    );
    assert_eq!(
        env.statusline("s1", &env.workspace_dir("feat-cart")),
        "octok: \u{1b}[36mfeat/cart\u{1b}[0m\n"
    );

    for up in [first, second] {
        up.signal("-INT");
        up.finish();
    }
    assert_eq!(env.statusline("s1", &login), branch);
}

#[test]
fn statusline_shows_a_service_that_failed_until_it_runs_again() {
    let env = Env::with_repos(&["api", "web"]);
    env.octok(&["repo", "set", "web", "--run", "echo ready; exec sleep 60"])
        .assert()
        .success();
    env.octok(&["repo", "set", "api", "--run", "exit 3"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    let login = env.workspace_dir("feat-login");

    let mut first = Up::start_with(&env, &["up", "-b", "feat/login"]);
    first.wait_for_line("web | ready");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut text = env.statusline("s1", &login);
    while !text.contains("\napi: failed (exit code 3)\n") {
        assert!(Instant::now() < deadline, "{text}");
        text = env.statusline("s1", &login);
    }
    assert!(text.contains("\nweb: running\n"), "{text}");

    env.octok(&["repo", "set", "api", "--run", "echo ready; exec sleep 60"])
        .assert()
        .success();
    let mut second = Up::start_with(&env, &["up", "api", "-b", "feat/login"]);
    second.wait_for_line("api | ready");
    let text = env.statusline("s1", &login);
    assert!(text.contains("\napi: running\n"), "{text}");
    assert_eq!(text.matches("api: ").count(), 1, "{text}");

    for up in [first, second] {
        up.signal("-INT");
        up.finish();
    }
}

#[test]
fn statusline_follows_the_workspace_the_session_started() {
    let env = Env::with_repos(&["api"]);
    env.octok(&["repo", "set", "api", "--run", "echo done"])
        .assert()
        .success();
    env.octok(&["branch", "feat/login"]).assert().success();
    env.octok(&["branch", "feat/cart"]).assert().success();
    let elsewhere = env.machine_dir();

    env.octok_in_session("s1", &["up", "--branch", "feat/login"])
        .assert()
        .success();
    assert_eq!(
        env.statusline("s1", &elsewhere),
        "octok: \u{1b}[36mfeat/login\u{1b}[0m\n"
    );

    env.octok_in_session("s1", &["up"])
        .current_dir(env.workspace_dir("feat-cart"))
        .assert()
        .success();
    assert_eq!(
        env.statusline("s1", &elsewhere),
        "octok: \u{1b}[36mfeat/cart\u{1b}[0m\n"
    );
}

#[test]
fn statusline_json_names_the_project_and_the_branch() {
    let env = Env::with_repos(&["frontend"]);
    env.octok_in_session("s1", &["branch", "feat/login"])
        .assert()
        .success();
    let document = |input: &str| -> serde_json::Value {
        let out = assert_cmd::Command::from_std(env.octok(&["statusline", "--json"]))
            .write_stdin(input)
            .assert()
            .success();
        serde_json::from_slice(&out.get_output().stdout).unwrap()
    };

    assert_eq!(
        document(r#"{"session_id":"s1"}"#),
        serde_json::json!({"schema": 1, "project": "deeptree", "branch": "feat/login", "runs": []})
    );
    assert_eq!(
        document("{}"),
        serde_json::json!({"schema": 1, "project": null, "branch": null, "runs": []})
    );
}

#[test]
fn statusline_refuses_input_that_is_not_json() {
    let env = Env::new();
    assert_cmd::Command::from_std(env.octok(&["statusline"]))
        .write_stdin("not json")
        .assert()
        .code(1)
        .stderr(predicate::str::starts_with("error: stdin: "));
}

#[test]
fn a_workspace_opens_even_when_its_session_cannot_be_saved() {
    let env = Env::with_repos(&["frontend"]);
    fs::write(env.dir.path().join("sessions"), "").unwrap();

    env.octok_in_session("s1", &["branch", "feat/login"])
        .assert()
        .success()
        .stderr(predicate::str::contains("warning: "));
}
