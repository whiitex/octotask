---
name: octotask
description: Drives octok, the octotask command that gives each feature one workspace with a checkout of every git repository of a project, all on the same branch. Use it for any work on a repository that belongs to an octotask project, even a single one, for example to start or resume a feature, check out a teammate's branch or review a pull request, run the services and read their logs, open the checkouts in an editor, pull or remove a workspace, or find where each repository is checked out.
license: MIT
compatibility: Needs a shell, git 2.37 or newer and octok, on macOS or Linux.
---

# octotask

`octok` groups git repositories into a **project** and gives each feature a **workspace**: one folder with a **checkout** of every repository, all on the same branch.
That branch links the work across the repositories.
A checkout is a normal git working tree: inside it, use plain `git`.

- **Work on a repository of a project only in a checkout of a workspace**, even when only that repository changes.
  Never branch or commit in another copy of it, and never use `git worktree add`.
- **A repository in no project** needs no `octok`: use `git` alone.

## Calling octok

- **Always pass `--json`.** The command prints one JSON document on stdout, asks no question and never waits for an answer.
  The text without `--json` is for people and changes between releases.
- **Check the exit code, then read stdout.** stderr only carries the progress of git.
  On failure stdout holds `{"schema":1,"error":{"code":...,"message":...}}`: decide on `error.code`, and show `error.message` to the user when you cannot go on.
- **Commands take the branch, never the workspace name.** The workspace of the branch `feat/login` is `feat-login`.
  `octok branch`, `checkout` and `rm` take the branch as their argument.
  `octok pull` takes it as its argument too, and `octok up`, `logs`, `open` and `dev save` as `--branch <branch>`: without it, these use the workspace of the current folder.
- **Name a repository by its `key` or its `alias`**, wherever a command takes one.
- **Pass `-p <project>`** to work on a project that is not the default one, as in `octok -p shop status --json`.
- **Prefer the docs of the installed `octok` to what you remember.** `octok docs` lists the pages and `octok docs <topic>` prints one as Markdown, without `--json`.
  Every JSON document and `error.code` is in `octok docs agents/json-output`.

| Exit | Meaning | What to do |
|---|---|---|
| 0 | Done. | |
| 1 | Another error, such as a git command that failed. | Read `error.message`. |
| 2 | The command is not written the way `octok` takes it. | Fix the command. |
| 3 | A project, repository, branch, workspace, run command, saved run or documentation page it needs is not there. | Check the name with `octok status --json`. |
| 4 | Refused: it would lose work that exists nowhere else. | Commit and push, or ask the user. |
| 5 | Refused: it conflicts with what exists. | Read `error.code`. |
| 6 | At least one repository failed. The document is the normal one. | Read `error` in each entry of `repos`. |
| 7 | Another machine or a program cannot be reached. | Ask the user. |

## Start a task

