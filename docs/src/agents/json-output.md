# JSON output

What each command of `octok` prints with `--json`, how a failure looks, and what the exit codes mean.

Every command of `octok` accepts `--json`, before or after the command.

## Rules

- **One document:** one JSON document on one line of stdout, and nothing else on stdout.
  `octok up` prints one document per event, one per line.
- **`schema`:** every document carries `"schema": 1`.
  A new field, or a new `event` of `octok up`, can appear in any release; a field is removed or changes meaning only with a higher `schema`.
- **stderr is for people:** it carries git progress and warnings, so do not parse it.
- **No questions:** `octok` never asks, even at a terminal, and `ssh` runs with `BatchMode=yes`.
  A setting left out takes its default.
- **Failures are documents too:** an `error` document on stdout, and an exit code other than 0.
- **No secrets:** untracked files are only named, and no document about a repository holds its commands: `setup`, `build`, the checks and `run`.
  `octok up` shows them only in the lines it prints before running each one, which [its logs](../commands/logs.md) keep.
- **`--help`, `--version` and `octok help`** print text; `octok help` does not take `--json`.

## Names used in every document

| Name | Meaning |
|---|---|
| `project` | The name of the project. |
| `workspace` | The name of the folder of the workspace: its branch with every `/` turned into `-`. `feat/login` gives `feat-login`. |
| `repos` | A list with one entry per repository, in the order of the project. |
| `key` | The key of a repository, in an entry of `repos`. |
| `path` | A folder. On another machine it is written `<host>:<path>`, for example `api-dev-1:/home/ubuntu/.octotask/workspaces/shop/feat-login/backend`. |
| `location` | Where a repository lives: `local`, or `<host>:<path>` on another machine, with the folder that `octok` uses there. |

## Exit codes

The same with and without `--json`.

| Code | Meaning | What to do |
|---|---|---|
| 0 | Done. | |
| 1 | Another error: git or `gh` failed, a file cannot be read. | Read `error.message`. |
| 2 | The command is not written the way `octok` takes it: an unknown option, an invalid name, no project given. | Fix the command. |
| 3 | Something it names is not there: a project, repository, branch, workspace, run command, saved run or page of the documentation. | Check the name with `octok status --json`, or the page with `octok docs --json`. |
| 4 | Refused, because it would lose work that exists nowhere else. | Commit and push, or ask the user. Never add `--force` on your own. |
| 5 | Refused, because it conflicts with what exists: already there, in use, or no longer applies. | Read `error.code`. |
| 6 | At least one repository failed, in a command that goes through them one by one. The document is the normal one, with an `error` in each failed entry. | Read `repos`. |
| 7 | Another machine or a program cannot be reached: `ssh` failed, or `git`, `gh`, `ssh`, `sh`, `rsync` or another program `octok` runs is not installed. | Ask the user. |
| 130 | `octok up` was stopped with Ctrl-C or a signal. | |

- Exit 6 has no top-level `error`, even when every repository failed, whatever their errors are.
- `octok up` exits with 1 when a repository failed and with 130 when stopped: its last documents are then `exited` events, not an `error`.

## Failures

```json
{"schema":1,"error":{"code":"workspace_has_work","message":"workspace `feat/login` has work that would be lost:\n  backend: 1 unpushed commit on `feat/login`\nremove it anyway with `octok rm --force <branch>`","workspace":"feat-login","reasons":["backend: 1 unpushed commit on `feat/login`"]}}
```

- **`code`** never changes for a kind of error: decide on it, not on the message.
- **`message`** is text for a person, and can change in any release.
- **Other fields** say what the error is about, as listed below.
  `reasons` and `reviewed` hold text for people, one line per repository.
  `exit_code` is `null` for a command that a signal ended.

