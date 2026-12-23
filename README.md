<p align="center">
  <img src="https://raw.githubusercontent.com/whiitex/octotask/main/assets/logo.svg" alt="octotask logo" width="160">
</p>

<p align="center">
  <a href="https://github.com/whiitex/octotask/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/whiitex/octotask/ci.yml?branch=main&amp;label=CI&amp;logo=githubactions&amp;logoColor=white&amp;labelColor=0E4A5C" alt="CI"></a>
  <a href="https://github.com/whiitex/octotask/releases/latest"><img src="https://img.shields.io/github/v/release/whiitex/octotask?label=release&amp;logo=github&amp;logoColor=white&amp;labelColor=0E4A5C&amp;color=FF5F4E" alt="Release"></a>
  <a href="https://crates.io/crates/octotask"><img src="https://img.shields.io/crates/v/octotask?logo=rust&amp;logoColor=white&amp;labelColor=0E4A5C&amp;color=FF5F4E" alt="crates.io"></a>
  <a href="https://github.com/whiitex/homebrew-tap"><img src="https://img.shields.io/badge/brew-whiitex%2Ftap%2Foctok-FF5F4E?logo=homebrew&amp;logoColor=white&amp;labelColor=0E4A5C" alt="Homebrew"></a>
  <a href="https://whiitex.github.io/octotask/"><img src="https://img.shields.io/badge/docs-book-FF5F4E?logo=mdbook&amp;logoColor=white&amp;labelColor=0E4A5C" alt="Documentation"></a>
</p>

# Octotask

**One feature, several repositories, one command.**

`octok` runs the same git operation on every repository of a project.

A feature often touches several repositories at once: a frontend, a backend, an agent.
Working on it means creating the same branch in each of them, keeping them up to date and remembering where each one stands.
`octok` groups those repositories into a **project** and gives each feature a **workspace**: one folder with a checkout of every repository, all on the same branch.

```sh
octok project init shop
octok repo add git@github.com:acme/shop-frontend.git --alias frontend
octok repo add git@github.com:acme/shop-backend.git --alias backend
cd "$(octok branch feat/cart)"
octok status
```

The new folder holds `shop-backend` and `shop-frontend`, both on `feat/cart`, and `octok status` shows it:

```text
project: shop

repos:
  shop-frontend (frontend)  staging  1ec5189  Add cart page (2 days ago)
  shop-backend (backend)    staging  de08597  Fix order totals (5 hours ago)

workspaces:
  feat/cart  /Users/you/.octotask/workspaces/shop/feat-cart
    shop-frontend (frontend)  feat/cart  1ec5189  Add cart page (2 days ago)  [not on the remote]
    shop-backend (backend)    feat/cart  de08597  Fix order totals (5 hours ago)  [not on the remote]
```

## Why try it

- **One command for all repos.** `octok branch feat/cart` creates the branch everywhere, from a freshly fetched base.
- **A teammate's branch in one command.** `octok checkout feat/login` builds the workspace of a branch that already exists.
- **Pull requests side by side.** `octok pr review` puts each repository on the pull request or branch you choose.
- **Isolated workspaces.** Each workspace is a set of `git worktree`s, so features stay open side by side with no stashing.
- **One command to start everything.** `octok up` starts every repository that has a run command at a terminal of its own, so its colors stay, stops them all at `Ctrl-C`, and saves what each one printed for `octok logs`.
- **Plain git underneath.** Your own `git`, credentials, SSH config and hooks apply.
- **Repos on other machines.** A repository can live on a VM reached over `ssh`: `octok` runs the same commands there, and a new workspace can move any repository to another machine.
- **Dev changes that follow you.** Local-only edits and files such as `.env` are saved once, put into every new workspace and kept out of every commit.
- **Ready for coding agents.** Every command prints JSON with `--json`, and a skill teaches an agent to drive `octok`.

## Installation

Requires macOS or Linux and `git` 2.37 or newer.
`gh`, signed in, is needed only for `octok pr review`, `ssh` only for repositories on another machine, and one of `code`, `cursor`, `windsurf` or `codium` only for `octok open`.
Repositories with log files need `rsync` on this machine, and `find` on the machine of each such repository, with `rsync` too when it lives elsewhere.
`octok up` runs each command at a terminal with `script`, which macOS and Linux have: without it, the commands run without colors.

