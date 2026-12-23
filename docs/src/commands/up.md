# Running

How `octok up` starts the repositories of a workspace together, shows their output in a pane per repository in WezTerm and Ghostty or in one stream elsewhere, starts them again with `r`, shows where each one runs with `s` and stops them all with `Ctrl-C`.

## How to use it

1. Give each repository a **run command**, and a **setup command** if a checkout needs one before its first run: `octok repo set <repo> --run 'npm run dev' --setup 'npm ci'`.
   A repository that builds gets a **build command**, with the paths it depends on and a check of its output, so that it runs only when they change: `--build 'npm run build' --build-inputs .,.env --build-check 'test -f .next/BUILD_ID'`.
2. Write the values the repositories share once as **env values**: `octok repo set backend --env PORT=9005`.
   Another repository reads them with a template: `--env 'API_URL=http://localhost:{{ repos.backend.env.PORT }}'`.
   For a port that two workspaces running at once would share, declare it once with [`octok project set --port backend=9005,9100-9110`](project.md) and read it as `{{ ports.backend }}`: `octok up` chooses a free one.
3. Give one workspace its own command or value with `--branch <branch>`, for example a different port.
4. Start the workspace with `octok up`, from any folder inside it, or with `octok up --branch <branch>` from anywhere.
   In WezTerm and Ghostty each repository opens in a pane of its own, on the right.
5. Press `r` to restart everything, for example after a change that needs a new build.
6. Press `s` to see where each repository runs, with its port.
7. Stop everything with `Ctrl-C`, on every machine.
   Run a setup or a build again, even when nothing changed, with `octok up --setup` or `octok up --build`.
8. See how each repository ended, and what it printed, with [`octok logs`](logs.md).

## Options

| Command | What it does |
|---|---|
| `octok repo set <repo> --run <command>` | Sets the run command. `--no-run` removes it. |
| `octok repo set <repo> --setup <command>` | Sets the setup command. `--no-setup` removes it, with its inputs and its check. |
| `octok repo set <repo> --build <command>` | Sets the build command, run after the setup and before the run command. `--no-build` removes it, with its inputs and its check. |
| `octok repo set <repo> --setup-inputs <path>,...` | Sets the paths whose content decides whether the setup is due, replacing the ones set before. `--no-setup-inputs` removes them. |
| `octok repo set <repo> --build-inputs <path>,...` | The same for the build. `--no-build-inputs` removes them. |
| `octok repo set <repo> --setup-check <command>` | Sets a command that runs when the setup looks up to date: a non-zero exit makes it due. `--no-setup-check` removes it. |
| `octok repo set <repo> --build-check <command>` | The same for the build. `--no-build-check` removes it. |
| `octok repo set <repo> --env <name>=<value>` | Sets an env value. `--no-env <name>` removes it. |
| `octok repo set <repo> --log <path>` | Declares a log path: see [Repositories](repo.md). |
| `... --branch <branch>` | Applies `--run`, `--no-run`, `--env` or `--no-env` to the workspace of that branch only, even before it exists. |
| `octok up [<repo>...] [-b <branch>]` | Starts the named repositories, or every one with a run command. |
| `octok up --inline` | Shows the output of every repository in one stream, also in WezTerm and Ghostty. |
| `octok up --setup`, `octok up --build` | Runs the setup, or the build, of the started repositories even when it is up to date. |

## Rules

- **Commands** are plain `sh` text, saved in the [project file](../reference/configuration.md).
  They run in the checkout of the repository, on the machine where it lives, with the env values in the environment.
  `octok` prints a command only in the `$` line before running it, and never prints env values.
- **Env values:** a name is letters, digits and `_`, not starting with a digit; a value is any text on one line.
  Templates work only in env values; in commands, read the variable as the shell does, as in `$PORT`.
- **Templates:** `{{ repos.<repo>.env.<name> }}`, `{{ ports.<name> }}`, `{{ project.name }}`, `{{ workspace.name }}` and `{{ workspace.slug }}`, the name in lowercase with every other character replaced by `-` (`feat/Cart.v2` gives `feat-cart-v2`).
  An unknown variable is refused by `octok repo set`, and a value not defined in the workspace or read in a loop by `octok up`.
- **Nothing starts unless all can:** a named repository without a run command, a missing checkout or an undefined value stops `octok up` before anything starts.
- **Order:** each repository runs its setup, then its build, then its run command, in its checkout.
  A setup or a build that fails ends that repository only, nothing after it starts, and the next `octok up` tries it again, also after a `Ctrl-C` that stopped it.
