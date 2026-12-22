# Status line

How `octok statusline` keeps in view in Claude Code the branch of the workspace, ready for `octok up --branch` and `octok open`, and where each of its services runs.

## How to use it

1. Add the command to `~/.claude/settings.json`:

   ```json
   {
     "statusLine": {
       "type": "command",
       "command": "octok statusline",
       "refreshInterval": 5
     }
   }
   ```

   Claude Code updates the line when the conversation moves on: `refreshInterval` also does it every 5 seconds, so a service that ends while Claude waits does not stay `running`.

2. Work as usual: once Claude opens a workspace with `octok`, the line under the prompt says `octok: feat/cart`, with the branch in cyan.
3. Let Claude start the services, or start them yourself with [`octok up`](up.md): each one gets a line.

   ```text
   octok: feat/cart
   frontend: running at localhost:23411
   backend: running at api-dev-1:9100
   ```

A plugin of Claude Code cannot set the status line, so the [octotask plugin](../agents/overview.md#install-the-skill) does not do this step for you.

## Options

| Command | What it does |
|---|---|
| `octok statusline` | Reads on stdin the JSON that Claude Code gives to a status line, and prints the branch of the workspace of that session, then a line per service. |

## Rules

- **Which workspace:** the one the session used last with `octok branch`, `octok checkout`, `octok pr review` or `octok up`, wherever its folder is.
  Without one, the workspace that contains the folder of the session.
- **The branch** is what `--branch` takes: for a workspace made by `octok pr review`, the one that names it, such as `pr-backend-12`.
- **Services:** a line for each repository of every `octok up` running now in the workspace, whoever started it: Claude, or you in another terminal.
  It says `running`, or how the repository ended while others still run, such as `failed (exit code 1)`.
  The lines go away when `octok up` ends: [`octok logs`](logs.md) says how.
- **The address** is the machine of the repository, `localhost` for this one, and the port in its [env value](up.md#rules) `PORT`, written there or chosen by `octok`.
  Without a `PORT`, the line says only `running`.
- **`running`** means that the commands of the repository have not ended: the setup or the build may still be going, and `octok` does not check that the port answers.
- **Each session has its own:** `octok` saves the workspace under the session that runs it, which Claude Code names in `CLAUDE_CODE_SESSION_ID`.
  A workspace opened in another terminal does not change the line.
- **Removed workspaces:** `octok rm` and `octok project rm` forget the sessions of what they remove.
- **Nothing to show** prints nothing, with exit code 0.
- **No network:** it never reaches another machine, so the line does not wait for `ssh`.
- **With a status line of your own:** give the same input to `octok statusline` in your script, and print what it says where you want it:

  ```sh
  input=$(cat)
  printf '%s' "$input" | octok statusline
  ```

| Exit code | When |
|---|---|
| 0 | It printed the workspace, or there is none. |
| 1 | stdin is not JSON, or a saved session or run cannot be read. |

## Example: the branch of a session

Claude Code sets the variable and writes the input by itself: here they are written by hand, with `--json` to see the project too.

```console
$ octok project init shop
created project `shop` (base: staging) at /Users/you/.octotask/projects/shop.yaml
`shop` is now the default project
$ octok repo add git@github.com:acme/shop-frontend.git --alias frontend
added `shop-frontend (frontend)` to shop: git@github.com:acme/shop-frontend.git
$ export CLAUDE_CODE_SESSION_ID=demo
$ octok branch feat/cart
created workspace `feat/cart` in shop
/Users/you/.octotask/workspaces/shop/feat-cart
$ echo '{"session_id":"demo"}' | octok statusline --json
{"schema":1,"project":"shop","branch":"feat/cart","runs":[]}
$ octok rm feat/cart
removed workspace `feat/cart` from shop
$ echo '{"session_id":"demo"}' | octok statusline --json
{"schema":1,"project":null,"branch":null,"runs":[]}
```

## Related pages

- [Workspaces](workspaces.md), for the workspace and its branch.
- [Running](up.md) and [Opening in an editor](open.md), which take that branch.
- [Driving octok from an agent](../agents/overview.md), for the skill that makes Claude use `octok`.
