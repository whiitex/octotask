# Logs

How `octok logs` shows how each repository ended in a run of `octok up`, and what it printed.

## How to use it

1. If the code of a repository writes its own log files, name their file or folder, relative to the checkout: `octok repo set <repo> --log logs`.
2. Start the workspace with [`octok up`](up.md): every run is saved, and its first line is `logs: <run folder>`.
3. Once it has ended, or while it runs, see how each repository ended with `octok logs`, from any folder inside the workspace, or with `octok logs --branch <branch>` from anywhere.
4. Print what one repository printed with `octok logs <repo>`, and find the copies of its log files in `repos/<repo key>/files` of the run folder.
5. Read an older run with `octok logs --run <id>`, where `<id>` is the name of its folder.

## Options

| Command | What it does |
|---|---|
| `octok repo set <repo> --log <path>` | Declares a log path: see [Repositories](repo.md). |
| `octok logs` | Prints one line per repository of the last run, with how it ended and its terminal log, then the run folder. |
| `octok logs <repo>` | Prints the terminal log of the repository, from the last run that started it, with its colors only at a terminal. |
| `... -b <branch>` | Reads the workspace of that branch, from anywhere. |
| `... --run <id>` | Reads the run `<id>` instead of the last one. |
| `... --json` | Prints the run as one document: see [JSON output](../agents/json-output.md#octok-logs). |

## Rules

- **Run folder:** each `octok up` writes `~/.octotask/logs/<project>/<workspace>/<run>/`, or the same under `OCTOTASK_HOME`.
  It is on the machine that runs `octok up`, also for a repository on [another machine](locations.md).
- **Files:** `run.json` is the summary of the run, and `run.lock` is held while it runs.
  `repos/<repo key>/terminal.log` is what the repository printed, as it is, colors included, with the `$ <command>` lines and a last line that says how it ended.
  A pane of [`octok up`](up.md#rules) shows this file.
  `timeline.log` has every line of every repository in the order they came, as `HH:MM:SS.mmm <repo> | <line>`, without colors.
  `repos/<repo key>/files/` holds the copies of the log files of the repository.
- **Log files:** for each `--log` path of a repository, `octok up` copies the files changed there since the run started to `repos/<repo key>/files/`, under the same path as in the checkout.
  It copies every 5 seconds while the commands of the repository run, and one last time after they end, before `octok up` returns.
- **Paths:** a log path that does not exist is skipped, and a file deleted in the checkout stays in the copy.
  A log path that is a symbolic link is followed, and its files are copied into a real folder.
- **Copy needs:** `rsync` on this machine, `find` on the machine of the repository, and `rsync` there too when it is another machine.
  Without `rsync` here, `octok up` starts nothing when a repository to start has log paths, and fails with ``` `rsync` not found``` and exit code 7.
  Without `find` on the machine of such a repository, `octok up` starts nothing and fails with ``` `sh (mark logs)` failed``` and exit code 1.
- **Copy errors:** a copy that fails prints ``warning: cannot copy the logs of `<repo key>`: <error>`` once per repository.
  The commands go on, the next copy tries again, and the exit code does not change.
- **Run id:** the local date and time of the start, `YYYYMMDD-HHMMSS`, with `-2`, `-3` and so on for runs started in the same second.
  `latest` is a link to the last run started.
- **Ten runs** of a workspace are kept: each `octok up` deletes the older ones, but never a run still going.
  Two `octok up` at once on one workspace each write their own run.
- **How it ended:** `succeeded`, `failed (exit code <N>)`, `failed (signal <N>)`, `stopped` after a stop such as `Ctrl-C`, or `killed` when still running 10 seconds after the stop.
  `running` is a repository of a run still going, and `interrupted` one that had not ended when `octok up` itself was killed.
- **One repository:** `octok logs <repo>` reads the last run that started that repository, even if a later run did not.
  With `--run <id>`, that run must have started it.
- **Never saved:** env values, and the text of the commands (`setup`, `build`, the checks and `run`) outside the `$` lines of `terminal.log` and `timeline.log`.
  `run.json` and the document of `octok logs` hold neither, except the port in the env value `PORT`, and never a log.
- **Secrets:** a log, or a copied log file, holds whatever a command printed or wrote, secrets included.
  It stays on this machine, outside the checkouts.
- **After `octok rm`:** the logs of a workspace stay, and `octok logs -b <branch>` still reads them.
  A new workspace of the same branch goes on in the same folder.
  [`octok rm --logs <branch>`](workspaces.md) deletes them, with the workspace or after it, and [`octok project rm`](project.md) deletes those of the whole project.
- **Write errors:** when the run folder cannot be created, nothing starts.
  When a later write fails, `octok up` prints `warning: <path>: <reason>` once and the commands go on.
  Every later write is still tried, so only what failed is missing.
  A run whose end could not be written shows as `interrupted`.

| Exit code | When |
|---|---|
| 0 | The run was shown. |
| 2 | Not inside a workspace and no `--branch`. |
| 3 | Unknown repository or workspace, no run of the workspace, no run with that id, or no run that started the repository. |

## Example: read the last run

The backend fails:

```console
$ octok project init shop
created project `shop` (base: staging) at /Users/you/.octotask/projects/shop.yaml
`shop` is now the default project
$ octok repo add git@github.com:acme/shop-frontend.git --alias frontend
added `shop-frontend (frontend)` to shop: git@github.com:acme/shop-frontend.git
$ octok repo add git@github.com:acme/shop-backend.git --alias backend
added `shop-backend (backend)` to shop: git@github.com:acme/shop-backend.git
$ octok repo set frontend --run 'echo built'
updated `shop-frontend (frontend)` in shop
$ octok repo set backend --run 'echo listening; exit 2'
updated `shop-backend (backend)` in shop
$ cd "$(octok branch feat/cart)"
created workspace `feat/cart` in shop
$ octok up backend
logs: /Users/you/.octotask/logs/shop/feat-cart/[..]
backend | $ echo listening; exit 2
backend | listening
backend | ended (exit status: 2)
$ octok logs
backend  failed (exit code 2)  /Users/you/.octotask/logs/shop/feat-cart/[..]/repos/shop-backend/terminal.log
/Users/you/.octotask/logs/shop/feat-cart/[..]
```

`octok logs backend` prints the terminal log of the backend, the `$` line first, indented here with `sed`:

```console
$ octok logs backend | sed 's/^/  /'
  $ echo listening; exit 2
  listening
  ended (exit status: 2)
```

## Example: a repository of an older run

The last run starts only the frontend, so `octok logs backend` reads the run before it:

```console
$ octok up frontend
logs: /Users/you/.octotask/logs/shop/feat-cart/[..]
frontend | $ echo built
frontend | built
frontend | ended (exit status: 0)
$ octok logs
frontend  succeeded  /Users/you/.octotask/logs/shop/feat-cart/[..]/repos/shop-frontend/terminal.log
/Users/you/.octotask/logs/shop/feat-cart/[..]
$ octok logs backend | tail -n 1
ended (exit status: 2)
```

## Example: the run folder

The last run of the workspace is behind `latest`:

```console
$ ls "$OCTOTASK_HOME/logs/shop/feat-cart"
[..]
[..]
latest
$ cd "$OCTOTASK_HOME/logs/shop/feat-cart/latest"
$ ls
repos
run.json
run.lock
timeline.log
$ ls repos
shop-frontend
$ cat timeline.log
[..] frontend | $ echo built
[..] frontend | built
[..] frontend | ended (exit status: 0)
$ cd "$OCTOTASK_HOME/workspaces/shop/feat-cart"
```

## Example: for an agent

With `--json`, the run is one document that names the files instead of holding them:

```console
$ octok up backend --json
{"schema":1,"event":"started","project":"shop","workspace":"feat-cart","repos":["shop-backend"],"ports":{},"logs":"/Users/you/.octotask/logs/shop/feat-cart/[..]"}
{"schema":1,"event":"output","repo":"shop-backend","line":"$ echo listening; exit 2"}
{"schema":1,"event":"output","repo":"shop-backend","line":"listening"}
{"schema":1,"event":"exited","repo":"shop-backend","code":2,"signal":null,"outcome":"failed"}
$ octok logs --json
{"schema":1,"run":"[..]","project":"shop","workspace":"feat-cart","branch":"feat/cart","started":"[..]","stopped":null,"ended":"[..]","repos":[{"key":"shop-backend","alias":"backend","location":"local","branch":"feat/cart","port":null,"head":"de0859773f10821a8ae2ee138dc2bd158b53fd46","logs":[],"ended":"[..]","outcome":"failed","code":2,"signal":null,"terminal":"/Users/you/.octotask/logs/shop/feat-cart/[..]/repos/shop-backend/terminal.log","files":null}],"state":"ended","path":"/Users/you/.octotask/logs/shop/feat-cart/[..]"}
```

## Example: copy the log files

The backend writes its own log to `logs/server.log`, and the run keeps a copy of it:

```console
$ octok repo set backend --run 'mkdir -p logs && echo listening > logs/server.log' --log logs
updated `shop-backend (backend)` in shop
$ octok up backend
logs: /Users/you/.octotask/logs/shop/feat-cart/[..]
backend | $ mkdir -p logs && echo listening > logs/server.log
backend | ended (exit status: 0)
$ find "$OCTOTASK_HOME/logs/shop/feat-cart/latest/repos/shop-backend/files"
/Users/you/.octotask/logs/shop/feat-cart/latest/repos/shop-backend/files
/Users/you/.octotask/logs/shop/feat-cart/latest/repos/shop-backend/files/logs
/Users/you/.octotask/logs/shop/feat-cart/latest/repos/shop-backend/files/logs/server.log
$ cat "$OCTOTASK_HOME/logs/shop/feat-cart/latest/repos/shop-backend/files/logs/server.log"
listening
```

## Example: what is refused

Each `error` here exits with 3, the last one with 2:

```console
$ octok logs --run nope
error: workspace `feat/cart` has no run `nope`
$ octok logs --branch feat/nope
error: no workspace for `feat/nope`: create it with `octok checkout <branch>`, or with `octok checkout -b <branch>` for a new branch
$ octok branch feat/new
created workspace `feat/new` in shop
/Users/you/.octotask/workspaces/shop/feat-new
$ octok logs --branch feat/new
error: workspace `feat/new` has no run: start one with `octok up`
$ octok up frontend --branch feat/new
logs: /Users/you/.octotask/logs/shop/feat-new/[..]
frontend | $ echo built
frontend | built
frontend | ended (exit status: 0)
$ octok logs backend --branch feat/new
error: workspace `feat/new` has no run of repo `shop-backend`: start one with `octok up`
$ cd /
$ octok logs
error: not inside a workspace: pass its branch, as in `octok logs --branch <branch>`
```

## Example: remove the logs

`octok rm` keeps the logs of the workspace, and `--logs` deletes them:

```console
$ octok rm feat/new
removed workspace `feat/new` from shop
$ ls "$OCTOTASK_HOME/logs/shop"
feat-cart
feat-new
$ octok rm --logs feat/new
removed workspace `feat/new` from shop
$ ls "$OCTOTASK_HOME/logs/shop"
feat-cart
```

## Related pages

- [Running](up.md), for `octok up`.
- [Workspaces](workspaces.md), for the workspace a command reads.
- [JSON output](../agents/json-output.md#octok-logs), for the document.
- [Troubleshooting](../troubleshooting.md#running).
