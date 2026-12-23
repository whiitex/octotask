# Command reference

Every command of `octok` with its arguments and options, as its `--help` describes them.

The options of every command are listed once, under [`octok`](#octok).

## `octok`

octotask: multi-repo workspaces: one command for branches, PRs and services across repos

```text
Usage: octok [OPTIONS] <COMMAND>
```

Options of every command:

- `-p, --project <PROJECT>`: Project to act on (defaults to the one set with `octok project use`)
- `--json`: Print one JSON document on stdout instead of text, and never ask a question
- `-h, --help`: Print help

Options:

- `-V, --version`: Print version

Commands:

- [`octok project`](#octok-project): Manage projects (groups of repos)
- [`octok repo`](#octok-repo): Manage the repos registered in a project
- [`octok fetch`](#octok-fetch): Fetch every repo of the project, cloning the ones not cached yet
- [`octok branch`](#octok-branch): Create a workspace: one worktree per repo, on a new branch from the up-to-date base
- [`octok rm`](#octok-rm): Delete a workspace: its worktrees, its folder and the local branches
- [`octok checkout`](#octok-checkout): Print the path of the workspace of a branch, creating it when the branch is on a remote
- [`octok pull`](#octok-pull): Fetch, then fast-forward each worktree of a workspace to its remote branch
- [`octok up`](#octok-up): Start the repos of a workspace, each with its `run` command, until Ctrl-C
- [`octok logs`](#octok-logs): Show the last run of a workspace: how each repo ended and where its output is
- [`octok open`](#octok-open): Open each repo of a workspace in a window of an editor, on the machine where it lives
- [`octok dev`](#octok-dev): Manage the dev changes: what every new workspace gets and no commit contains
- [`octok pr`](#octok-pr): Work with pull requests
- [`octok status`](#octok-status): Show the project, its repos and the checkouts of every workspace
- [`octok statusline`](#octok-statusline): Print the workspace of a Claude Code session, as a command for its status line
- [`octok set-ssh-passphrase`](#octok-set-ssh-passphrase): Type the passphrase of an ssh key once: `ssh-add` asks for it and keeps it
- [`octok docs`](#octok-docs): Print the documentation of this version of octok: the list of its pages, or one page

## `octok project`

Manage projects (groups of repos)

```text
Usage: octok project [OPTIONS] <COMMAND>
```

Commands:

- [`octok project init`](#octok-project-init): Create a new project and make it the default
- [`octok project ls`](#octok-project-ls): List projects
- [`octok project show`](#octok-project-show): Print the settings of the project, as saved: commands and env values included
- [`octok project use`](#octok-project-use): Set the default project
- [`octok project set`](#octok-project-set): Change the settings of the project
- [`octok project rm`](#octok-project-rm): Delete a project, its list of repos and their clones

## `octok project init`

Create a new project and make it the default

```text
Usage: octok project init [OPTIONS] <NAME>
```

Arguments:

- `<NAME>`: Name of the new project

Options:

- `--base <BASE>`: Default base branch for the project's repos [default: staging]
- `--location <LOCATION>`: Machine where the project's repos live: `local` (the default), `<host>` or `<host>:<path>`

## `octok project ls`

List projects

```text
Usage: octok project ls [OPTIONS]
```

## `octok project show`

Print the settings of the project, as saved: commands and env values included

```text
Usage: octok project show [OPTIONS]
```

## `octok project use`

Set the default project

```text
Usage: octok project use [OPTIONS] <NAME>
```

Arguments:

- `<NAME>`: Project to make the default

## `octok project set`

Change the settings of the project

```text
Usage: octok project set [OPTIONS] <--base <BASE>|--location <LOCATION>|--no-location|--port <NAME[=PORTS]>|--no-port <NAME>>
```

Options:

- `--base <BASE>`: Default base branch for the project's repos
- `--location <LOCATION>`: Machine where the project's repos live: `local`, `<host>` or `<host>:<path>`
- `--no-location`: Go back to this machine
- `--port <NAME[=PORTS]>`: Port that `octok up` chooses, read as `{{ports.<name>}}`, with the ports it may take, e.g. `backend=9005,9100-9110`, or `<name>` alone for any port: can be repeated
- `--no-port <NAME>`: Remove a port: can be repeated

## `octok project rm`

Delete a project, its list of repos and their clones

```text
Usage: octok project rm [OPTIONS] <NAME>
```

Arguments:

- `<NAME>`: Project to delete

Options:

- `--force`: Also delete its workspaces, with their uncommitted changes and unpushed commits

## `octok repo`

Manage the repos registered in a project

```text
Usage: octok repo [OPTIONS] <COMMAND>
```

Commands:

- [`octok repo add`](#octok-repo-add): Register a git repo in the project and clone it
- [`octok repo ls`](#octok-repo-ls): List the project's repos
- [`octok repo show`](#octok-repo-show): Print the settings of a repo, and those it has in each workspace: commands and env values included
- [`octok repo set`](#octok-repo-set): Change the alias, the base branch, the url, the location, the commands, the env values or the log paths of a repo
- [`octok repo rm`](#octok-repo-rm): Unregister a repo, given by key or alias, and delete its clone

## `octok repo add`

Register a git repo in the project and clone it

```text
Usage: octok repo add [OPTIONS] <URL>
```

Arguments:

- `<URL>`: Git url of the repo, as `git clone` takes it

Options:

- `--name <NAME>`: Key for the repo, also its folder name (defaults to the url's last path segment)
- `--alias <ALIAS>`: Short name accepted wherever the key is, e.g. `frontend`
- `--base <BASE>`: Base branch for this repo, overriding the project's
- `--location <LOCATION>`: Machine where this repo lives, overriding the project's: `local`, `<host>` or `<host>:<path>`

## `octok repo ls`

List the project's repos

```text
Usage: octok repo ls [OPTIONS]
```

## `octok repo show`

Print the settings of a repo, and those it has in each workspace: commands and env values included

```text
Usage: octok repo show [OPTIONS] <REPO>
```

Arguments:

- `<REPO>`: Key or alias of the repo

## `octok repo set`

Change the alias, the base branch, the url, the location, the commands, the env values or the log paths of a repo

```text
Usage: octok repo set [OPTIONS] <--alias <ALIAS>|--no-alias|--base <BASE>|--no-base|--url <URL>|--location <LOCATION>|--no-location|--setup <SETUP>|--no-setup|--setup-inputs <PATHS>|--no-setup-inputs|--setup-check <COMMAND>|--no-setup-check|--build <BUILD>|--no-build|--build-inputs <PATHS>|--no-build-inputs|--build-check <COMMAND>|--no-build-check|--run <RUN>|--no-run|--env <NAME=VALUE>|--no-env <NAME>|--log <PATH>|--no-log <PATH>|--branch <BRANCH>> <REPO>
```

Arguments:

- `<REPO>`: Key or alias of the repo

Options:

- `--alias <ALIAS>`: Short name accepted wherever the key is, e.g. `frontend`
- `--no-alias`: Remove the alias
- `--base <BASE>`: Base branch for this repo, overriding the project's
- `--no-base`: Go back to the project's base branch
- `--url <URL>`: New git url: the clone is fetched from it
- `--location <LOCATION>`: Machine where this repo lives, overriding the project's: `local`, `<host>` or `<host>:<path>`
- `--no-location`: Go back to the project's location
- `--setup <SETUP>`: Shell command that `octok up` runs in a checkout before its first run, e.g. `npm ci`
- `--no-setup`: Remove the setup command, its inputs and its check
- `--setup-inputs <PATHS>`: Paths whose content decides whether setup is due, comma separated, relative to the checkout: `.` is the whole checkout. Replaces the paths set before
- `--no-setup-inputs`: Remove the setup inputs
- `--setup-check <COMMAND>`: Command run when setup looks up to date: a non-zero exit makes it due
- `--no-setup-check`: Remove the setup check
- `--build <BUILD>`: Shell command that `octok up` runs after setup and before run, e.g. `npm run build`
- `--no-build`: Remove the build command, its inputs and its check
- `--build-inputs <PATHS>`: Paths whose content decides whether build is due, comma separated, relative to the checkout: `.` is the whole checkout. Replaces the paths set before
- `--no-build-inputs`: Remove the build inputs
- `--build-check <COMMAND>`: Command run when build looks up to date: a non-zero exit makes it due
- `--no-build-check`: Remove the build check
- `--run <RUN>`: Shell command that `octok up` runs in the checkout to start the repo
- `--no-run`: Remove the run command
- `--env <NAME=VALUE>`: Env value of the setup, build, check and run commands, e.g. `PORT=9008`: can be repeated. A value can read others, e.g. `{{repos.backend.env.PORT}}`
- `--no-env <NAME>`: Remove an env value: can be repeated
- `--log <PATH>`: File or folder the code of the repo writes its logs to, relative to the checkout: octok up copies what changes there. Can be repeated
- `--no-log <PATH>`: Stop copying a log path: can be repeated
- `--branch <BRANCH>`: Change the run command and the env values in the workspace of this branch only

## `octok repo rm`

Unregister a repo, given by key or alias, and delete its clone

```text
Usage: octok repo rm [OPTIONS] <KEY>
```

Arguments:

- `<KEY>`: Key or alias of the repo

## `octok fetch`

Fetch every repo of the project, cloning the ones not cached yet

```text
Usage: octok fetch [OPTIONS]
```

## `octok branch`

Create a workspace: one worktree per repo, on a new branch from the up-to-date base

On a workspace that already exists, adds the worktrees it lacks: this completes an interrupted creation and brings in the repos registered later.
Refuses a branch that is already on a remote: `octok checkout <branch>` is for that.

```text
Usage: octok branch [OPTIONS] <NAME>
```

Arguments:

- `<NAME>`: Name of the new branch

Options:

- `--location <LOCATION>`: Machine where the workspace lives, whatever the repos and the project say: `local`, `<host>` or `<host>:<path>`. Give `<repo>=<location>` for one repo alone; repeatable
- `--allow-stale-dev`: Create the workspace even if some dev changes no longer apply: the files they are for are left as they are in git

## `octok rm`

Delete a workspace: its worktrees, its folder and the local branches

```text
Usage: octok rm [OPTIONS] <BRANCH>
```

Arguments:

- `<BRANCH>`: Branch of the workspace

Options:

- `--force`: Also discard uncommitted changes and unpushed commits
- `--logs`: Also delete the logs of its runs, which stay otherwise

## `octok checkout`

Print the path of the workspace of a branch, creating it when the branch is on a remote

Use it as `cd "$(octok checkout feat/login)"`.
When the workspace is not there yet, a repo that has the branch on its remote gets it, and any other repo gets a new branch from its base.
On a workspace that lacks some worktrees, adds them.

```text
Usage: octok checkout [OPTIONS] <BRANCH>
```

Arguments:

- `<BRANCH>`: Branch of the workspace

Options:

- `-b`: Create a new branch, like `octok branch`
- `--location <LOCATION>`: Machine where the workspace lives, whatever the repos and the project say: `local`, `<host>` or `<host>:<path>`. Give `<repo>=<location>` for one repo alone; repeatable
- `--allow-stale-dev`: Create the workspace even if some dev changes no longer apply: the files they are for are left as they are in git

## `octok pull`

Fetch, then fast-forward each worktree of a workspace to its remote branch

```text
Usage: octok pull [OPTIONS] [BRANCH]
```

Arguments:

- `[BRANCH]`: Branch of the workspace (defaults to the workspace of the current directory)

## `octok up`

Start the repos of a workspace, each with its `run` command, until Ctrl-C

In WezTerm and Ghostty each repo is shown in a pane of its own.
Elsewhere every line a repo prints is shown with the name of the repo in front.
A repo without a `run` command is not started.
At a terminal, `r` stops them all and starts them again, and `s` shows where each one runs.

```text
Usage: octok up [OPTIONS] [REPOS]...
```

Arguments:

- `[REPOS]...`: Keys or aliases of the repos to start (defaults to every repo with a `run` command)

Options:

- `-b, --branch <BRANCH>`: Branch of the workspace (defaults to the workspace of the current directory)
- `--inline`: Show the output of every repo here, also in a terminal where octok opens a pane per repo
- `--setup`: Run the `setup` command of the repos even when it is up to date
- `--build`: Run the `build` command of the repos even when it is up to date

## `octok logs`

Show the last run of a workspace: how each repo ended and where its output is

```text
Usage: octok logs [OPTIONS] [REPO]
```

Arguments:

- `[REPO]`: Key or alias of the repo whose output to print

Options:

- `-b, --branch <BRANCH>`: Branch of the workspace (defaults to the workspace of the current directory)
- `--run <ID>`: Run to show, as its folder is named (defaults to the last one)

## `octok open`

Open each repo of a workspace in a window of an editor, on the machine where it lives

A repo on another machine is opened through the editor's Remote-SSH.

```text
Usage: octok open [OPTIONS] <EDITOR> [REPOS]...
```

Arguments:

- `<EDITOR>`: Editor to open the repos in
- `[REPOS]...`: Keys or aliases of the repos to open (defaults to every repo)

Options:

- `-b, --branch <BRANCH>`: Branch of the workspace (defaults to the workspace of the current directory)

## `octok dev`

Manage the dev changes: what every new workspace gets and no commit contains

```text
Usage: octok dev [OPTIONS] <COMMAND>
```

Commands:

- [`octok dev save`](#octok-dev-save): Save the dev changes of a workspace: what its checkouts have and git does not
- [`octok dev show`](#octok-dev-show): Show the dev changes saved for the repos

## `octok dev save`

Save the dev changes of a workspace: what its checkouts have and git does not

For each repo: every change that is not committed, and every file git does not track.
What was saved before for the repo is replaced.

```text
Usage: octok dev save [OPTIONS] [REPOS]...
```

Arguments:

- `[REPOS]...`: Keys or aliases of the repos (defaults to every repo of the workspace)

Options:

- `--file <PATH>`: A file that git ignores, to save all the same, e.g. `.env`: can be repeated
- `-b, --branch <BRANCH>`: Branch of the workspace (defaults to the workspace of the current directory)

## `octok dev show`

Show the dev changes saved for the repos

```text
Usage: octok dev show [OPTIONS] [REPOS]...
```

Arguments:

- `[REPOS]...`: Keys or aliases of the repos (defaults to every repo of the project)

## `octok pr`

Work with pull requests

```text
Usage: octok pr [OPTIONS] <COMMAND>
```

Commands:

- [`octok pr review`](#octok-pr-review): Create a workspace to try pull requests, with each repo on the branch you choose

## `octok pr review`

Create a workspace to try pull requests, with each repo on the branch you choose

A repo given with `--pr` gets the branch of that pull request, one given with `--branch` gets that branch, and any other repo gets a new branch from its base.
Without `--pr` and `--branch`, asks at a terminal what to take for each repo.
Prints the path of the workspace.

Pull requests are read with `gh`, which must be signed in.
One that comes from a fork is refused.
What the workspace reviews is remembered until `octok rm`.

```text
Usage: octok pr review [OPTIONS]
```

Options:

- `--pr <REPO=NUMBER>`: A pull request to review, as the key or alias of its repo and its number, e.g. `backend=12`: can be repeated
- `--branch <REPO=BRANCH>`: A branch to review, as the key or alias of its repo and its name, e.g. `agent=fix/prompt`: can be repeated
- `--name <NAME>`: Name of the workspace, and of the branch of the repos left on their base (defaults to `pr-<repo>-<number>` of the first pull request, else to the first branch, in the order of the repos of the project)
- `--location <LOCATION>`: Machine where the workspace lives, whatever the repos and the project say: `local`, `<host>` or `<host>:<path>`. Give `<repo>=<location>` for one repo alone; repeatable
- `--allow-stale-dev`: Create the workspace even if some dev changes no longer apply: the files they are for are left as they are in git

## `octok status`

Show the project, its repos and the checkouts of every workspace

```text
Usage: octok status [OPTIONS]
```

Options:

- `--services`: Show instead every `octok up` running now, of every project: its repos, where they run and its ports

## `octok statusline`

Print the workspace of a Claude Code session, as a command for its status line

Reads on stdin the JSON that Claude Code gives to a status line.
Prints the branch of the workspace the session opened or started last, else of the one that contains its folder, then a line per repo that `octok up` runs there, and nothing when there is no workspace.
Needs no project.

```text
Usage: octok statusline [OPTIONS]
```

## `octok set-ssh-passphrase`

Type the passphrase of an ssh key once: `ssh-add` asks for it and keeps it

```text
Usage: octok set-ssh-passphrase [OPTIONS] [HOST]
```

Arguments:

- `[HOST]`: Machine whose key to unlock (defaults to every other machine of the project)

## `octok docs`

Print the documentation of this version of octok: the list of its pages, or one page

Without a topic, lists every page with its topic, title and summary.
With a topic, prints that page as Markdown.
Needs no project.

```text
Usage: octok docs [OPTIONS] [TOPIC]
```

Arguments:

- `[TOPIC]`: Page to print, as `octok docs` lists it, e.g. `commands/project`