- **When a setup or a build runs:** it is due in the first of these cases that holds, and skipped otherwise, without printing a line.
  1. `--setup` or `--build` forces it.
  2. For the build: the setup ran in this start.
  3. For the build: it has neither inputs nor a check, so it runs at every start.
  4. Its state differs from the one of its last success in this checkout, or it never succeeded.
  5. Its check exits with a status other than 0.
- **State:** the text of the command, and, when the step has inputs, the env values and the content of the inputs.
  It is saved in the git directory of the checkout, the env values and the inputs only as a digest.
  A setup without inputs or a check runs until it succeeds once in a checkout, and again when its text changes.
- **Inputs:** under each path, the files git tracks or does not ignore, plus each path that is itself a file even when ignored, such as `.env`.
  `.` is the whole checkout, and a path that does not exist adds nothing.
  Neither do an ignored folder and a git submodule: a change there needs `octok up --build`, or a check.
  A path is relative to the checkout, without a `..` part or a `,`, on one line.
  A build that writes inside its inputs needs git to ignore what it writes, as Next.js does with `.next`, or every build changes the inputs.
- **Check:** it runs only when the step looks up to date, with a `$` line and its output, and only an exit status other than 0 makes the step due.
  It sees what the inputs cannot, such as a build output deleted by hand.
- **Another machine** needs only `sh` and `git` to decide whether a step is due.
- **Colors:** each command runs at a terminal of its own, 80 columns wide, that gets no input, so a program that colors only a terminal keeps its colors.
  `TERM` is `xterm-256color` when it is unset or `dumb`.
  The panes and a terminal show the colors; `--json`, `timeline.log` and a stdout that is not a terminal get the lines without them.
  Without `script` on the machine of the repository, the commands print to `octok` directly, as without a terminal.