### macOS

With [Homebrew](https://brew.sh):

```sh
brew install whiitex/tap/octok
```

### Linux

Download the binary for your CPU into `/usr/local/bin`:

```sh
curl -fsSL "https://github.com/whiitex/octotask/releases/latest/download/octok-$(uname -m)-unknown-linux-musl.tar.gz" | sudo tar -xz -C /usr/local/bin --strip-components=1 "octok-$(uname -m)-unknown-linux-musl/octok"
```

The binary is statically linked, so it runs on any distribution.
Homebrew works on Linux too, with the macOS command.

Check it with `octok --version`.

### With a coding agent

Paste this into Claude Code, Codex or another coding agent, and it installs `octok` and its skill for you:

```text
Install octotask, the `octok` command, on this machine, then set it up for yourself:
1. Check that `git --version` is 2.37 or newer.
2. On macOS run `brew install whiitex/tap/octok`.
   Without Homebrew, or on Linux, download `octok-<cpu>-apple-darwin.tar.gz` or `octok-<cpu>-unknown-linux-musl.tar.gz` from https://github.com/whiitex/octotask/releases/latest, with <cpu> `aarch64` or `x86_64`, and move the `octok` binary inside it into a folder of my PATH.
   Ask me before you use sudo.
3. Check that `octok --version` works in a new shell.
4. Install the octotask skill for yourself:
   in Claude Code run `claude plugin install octotask --marketplace whiitex/octotask`,
   in Codex run `codex plugin marketplace add whiitex/octotask` and then `codex plugin add octotask@octotask`.
5. In Claude Code, make my status line show the branch of the workspace and where its services run:
   if `~/.claude/settings.json` has no `statusLine`, add `"statusLine": { "type": "command", "command": "octok statusline", "refreshInterval": 5 }`;
   if it has one, do not replace it: ask me before you change its command to also pass its stdin to `octok statusline` and print what that prints.
6. Tell me what you installed and where, then run `octok help` and summarize what I can do next.
Details: https://whiitex.github.io/octotask/getting-started/installation.html
```

### Other ways

With Cargo, downloading the binary with [`cargo binstall`](https://github.com/cargo-bins/cargo-binstall) or building it with [Rust](https://rustup.rs) 1.89 or newer:

```sh
cargo binstall octotask
cargo install octotask --locked
```

From source, with [Rust](https://rustup.rs) 1.89 or newer:

```sh
git clone https://github.com/whiitex/octotask.git
cd octotask
make install
```

The release archives, the checksums, the attestations and what to do after installing are on the [Installation page](https://whiitex.github.io/octotask/getting-started/installation.html).

## Examples

The [Quick start](https://whiitex.github.io/octotask/getting-started/quick-start.html) walks through a first project and a first workspace.

### A teammate's existing branch

```sh
cd "$(octok checkout feat/login)"
```

```text
created workspace `feat/login` in shop
  branch from the remote: shop-backend
  new branch from the base: shop-frontend
```

Repositories that have the branch get it, the others start from their base, so the workspace is always complete.

### Reviewing a pull request across repositories

With a third repository, `shop-agent` with the alias `agent`, the backend on pull request #12 and the agent on the branch `fix/prompt`:

```sh
cd "$(octok pr review --pr backend=12 --branch agent=fix/prompt)"
octok up
octok rm pr-backend-12
```

The first command prints:

```text
shop-backend (backend): pull request #12 is the branch `feat/login`
created workspace `pr-backend-12` in shop
  branch from the remote: shop-backend, shop-agent
  new branch from the base: shop-frontend
```

See [Reviewing a pull request](https://whiitex.github.io/octotask/guides/review-pull-request.html).

### Starting everything

```sh
octok repo set frontend --setup 'npm ci' --setup-inputs package-lock.json --run 'npm run preview -- --port 3000'
octok repo set frontend --build 'npm run build' --build-inputs .,.env --build-check 'test -d dist'
octok project set --port backend=9005,9100-9110
octok repo set backend --run 'uv run main.py' --env 'PORT={{ ports.backend }}'
octok repo set frontend --env 'VITE_API_URL=http://localhost:{{ ports.backend }}'
octok repo set backend --log logs
octok up
octok status --services
octok logs
```

Every repository with a run command starts in its checkout, after its setup and build commands, and `Ctrl-C` stops them all.
At a terminal, `r` stops them and starts them again, with the setup and the build that the changes made due, and `s` shows the machine and the port of each one.
A setup or a build with inputs runs only when its command, its env values or the files under its inputs changed since its last success, when its check fails, and for a build after a setup that ran.
A setup without inputs runs until it succeeds once and again when its command changes, a build without inputs or a check runs every time, and `octok up --setup` or `octok up --build` forces one.
In WezTerm, and in Ghostty on macOS, each repository opens in a pane of its own on the right; elsewhere, with `--inline` or with `--json`, the output is shown together with the name in front.
A value shared between repositories is written once and read by the others, and a workspace can override it to run beside another one.
A port declared with `octok project set --port` is chosen by `octok up` among the allowed ones: free on every machine that uses it, the same for the backend and the frontend that calls it, and kept across runs of the workspace.
`octok status --services` lists every `octok up` running, of every project, with the machine and the address of each repository.
`octok project show` and `octok repo show <repo>` print the saved settings.
Each run is saved in `~/.octotask/logs`, on this machine: `octok logs` shows how each repository ended, and `octok logs <repo>` prints what it printed.
`octok rm` keeps the logs of a workspace, and `octok rm --logs` deletes them too.
The files a repository writes under its log paths, such as `logs`, are copied into the run too, and `--json` documents of a repository list those paths as `logs`.
See [Running](https://whiitex.github.io/octotask/commands/up.html) and [Logs](https://whiitex.github.io/octotask/commands/logs.html).

### Opening the editors

```sh
octok open cursor --branch feat/login
```

Every repository of the workspace opens in its own window of `code`, `cursor`, `windsurf` or `codium`, and one on another machine opens through the Remote-SSH extension of the editor.
Pass repositories to open only those, and omit `--branch` inside a workspace.
See [Opening in an editor](https://whiitex.github.io/octotask/commands/open.html).

### Use with AI agents

A skill tells a coding agent when to use `octok`, the usual sequence of commands and what it must never do without asking you.

```sh
claude plugin install octotask --marketplace whiitex/octotask

codex plugin marketplace add whiitex/octotask
codex plugin add octotask@octotask
```

In Claude Code, `octok statusline` keeps in view the branch of the workspace, ready for `octok up --branch` and `octok open`, and where each service of `octok up` runs, such as `backend: running at localhost:9005`.
Add it to `~/.claude/settings.json`:

```json
{ "statusLine": { "type": "command", "command": "octok statusline", "refreshInterval": 5 } }
```

See [Status line](https://whiitex.github.io/octotask/commands/statusline.html).

With `--json` every command prints its result as JSON on stdout and never asks a question, and its exit code says how it failed.
See [Driving octok from an agent](https://whiitex.github.io/octotask/agents/overview.html) and [JSON output](https://whiitex.github.io/octotask/agents/json-output.html).

## Documentation

- The site: <https://whiitex.github.io/octotask/>.
- In your terminal: `octok docs` lists the pages and `octok docs <topic>` prints one.
- For agents: <https://whiitex.github.io/octotask/llms.txt>.

Good next pages:

- [Concepts](https://whiitex.github.io/octotask/concepts.html)
- [Command reference](https://whiitex.github.io/octotask/reference/commands.html)
- [Repositories on another machine](https://whiitex.github.io/octotask/guides/remote-machine.html)
- [Dev changes](https://whiitex.github.io/octotask/commands/dev.html)
- [Troubleshooting](https://whiitex.github.io/octotask/troubleshooting.html)

## Contributing

Build, test and release instructions are on the [Development page](https://whiitex.github.io/octotask/development.html).

## License

Released under the [MIT license](LICENSE).