| `code` | Exit | Other fields |
|---|---|---|
| `usage` | 2 | |
| `invalid_name` | 2 | `kind`, `value`, `reason` |
| `invalid_location` | 2 | `value`, `reason` |
| `invalid_env` | 2 | `repo`, `name`, `reason` |
| `invalid_ports` | 2 | `name`, `reason` |
| `invalid_log_path` | 2 | `repo`, `path`, `reason` |
| `invalid_input_path` | 2 | `repo`, `path`, `reason` |
| `missing_command` | 2 | `repo`, `setting` such as `build_check`, `command` (`setup` or `build`) |
| `env_cycle` | 2 | `chain` |
| `invalid_url` | 2 | `url` |
| `no_repo_key` | 2 | `url` |
| `no_default_project` | 2 | |
| `nothing_to_review` | 2 | |
| `repo_chosen_twice` | 2 | `repo` |
| `location_given_twice` | 2 | `repo`, `null` for the whole workspace |
| `not_in_workspace` | 2 | `usage` |
| `needs_terminal` | 2 | `command` |
| `repo_not_found` | 3 | `repo` |
| `project_not_found` | 3 | `project` |
| `no_repos` | 3 | `project` |
| `base_not_found` | 3 | `repo`, `base` |
| `branch_not_found` | 3 | `branch` |
| `branch_not_on_remote` | 3 | `repo`, `branch` |
| `workspace_not_found` | 3 | `workspace` |
| `nothing_to_run` | 3 | `workspace` |
| `no_run_command` | 3 | `repo` |
| `nothing_to_force` | 3 | `workspace`, `step` (`setup` or `build`) |
| `no_worktree` | 3 | `repo`, `workspace` |
| `no_runs` | 3 | `workspace`, `repo` |
| `run_not_found` | 3 | `workspace`, `run`, `repo` |
| `undefined_variable` | 3 | `repo`, `name`, `variable` |
| `no_free_port` | 5 | `name`, `allowed`, `machines` |
| `dev_file_not_found` | 3 | `file` |
| `topic_not_found` | 3 | `topic` |
| `workspace_has_work` | 4 | `workspace`, `reasons` |
| `duplicate_repo` | 5 | `repo`, `url` |
| `duplicate_alias` | 5 | `alias`, `repo` |
| `project_exists` | 5 | `project` |
| `repo_in_use` | 5 | `repo`, `workspaces` |
| `branch_exists` | 5 | `branch`, `repos` |
| `branch_in_use` | 5 | `repo`, `branch`, `path` |
| `project_in_use` | 5 | `project`, `workspaces` |
| `workspace_of_another_branch` | 5 | `workspace`, `branch` |
| `reviews_other_branches` | 5 | `workspace`, `reviewed` |
| `workspace_exists` | 5 | `workspace`, `path` |
| `stale_dev_changes` | 5 | `repo`, `files` |
| `tool_not_found` | 7 | `tool` |
| `spawn` | 7 | `program`, `dir` |
| `ssh` | 7 | `host`, `stderr` |
| `unsupported_version` | 1 | `path`, `version`, `expected` |
| `name_mismatch` | 1 | `path`, `name`, `expected` |
| `parse` | 1 | `path` |
| `serialize` | 1 | `path` |
| `io` | 1 | `path` |
| `fork_pull_request` | 1 | `repo`, `number` |
| `no_home` | 1 | |
| `unexpected_output` | 1 | `command`, `output` |
| `command_failed` | 1 | `command`, `dir`, `exit_code`, `stderr` |

`set-ssh-passphrase` always fails with `needs_terminal` under `--json`: `ssh-add` asks for the passphrase at the terminal.

## Documents

### `octok status`

```json
{"schema":1,"project":"shop","repos":[{"key":"shop-backend","alias":"backend","url":"git@github.com:acme/shop-backend.git","base":"staging","location":"local","cached":true,"commit":{"sha":"ce09b94","subject":"Add the cart","date":"2026-11-19T18:01:05+01:00","age":"2 hours ago"}}],"workspaces":[{"name":"feat-login","branch":"feat/login","path":"/Users/you/.octotask/workspaces/shop/feat-login","checkouts":[{"repo":"shop-backend","path":"/Users/you/.octotask/workspaces/shop/feat-login/shop-backend","branch":"feat/login","on_remote":false,"commit":{"sha":"ce09b94","subject":"Add the cart","date":"2026-11-19T18:01:05+01:00","age":"2 hours ago"},"error":null}]}],"orphan_caches":[]}
```