- **Output:** without panes, each line has the repository in front, on stdout.
  `octok`'s own lines, such as `stopping...`, `restarting...` and how each repository ended, go to stderr.
  `--json` prints one event per line: see [JSON output](../agents/json-output.md#octok-up).
- **Panes:** in WezTerm and Ghostty on macOS, when stdout is a terminal and without `--json` or `--inline`, each repository opens in a pane titled with its alias or key.
  The panes form one column on the right of the pane `octok up` runs in, in equal heights, and the focus stays where it was.
  That pane then shows only `octok`'s own lines.
  A pane follows the `terminal.log` of its repository, so its commands do not run in it: closing a pane stops nothing.
  After a stop or a restart every pane closes; when the commands end by themselves, only the panes of the repositories that failed stay open, until `Ctrl-C` in them (in Ghostty, then any key).
  If a pane cannot be opened, a `warning:` line says why and the output stays in one stream.
- **Logs:** every run is saved on this machine, and `octok up` first prints `logs: <run folder>` on stderr.
  [`octok logs`](logs.md) reads the run folder.
  The files under the `--log` paths of a repository are copied there too: see [Logs](logs.md#rules).
- **Ending:** a command that ends does not stop the others, and `octok up` returns when all have ended.
  `Ctrl-C`, `SIGTERM` or `SIGHUP` send `SIGTERM` to every command and what it started, then `SIGKILL` after 10 seconds.
  No process is left behind, also on [another machine](locations.md), where a command stops by itself 30 seconds after losing `octok`.
- **Restart:** `r` stops every command as `Ctrl-C` does, then does what the same `octok up` would do now, in a new run with its own logs and panes.
  It reads the project again, runs the setups and the builds that are due, and forces them again if `--setup` or `--build` was given.
  When it cannot start, `octok up` ends with the error.
- **Status:** `s` prints on stderr the rows of [`octok status --services`](status.md#example-what-is-running), only for the repositories this `octok up` started.
- **Keys:** press `r` and `s` in the pane `octok up` runs in: they work while the line `r restart · s status` is there, so not with `--json`, without a terminal or in the background of a shell.
- **Ports:** a name declared with [`octok project set --port`](project.md) gets one port per run, the same in every value that reads `{{ ports.<name> }}`.
  `octok up` chooses only the names that the started repositories read, also through the values of other repositories.
  A running `octok up` of the same workspace shares its ports, so `octok up frontend` beside `octok up backend` calls the port the backend got.
  Any other port is free on the machine of every repository that reads it, and no other running `octok up` holds it, also before its service listens.
  It tries the port of the last run of the workspace first, then the allowed ports in order; `any` picks at random between 10000 and 32767.
  The line ``ports: backend=9100 frontend=23411`` follows `logs:` on stderr, and [`octok status --services`](status.md) lists the ports of every run.
  With no free port, nothing starts: ``error: no free port for `backend` in 9005,9100-9110 on local, api-dev-1``.
  The listening ports are read from `/proc/net/tcp` on Linux and with `netstat -an` elsewhere; `octok` does not forward ports.
- **Fixed ports:** without `--port`, two workspaces running the same repository at once need different values, set with `--branch`.

| Exit code | When |
|---|---|
| 0 | Every repository ended with status 0. |
| 1 | A repository ended with another status, or a setup or a build failed. |
| 2 | Not inside a workspace and no `--branch`. |
| 3 | Refused before the start: unknown repository or workspace, no run command, undefined value, or `--setup` or `--build` with no started repository that has that command. |
| 5 | Refused before the start: no allowed port is free. |
| 7 | Refused before the start: `rsync` is not installed while a repository has log paths, or another machine cannot be reached. |
| 130 | Stopped with `Ctrl-C`, `SIGTERM` or `SIGHUP`. |

## Example: set the commands

The backend runs on port 9005, and on 9006 in the workspace of `feat/cart`:

```console
$ octok project init shop
created project `shop` (base: staging) at /Users/you/.octotask/projects/shop.yaml
`shop` is now the default project
$ octok repo add git@github.com:acme/shop-frontend.git --alias frontend
added `shop-frontend (frontend)` to shop: git@github.com:acme/shop-frontend.git
$ octok repo add git@github.com:acme/shop-backend.git --alias backend
added `shop-backend (backend)` to shop: git@github.com:acme/shop-backend.git
$ octok repo set frontend --setup 'npm ci' --run 'npm run dev -- --port 3000'
updated `shop-frontend (frontend)` in shop
$ octok repo set backend --run 'uv run main.py' --env PORT=9005
updated `shop-backend (backend)` in shop
$ octok branch feat/cart
created workspace `feat/cart` in shop
/Users/you/.octotask/workspaces/shop/feat-cart
$ octok repo set backend --env PORT=9006 --branch feat/cart
updated `shop-backend` in workspace `feat/cart` of shop
$ grep -B3 -A5 '^workspaces' "$OCTOTASK_HOME/projects/shop.yaml"
    run: uv run main.py
    env:
      PORT: "9005"
workspaces:
  feat-cart:
    repos:
      shop-backend:
        env:
          PORT: "9006"
```

## Example: share a value

The frontend reads the port of the backend, so it gets `http://localhost:9006` in `feat-cart` and `http://localhost:9005` elsewhere:

```console
$ octok repo set frontend --env 'VITE_API_URL=http://localhost:{{ repos.backend.env.PORT }}'
updated `shop-frontend (frontend)` in shop
$ octok repo set frontend --env 'API_KEY={{ repos.backend.env.KEY }}'
updated `shop-frontend (frontend)` in shop
$ octok up --branch feat/cart
error: env `API_KEY` of repo `shop-frontend` uses `{{ repos.backend.env.KEY }}`, which is not defined
$ octok repo set frontend --no-env API_KEY
updated `shop-frontend (frontend)` in shop
$ octok repo set frontend --env 'API={{ repo.backend.env.PORT }}'
error: invalid env `API` of repo `shop-frontend`: uses an unknown variable
```

## Example: a port chosen by octok

The backend listens on the port that the frontend calls, in every workspace:

```text
$ octok project set --port backend=9005,9100-9110
$ octok repo set backend --env 'PORT={{ ports.backend }}'
$ octok repo set frontend --env 'VITE_API_URL=http://127.0.0.1:{{ ports.backend }}'
$ octok up --branch feat/cart
logs: /Users/you/.octotask/logs/shop/feat-cart/20261211-101500
ports: backend=9100
backend  | Uvicorn running on http://0.0.0.0:9100
frontend | Local: http://localhost:3000/
```

`feat-login` was running on 9005, so `feat-cart` got 9100, and keeps it at its next run while it is free.

## Example: a run

`Ctrl-C` stops both repositories:

```text
$ octok up --branch feat/cart
logs: /Users/you/.octotask/logs/shop/feat-cart/20261129-153012
  r restart · s status
frontend | $ npm ci
backend  | $ uv run main.py
backend  | Uvicorn running on http://0.0.0.0:9006
frontend | added 312 packages in 9s
frontend | $ npm run dev -- --port 3000
frontend | Local: http://localhost:3000/
stopping...
backend  | stopped
frontend | stopped
$ echo $?
130
```

A repository that ends by itself or fails its setup, and one still running 10 seconds after the stop, are reported like this:

```text
backend  | ended (exit status: 1)
backend  | killed: it was still running 10 seconds after the stop
```

## Example: restart after a change

The frontend builds only when its inputs changed, and here a page did, so `r` builds it again and leaves its setup out:

```text
restarting...
frontend | stopped
logs: /Users/you/.octotask/logs/shop/feat-cart/20261129-154127
  r restart · s status
frontend | $ npm run build
frontend | $ npm run start
```

## Example: where each repository runs

`s` while the repositories run:

```text
[shop]  feat/cart
  frontend  local                          running  localhost:3000
  backend   api-dev-1:/home/you/.octotask  running  api-dev-1:9100
```

## Example: a run in WezTerm

The two repositories have their own panes, and the pane `octok up` runs in shows how they end:

```text
+---------------------------+------------------------------------------+
| $ octok up -b feat/cart   | frontend                                 |
| logs: /Users/you/.octotas | $ npm run dev -- --port 3000             |
| k/logs/shop/feat-cart/202 | Local: http://localhost:3000/            |
| 61129-153012              |                                          |
|   r restart · s status    |                                          |
| stopping...               +------------------------------------------+
| backend  | stopped        | backend                                  |
| frontend | stopped        | $ uv run main.py                         |
|                           | Uvicorn running on http://0.0.0.0:9006   |
+---------------------------+------------------------------------------+
```

## Example: skip a build when nothing changed

The frontend builds like a Next.js app, which ignores its output `.next` and reads `.env`; `echo` and `touch` stand in for `npm`:

```console
$ cd "$OCTOTASK_HOME/workspaces/shop/feat-cart/shop-frontend"
$ echo .next > .gitignore
$ octok repo set frontend --setup 'echo installed' --setup-inputs package.json --build 'mkdir -p .next && touch .next/BUILD_ID' --build-inputs .,.env --build-check 'test -f .next/BUILD_ID' --run 'echo ready'
updated `shop-frontend (frontend)` in shop
$ octok up frontend
logs: /Users/you/.octotask/logs/shop/feat-cart/[..]
frontend | $ echo installed
frontend | installed
frontend | $ mkdir -p .next && touch .next/BUILD_ID
frontend | $ echo ready
frontend | ready
frontend | ended (exit status: 0)
$ octok up frontend
logs: /Users/you/.octotask/logs/shop/feat-cart/[..]
frontend | $ test -f .next/BUILD_ID
frontend | $ echo ready
frontend | ready
frontend | ended (exit status: 0)
```

The second start skips the setup and the build: their inputs did not change, and the check passes.
A change to `.env` makes the build due, a deleted `.next` fails the check, and `--build` forces it:

```console
$ echo 'NEXT_PUBLIC_API_URL=http://localhost:9006' > .env
$ octok up frontend
logs: /Users/you/.octotask/logs/shop/feat-cart/[..]
frontend | $ mkdir -p .next && touch .next/BUILD_ID
frontend | $ echo ready
frontend | ready
frontend | ended (exit status: 0)
$ rm -r .next
$ octok up frontend
logs: /Users/you/.octotask/logs/shop/feat-cart/[..]
frontend | $ test -f .next/BUILD_ID
frontend | $ mkdir -p .next && touch .next/BUILD_ID
frontend | $ echo ready
frontend | ready
frontend | ended (exit status: 0)
$ octok up frontend --build
logs: /Users/you/.octotask/logs/shop/feat-cart/[..]
frontend | $ mkdir -p .next && touch .next/BUILD_ID
frontend | $ echo ready
frontend | ready
frontend | ended (exit status: 0)
```

## Example: what is refused

```console
$ cd "$OCTOTASK_HOME/workspaces/shop/feat-cart"
$ octok up nothing
error: repo `nothing` is not registered
$ octok repo set backend --no-run
updated `shop-backend (backend)` in shop
$ octok repo set backend --no-run --branch feat/cart
updated `shop-backend` in workspace `feat/cart` of shop
$ octok up backend
error: repo `shop-backend` has no `run` command: set one with `octok repo set shop-backend --run <command>`
$ octok repo set frontend --no-build
updated `shop-frontend (frontend)` in shop
$ octok up --build
error: no repo to start in workspace `feat/cart` has a `build` command for `--build`: set one with `octok repo set <repo> --build <command>`
$ octok repo set frontend --no-run
updated `shop-frontend (frontend)` in shop
$ octok up
error: no repo of workspace `feat/cart` has a `run` command: set one with `octok repo set <repo> --run <command>`
$ octok up --branch feat/nope
error: no workspace for `feat/nope`: create it with `octok checkout <branch>`, or with `octok checkout -b <branch>` for a new branch
$ cd /
$ octok up
error: not inside a workspace: pass its branch, as in `octok up --branch <branch>`
```

## Related pages

- [Repositories](repo.md), for `octok repo set`.
- [Logs](logs.md), for what a run printed.
- [Workspaces](workspaces.md), for the workspace a command runs in.
- [A Docker Compose per workspace](../guides/compose-per-workspace.md), for ports of services.
- [Troubleshooting](../troubleshooting.md).