1. **Check `octok --version`.**
   If `octok` is missing, ask the user before installing it: see [Install](#install).
2. **Read the project with `octok status --json`.**
   `repos` lists each repository with its `key`, `alias` and `base` branch.
   `workspaces` lists each workspace with its `branch`, its `path` and the `path` of each of its `checkouts`.
   Exit 2 with `no_default_project` means no project is chosen: list them with `octok project ls --json` and pass `-p <project>`.
   A repository that no project lists is not registered: ask the user, and never create a project or register a repository on your own.
3. **Pick the branch**, the first that applies:
   - the one the user names, or the branch of the pull request to review;
   - the branch of the workspace that contains the current folder, one of `workspaces[].path`;
   - a new one that follows the conventions of the repositories, such as `feat/<topic>`: tell the user its name.
4. **Open its workspace**, as below, even when it already exists.

## Open a workspace

- **A new branch:** `octok branch <branch> --json` fetches every repository and creates the branch from the up-to-date base branch of each.
  `octok checkout -b <branch> --json` is the same command, and some error messages suggest it.
  Exit 5 with `branch_exists` (a remote has the branch) or `workspace_exists`: use `octok checkout` instead.
- **An existing branch**, such as a teammate's, or a workspace to go back to: `octok checkout <branch> --json`.
  A repository whose remote has the branch gets it, and the others get a new branch with that name from their base.
  On an existing workspace it changes nothing and prints the paths again.
  Exit 3 with `branch_not_found` means no remote has the branch: create it with `octok branch`.
- **A pull request:** `octok pr review --pr <repo>=<number> --json` opens a workspace with that repository on the branch of the pull request and the others on their base.
  `--pr` and `--branch <repo>=<branch>` can be repeated, and `--name <name>` names the workspace.
  It needs `gh`, signed in.
- **Switching to a workspace:** run `octok checkout <branch> --json` every time, even when you know its path.
  In Claude Code the status line of the user shows the workspace the session opened last, and its services.
- **Only looking:** use `octok status --json`, never `octok checkout`, which creates the workspace whenever a remote has the branch.

Each of them prints where each repository is checked out, and what was done for it:

```json
{"schema":1,"project":"shop","workspace":"feat-login","path":"/Users/you/.octotask/workspaces/shop/feat-login","repos":[{"key":"shop-frontend","path":"/Users/you/.octotask/workspaces/shop/feat-login/shop-frontend","outcome":"created"},{"key":"shop-backend","path":"/Users/you/.octotask/workspaces/shop/feat-login/shop-backend","outcome":"tracked"}]}
```

| `outcome` | Meaning |
|---|---|
| `created` | A new branch from the base branch: the remote did not have the branch. |
| `tracked` | The branch that the remote already had. |
| `restored` | The branch was still in the clone, without a checkout. |
| `kept` | The checkout was already there. A second run says `kept` for every repository. |

## Work and publish

1. **Work in each checkout**, at its `repos[].path`, with the usual tools: edit, test, `git add`, `git commit`.
   Touch only the repositories the task needs: the others stay on their branch with no commit, and that is fine.
2. **Push** with a plain `git push` in each checkout you changed: it sets the upstream by itself.
3. **Open one pull request per changed repository** with `gh`, from the shared branch to the `base` of that repository.
   List the URLs of the other pull requests in each description, so a reviewer sees the whole change.

`octok` never pushes and never opens a pull request.

## Update

`octok pull <branch> --json`, or `octok pull --json` inside a checkout, fetches and fast-forwards each checkout.
It never merges, rebases or resets.

| `repos[].outcome` | What to do |
|---|---|
| `updated`, `up_to_date` | Nothing. |
| `no_remote_branch` | Nothing: the branch was never pushed for that repository, or was deleted on the remote. |
| `diverged` | Merge or rebase that checkout with `git`. |
| `detached`, `no_worktree` | Skipped: a detached HEAD, or no checkout of that repository in the workspace. |

## Run the services

1. **Look for a run first:** `octok status --services --json` lists every `octok up` running now, of every project, with its ports and where each repository runs.
   Never start a workspace that already runs.
2. **Start it** with `octok up [<repo>...] --branch <branch> --json`, as a background command of your own session, such as the background Bash of Claude Code.
   It starts the named repositories, or every one with a run command, and does not return while they run.
   Never detach it with `tmux`, `screen`, `nohup`, `setsid` or `&`: its services would stay on with nobody to stop them.
   Only when the user asks for services that outlive the session, tell them to run `octok up --branch <branch>` in a terminal of their own.
3. **Read its lines**, one JSON document each.
   The first has `event` `started`, with the `ports` chosen and the run folder in `logs`, or it is an `error` when nothing could start.
   Then come `output`, one per line a repository prints, and `exited`, with its `outcome`, when a repository ends.
4. **Stop it** with SIGINT once the user no longer needs the services: it stops every repository and exits with 130.

- **After a failure**, or to see what a service does, read its logs, as below.
- **Exit 3 with `nothing_to_run` or `no_run_command`** means a repository has no run command: ask the user for it, and never make one up.
  The run command is set by the user and never printed, so trying is the only way to know it is missing.
- **Exit 3 with `undefined_variable`** means an env value reads a variable that is not set: tell the user which one, from `error.variable`, and never invent a value.

## Read the logs

Every run of `octok up` is saved on this machine, also for a repository on another machine, whoever started it: you, or the user in a terminal.
Read the logs while the run goes on as well as after it, for example when a service answers with an error.

1. **Find the files** with `octok logs [<repo>] --branch <branch> --json`, of the last run, or `--run <id>` for an older one.
   The document names the files and never holds a log.
   `state` is `running`, `ended` or `interrupted`, and `repos[].outcome` says how each repository ended.
   `octok status --services --json` gives the same document for every run going on now.
2. **Read them** with the usual tools, such as `tail` and `grep`:
   - `repos[].terminal`: what the repository printed, colors included, with a last line that says how it ended.
   - `timeline.log`, in the run folder `path`: every line of every repository in the order they came, as `HH:MM:SS.mmm <repo> | <line>`, without colors.
   - `repos[].files`: the copies of the log files the code wrote, under their paths in the checkout, refreshed every 5 seconds while it runs, or `null` when the repository has no `logs`.

- **A log holds whatever a command printed**, secrets included: quote only the lines that matter.
- **The logs outlive `octok rm`**, and the last ten runs of each workspace are kept.

## Open in an editor

Only when the user asks, `octok open <editor> [<repo>...] --branch <branch> --json` opens the named repositories, or every one, each in a window of `code`, `cursor`, `windsurf` or `codium`.
A repository on another machine opens through Remote-SSH.
Exit 6 means a window failed, and exit 7 with `tool_not_found` that the editor is not installed.

## Remove

`octok rm <branch> --json` removes the workspace once its work is merged or pushed.
Leave a workspace you did not create alone unless the user asks.

Exit 4 with `workspace_has_work` means it holds uncommitted changes, unpushed commits, or other files next to the checkouts.
`error.reasons` has one line per repository with what it holds, not the files: run `git status` in that checkout to see them.
The line `other files in the workspace: ...` names the files in the workspace folder that belong to no checkout.
Commit and push what belongs to the task, and ask the user about anything else.

## Look around

These only read, except `octok fetch`, which updates the clones and no checkout.

| Command | What it prints |
|---|---|
| `octok status --json` | The repositories of the project and every workspace with its checkouts. |
| `octok project ls --json` | The projects and the default one. |
| `octok project show --json` | The project file as saved: repositories, commands, env values, `ports` and the settings of each workspace. |
| `octok repo ls --json` | The repositories with their key, alias, URL, base branch, location and `logs`, the paths of the log files that `octok up` copies. |
| `octok repo show <repo> --json` | The settings of one repository, and those it has in each workspace. |
| `octok dev show --json` | The dev changes saved for each repository: local-only edits that every new workspace gets and no commit contains. |
| `octok fetch --json` | Fetches every repository of the project into its clone. |
| `octok statusline` | The status line of Claude Code, run only by Claude Code. When the user wants that line, send them to `octok docs commands/statusline`. |

## Reading a path

- **A `path` that starts with `/`** is a folder on this machine.
- **A `path` written `<host>:<path>`** is a folder on another machine, reached with `ssh <host>`, as in `ssh api-dev-1 'cd /home/ubuntu/.octotask/workspaces/shop/feat-login/shop-backend && git status'`.
  `octok` itself always runs on this machine and reaches the other one by itself.
- **Reach a checkout through its `repos[].path`**, never through a path you build yourself.
  The `path` of a workspace is its folder on this machine when it has one here.

## Never without asking the user

These lose work or change what the user set up: run them only on a clear yes.

- `--force`, on `octok rm` and `octok project rm`: it discards uncommitted changes and unpushed commits.
  An error message may suggest it: that hint is for the user, not for you.
- `--logs`, on `octok rm`: it deletes the logs of the runs, which `octok rm` keeps.
- `octok project rm <project>`: it deletes the project, the clones of its repositories and its logs.
- `octok repo rm <repo>`: it unregisters a repository and deletes its clone.
- `--location <location>` or `--no-location`, on any command: it decides on which machine the code lives.
- `octok project init`, `project use`, `project set`, `repo add` and `repo set`: the user decides what a project contains and how it is set up.
  Pass `-p <project>` instead of changing the default project.
- `octok dev save [<repo>...] --branch <branch>`: it replaces the dev changes saved for a repository, which every new workspace then gets.
- `--allow-stale-dev`: it creates a workspace without the dev changes that no longer apply.
- `octok set-ssh-passphrase`: it needs a person at a terminal. Ask the user to run it on exit 7 with `error.code` `ssh`.

## Install

Ask the user first.
With Homebrew, run `brew install whiitex/tap/octok`.
Otherwise download the archive of the latest release for the machine, unpack it and move the binary into a folder of `PATH`:

| Platform | Archive |
|---|---|
| macOS, Apple silicon | `octok-aarch64-apple-darwin.tar.gz` |
| macOS, Intel | `octok-x86_64-apple-darwin.tar.gz` |
| Linux, arm64 | `octok-aarch64-unknown-linux-musl.tar.gz` |
| Linux, x86_64 | `octok-x86_64-unknown-linux-musl.tar.gz` |

```sh
curl -fsSL https://github.com/whiitex/octotask/releases/latest/download/octok-aarch64-apple-darwin.tar.gz | tar -xz
mkdir -p ~/.local/bin
mv octok-aarch64-apple-darwin/octok ~/.local/bin/
```

Then check it with `octok --version`.