| Field | Meaning |
|---|---|
| `repos[].cached` | Whether the repository is cloned. |
| `repos[].commit` | The tip of the base branch at the last fetch, or `null`. |
| `workspaces[].branch` | `null` when no checkout has a branch. |
| `checkouts[].repo` | The key of the repository. A repository without a checkout in the workspace has no entry. |
| `checkouts[].branch` | `null` on a detached HEAD. |
| `checkouts[].on_remote` | Whether the remote had the branch at the last fetch. |
| `checkouts[].commit` | `null` when the checkout cannot be read. |
| `checkouts[].error` | Then why, as an `error` of [Failures](#failures); `null` otherwise. |
| `orphan_caches` | The clones of repositories no longer in the project. |

### `octok branch`, `octok checkout`, `octok pr review`

```json
{"schema":1,"project":"shop","workspace":"feat-login","path":"/Users/you/.octotask/workspaces/shop/feat-login","repos":[{"key":"shop-frontend","path":"/Users/you/.octotask/workspaces/shop/feat-login/shop-frontend","outcome":"created"},{"key":"shop-backend","path":"api-dev-1:/home/ubuntu/.octotask/workspaces/shop/feat-login/shop-backend","outcome":"tracked"}]}
```

`path` is the folder of the workspace, on this machine when it has one here, and `repos[].path` is each checkout.

| `outcome` | Meaning |
|---|---|
| `created` | A new branch from the base branch. |
| `tracked` | The branch that the remote already had. |
| `restored` | The branch was still in the clone, without a checkout. |
| `kept` | The checkout was already there. |

### `octok rm`, `octok repo rm`, `octok project rm`

```json
{"schema":1,"project":"shop","removed":"feat-login"}
```

`removed` is the name of the workspace, the key of the repository or the name of the project.
`octok project rm` has no `project`, and adds `default`: the default project left, or `null`.

```json
{"schema":1,"removed":"shop","default":null}
```

### `octok fetch`, `octok pull`, `octok open`

```json
{"schema":1,"project":"shop","workspace":"feat-login","repos":[{"key":"shop-frontend","outcome":"updated"},{"key":"shop-backend","error":{"code":"ssh","message":"cannot run commands on `api-dev-1` over ssh","host":"api-dev-1","stderr":""}}]}
```

- `workspace` is there for `octok pull` and `octok open` only.
- Each entry of `repos` has an `outcome`, or an `error` as in [Failures](#failures) when it failed; then the command exits with 6.

| Command | `outcome` | Meaning |
|---|---|---|
| `fetch` | `cloned` | The repository was not cloned yet. |
| `fetch` | `fetched` | |
| `pull` | `updated` | The checkout was fast-forwarded. |
| `pull` | `up_to_date` | |
| `pull` | `no_remote_branch` | Skipped: the branch is not on the remote yet. |
| `pull` | `diverged` | Skipped: the branch and the remote one both have commits the other lacks. |
| `pull` | `detached` | Skipped: detached HEAD. |
| `pull` | `no_worktree` | Skipped: the repository has no checkout in this workspace. |
| `open` | `{"path":"<folder>"}` | The editor was started: `path` is the folder, written `<host>:<path>` on another machine. |

`octok open` opens nothing and prints a failure, with no `repos`, for: a missing workspace (`workspace_not_found`, 3), a chosen repository not registered (`repo_not_found`, 3) or without a checkout (`no_worktree`, 3), no workspace told from the current folder (`not_in_workspace`, 2), an editor not installed (`tool_not_found`, 7), a machine that does not answer over ssh (`ssh`, 7, before any window opens).

### `octok statusline`

```json
{"schema":1,"project":"shop","branch":"feat/login","runs":[]}
```

`runs` lists every `octok up` running now in that workspace, newest first, each one as the document of [`octok logs`](#octok-logs).
`project` and `branch` are `null` when the session has no workspace: see [Status line](../commands/statusline.md).

### `octok project init`, `octok project set`

```json
{"schema":1,"project":"shop","base":"staging","location":"local","ports":{"backend":"9005,9100-9110"},"file":"/Users/you/.octotask/projects/shop.yaml"}
```

- `file` holds the settings of the project.
- `ports` are the [ports](../commands/up.md#rules) `octok up` chooses, by name, `{}` when there are none.
- `octok project init` also makes the project the default one.
- `octok project set --base <branch>` warns on stderr when the remote of a repository lacks that branch.
- `octok project set --location <location>` and `octok project set --no-location` add `repos`: the repositories cloned again where the project now lives, as in [`octok fetch`](#octok-fetch-octok-pull-octok-open), and exit with 6 when one failed.

### `octok project use`

```json
{"schema":1,"default":"shop"}
```

### `octok project ls`

```json
{"schema":1,"default":"shop","projects":["blog","shop"]}
```

`default` is `null` when no project is the default one.

### `octok repo add`, `octok repo set`

```json
{"schema":1,"project":"shop","repo":{"key":"shop-backend","alias":"backend","url":"git@github.com:acme/shop-backend.git","base":"staging","location":"local","logs":["logs"]}}
```

- `alias` is `null` for a repository without one.
- `base` is the base branch in effect: the one of the repository, else the one of the project.
- `logs` lists the paths of the [log files](../commands/logs.md#rules) of the repository, `[]` when it has none.
- `octok repo set --branch <branch>` adds `workspace`, the workspace whose settings changed.
- The commands, their inputs and their checks are not in the document, so a change to them does not show.

### `octok project show`

```json
{"schema":1,"file":"/Users/you/.octotask/projects/shop.yaml","config":{"version":1,"name":"shop","base":"staging","ports":{"backend":"9005,9100-9110"},"repos":{"shop-backend":{"alias":"backend","url":"git@github.com:acme/shop-backend.git","run":"uv run main.py","env":{"PORT":"{{ ports.backend }}"}}}}}
```

`config` is the project file as it is saved, with the fields of [the project file](../reference/configuration.md#the-project-file): a field with no value is left out.

### `octok repo show`

```json
{"schema":1,"project":"shop","key":"shop-backend","config":{"alias":"backend","url":"git@github.com:acme/shop-backend.git","run":"uv run main.py","env":{"PORT":"9005"}},"workspaces":{"feat-cart":{"env":{"PORT":"9006"}}}}
```

`config` is the repository as the project file saves it, and `workspaces` its settings in each workspace that has any, left out when none has.

### `octok repo ls`

```json
{"schema":1,"project":"shop","repos":[{"key":"shop-backend","alias":"backend","url":"git@github.com:acme/shop-backend.git","base":"staging","location":"local","logs":["logs"]}]}
```

### `octok dev save`, `octok dev show`

```json
{"schema":1,"project":"shop","repos":[{"key":"shop-backend","alias":"backend","changed":["config/dev.py"],"new":[".env"],"diff":"diff --git a/config/dev.py b/config/dev.py\n..."}]}
```

`changed` lists the tracked files with dev changes, and `diff` holds their changes.
`new` lists the files that git does not track, whose content is never printed.

### `octok up`

One document per line, until every repository has ended.
`--json` never opens a pane: every line of a repository is an `output` document.

```json
{"schema":1,"event":"started","project":"shop","workspace":"feat-login","repos":["shop-frontend","shop-backend"],"ports":{"backend":9100},"logs":"/Users/you/.octotask/logs/shop/feat-login/20261129-153012"}
{"schema":1,"event":"output","repo":"shop-backend","line":"$ uv run main.py"}
{"schema":1,"event":"output","repo":"shop-backend","line":"Uvicorn running on http://0.0.0.0:9005"}
{"schema":1,"event":"exited","repo":"shop-backend","code":0,"signal":null,"outcome":"succeeded"}
```

| `event` | Meaning |
|---|---|
| `started` | The first line. `repos` are the keys of the repositories that were started, `logs` is the [run folder](../commands/logs.md), and `ports` the [ports](../commands/up.md#rules) chosen, by name. |
| `output` | One line that the repository printed, on stdout or stderr, without its colors. A `line` that starts with `$ ` is a command that `octok` runs. |
| `exited` | The commands of the repository ended. |
| `warning` | A write to the run folder, or a copy of the log files of a repository, failed: `message` says what. The commands go on. |

- **`code`** of `exited` is the exit code of the command; a command a signal ended has 128 plus the signal number, 143 after a stop.
- **`signal`** is `null`, except when the shell running the commands was killed itself: `code` is then `null`, and `signal` is 9 for commands still running 10 seconds after a stop.
- **`outcome`** of `exited` is `succeeded` (status 0), `failed` (another status), `stopped` (ended after a stop) or `killed` (still running 10 seconds after a stop).
- **A failed setup or build** ends its repository: `exited` has its code, and nothing after it starts.
  A skipped setup or build prints no line of its own, and a check that runs prints its `$` line like any command.
- **A failure before anything starts** prints one failure document instead.

### `octok status --services`

```json
{"schema":1,"runs":[{"run":"20261211-101500","project":"shop","workspace":"feat-cart","branch":"feat/cart","started":"2026-12-11T10:15:00+01:00","stopped":null,"ended":null,"ports":{"backend":9100},"repos":[{"key":"shop-backend","alias":"backend","location":"local","branch":"feat/cart","port":9100,"head":"ec75932c1d07a2b5f0e86d64a3c1f5e8b9d7a6f4","logs":[],"ended":null,"outcome":null,"code":null,"signal":null,"terminal":"/Users/you/.octotask/logs/shop/feat-cart/20261211-101500/repos/shop-backend/terminal.log","files":null}],"state":"running","path":"/Users/you/.octotask/logs/shop/feat-cart/20261211-101500"}]}
```

`runs` lists every `octok up` running now, of every project, each one as the document of [`octok logs`](#octok-logs); `[]` when none runs.

### `octok logs`

One document, the summary of the run: it names the logs and never holds them.

```json
{"schema":1,"run":"20261129-153012","project":"shop","workspace":"feat-login","branch":"feat/login","started":"2026-11-29T15:30:12+01:00","stopped":null,"ended":"2026-11-29T15:30:14+01:00","repos":[{"key":"shop-backend","alias":"backend","location":"local","branch":"feat/login","port":9005,"head":"ec75932c1d07a2b5f0e86d64a3c1f5e8b9d7a6f4","logs":["logs"],"ended":"2026-11-29T15:30:14+01:00","outcome":"failed","code":2,"signal":null,"terminal":"/Users/you/.octotask/logs/shop/feat-login/20261129-153012/repos/shop-backend/terminal.log","files":"/Users/you/.octotask/logs/shop/feat-login/20261129-153012/repos/shop-backend/files"}],"state":"ended","path":"/Users/you/.octotask/logs/shop/feat-login/20261129-153012"}
```

| Field | Meaning |
|---|---|
| `run` | The id of the run, the name of its folder. |
| `branch` | The branch of the workspace, `null` in a run of an older `octok`. |
| `started`, `ended` | When the run started and ended, with the local offset; `ended` is `null` until every repository has ended. |
| `stopped` | When a stop was asked, or `null`. |
| `state` | `running` while `octok up` runs, `ended`, or `interrupted` when `octok up` was killed before the end, or could not write the end. |
| `path` | The run folder. |
| `ports` | The [ports](../commands/up.md#rules) chosen for the run, by name; left out when it chose none. |
| `repos` | The repositories the run started; with `<repo>`, that one only. |
| `repos[].location` | Where the repository ran, as [`location`](#names-used-in-every-document). |
| `repos[].branch` | The branch at the start, `null` on a detached HEAD. |
| `repos[].port` | The env value `PORT` of the repository, `null` when it has none or it is not a port. |
| `repos[].head` | The full hash of `HEAD` of the checkout when the run started. |
| `repos[].ended`, `outcome`, `code`, `signal` | How the repository ended, as in `exited` of [`octok up`](#octok-up); all `null` until it ends. |
| `repos[].logs` | The paths of the [log files](../commands/logs.md#rules) of the repository when the run started. |
| `repos[].terminal` | The file of what the repository printed: the document never holds a log. |
| `repos[].files` | The folder of the copies of its log files, `null` when `logs` is empty. It exists once a file was copied. |

- **`workspace_not_found`** (3): the workspace has no run and does not exist.
- **`no_runs`** (3): the workspace has no run, or none that started `repo`, which is then not `null`.
- **`run_not_found`** (3): no run of the workspace has the id `run`, or that run did not start `repo`, which is then not `null`.

### `octok docs`

```json
{"schema":1,"topics":[{"topic":"agents/json-output","title":"JSON output","summary":"What each command of `octok` prints with `--json`, how a failure looks, and what the exit codes mean."},{"topic":"reference/commands","title":"Command reference","summary":"Every command of `octok` with its arguments and options, as its `--help` describes them."}]}
```

`topics` lists every page of the documentation of this version, in reading order (two shown here).
`topic` is what `octok docs <topic>` takes, `title` the title of the page and `summary` the sentence under it.

`octok docs <topic>` prints one page, with its Markdown in `markdown`:

```json
{"schema":1,"topic":"agents/json-output","title":"JSON output","summary":"What each command of `octok` prints with `--json`, how a failure looks, and what the exit codes mean.","markdown":"# JSON output\n\nWhat each command of `octok` prints with `--json`, how a failure looks, and what the exit codes mean.\n..."}
```

`octok docs` needs no project, and a topic that is not a page fails with `topic_not_found`.
