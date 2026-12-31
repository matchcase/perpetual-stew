# Perpetual Stew: design

> A perpetual stew is a pot that is never emptied: you keep adding to it and it
> keeps cooking. `stew` keeps the small apps your agents built for you alive the
> same way.

## Problem

Agents make it cheap to build personal software: an emoji picker, a tray
widget, a CLI for your bank exports. Once one works it gets frozen. Nobody
updates its dependencies, the ideas you had for it are lost, and a better model
next year never gets the chance to improve it. You also lose track of what you
have and which machine it's on.

## Goals

1. **Keep apps healthy.** Update dependencies and apply security fixes on a
   schedule, without breaking anything.
2. **Keep apps growing.** A per-app wishlist of features an agent works through
   over time. Wishes too hard for today's model wait for a newer one.
3. **See and manage everything.** One registry with categories, status, history,
   and pending changes.
4. **Every device.** The registry syncs through a Git remote you own, apps with
   remotes are cloned on each machine via `stew sync`, and `stew install` builds
   and installs them locally.
5. **Every agent.** Claude Code, Codex, OpenCode, Antigravity (`agy`), Gemini
   CLI, or any command you configure.

Non-goals: hosting apps or sharing them publicly (it's a *personal* app
manager), and running a server. Git is the transport.

## Core concepts

| Concept | What it is | Where it lives |
|---|---|---|
| **App** | A Git repository containing a `stew.toml` (manifest section `[package]`) | anywhere on disk |
| **Manifest** | `stew.toml`: identity, build/test/install commands, maintenance policy, wishlist | app repo (travels with the code) |
| **Registry** | Index of apps: name, remote URL, categories | `$DATA/registry/registry.toml` (a Git repo) |
| **Device state** | Where each app is checked out on *this* machine and what is installed | `$DATA/registry/devices/<device>.toml` |
| **Run record** | One JSON file per maintenance run | `$DATA/registry/runs/<app>/<run-id>.json` |
| **Run log** | Local transcript of commands and agent output (`<run-id>.log`, plus latest-round `<run-id>.prompt.md`) | `$DATA/logs/` |
| **Config** | Agents, defaults, `packages_dir`, sync remote | `$CONFIG/config.toml` (not synced: machine-specific) |

Each device tracks local checkout paths separately. To try `stew` with a
temporary registry, follow the [30-second demo](DEMO.md).

## Tending (the maintenance loop)

`stew tend <app>` runs one maintenance pass:

```
worktree on branch stew/<run-id>
  1. Update dependencies if enabled.
  2. Run the configured audit.
  3. Run the app's build and tests.
  4. Ask the agent to handle failures, audit findings, and eligible wishes.
  5. Verify the agent's changes and commit passing changes on the branch.
  6. Apply the app's merge policy or leave the branch for review.
```

Safety properties:

* Stew runs agents in a separate Git worktree.
* Stew runs the verify commands itself after the agent finishes.
* Auto-merge requires a configured `test` command that ran and passed. By
  default, verified dependency updates that needed no agent merge automatically.
  Agent edits wait for review unless you enable `auto_merge` in the
  [manifest](MANIFEST.md).
* Auto-merge is never used if the agent exited non-zero after modifying the
  worktree, omitted a valid `.stew-report.json` on a wish run, edited
  `stew.toml`'s `[commands]` or `[maintain]` sections, or changed Git state in
  the owner's checkout outside the worktree (detected by fingerprinting `HEAD`
  and `git status --porcelain --untracked-files=all` before and after each agent
  round).
* Agents run with edit-level permissions by default, not full shell access.
  `trust = "full"` is an explicit per-agent opt-in.
* Every run is logged with agent, model, outcome, branch, and duration.

### Wishes and "future models"

A wish is a feature request kept in `stew.toml`. Stew marks a wish `done` only
when verification passes (without an agent error exit) and the agent explicitly
lists the wish in `.stew-report.json`. If the agent leaves no valid report,
attempted wishes stay `open` and the branch waits for review.

When an agent tries a wish and doesn't finish it (verification fails, the wish
is omitted from `completed_wishes`, or you reject the change), the attempt is
recorded with the **model id** that tried. The wish then waits: it becomes
eligible again only when you configure a different model for that agent (or the
unpinned CLI version changes). Pure execution errors where the agent fails to
start or exits non-zero without editing the worktree are recorded as
`agent-error` and are not held against the wish.

Use `stew wish <app> "..." --later` to defer a new wish or
`stew wish <app> --defer <id>` to defer an existing one.

## Agent integration

There are two directions (see [docs/agents.md](agents.md) for full details):

1. **Stew drives agents.** Each agent is a command template
   (`args = ["-p", "{prompt}", ...]`). Presets ship for `claude`, `codex`,
   `opencode`, `agy`, and `gemini`. Any other agent works by adding a config
   entry.
2. **Agents drive stew.** `stew hook install` teaches each agent that `stew`
   exists (a Claude/OpenCode skill, plus a marked block in `AGENTS.md` /
   `GEMINI.md`). When the agent finishes building a personal tool it offers to
   run `stew adopt`, and it can add wishes with `stew wish`. `stew mcp` is a
   stdio MCP server exposing the same operations to any MCP-capable agent.

## Sync

`stew sync` commits the registry, pulls with rebase, and pushes to its remote.
It clones missing apps that have remotes into `packages_dir` (default `~/stew`).
For existing checkouts it fetches changes, fast-forwards clean branches when
possible, and pushes local commits to their upstream. `stew install <app>`
builds and installs an app locally as a separate step. Apps without a remote
stay on the device they were made on, and `stew doctor` warns about them.

## Scheduling

`stew schedule install` writes a systemd user timer (Linux), a launchd agent
(macOS), or prints a crontab line. The job runs `stew tend --due`, which tends
only the apps whose `schedule` interval has elapsed.

## CLI surface

```
stew init [--remote URL]          set up the registry
stew adopt [PATH]                 register an app (writes stew.toml, detects ecosystem)
stew new NAME                     create an empty app skeleton
stew status / list / ls           app status and wish counts (filter by category)
stew show APP                     details, wishlist, recent runs
stew wish APP "text"              add a wish; `stew wishes APP` lists; `stew wish APP --done ID`
stew tag APP +cat -cat            categorize
stew tend [APP|--all|--due]       run maintenance (--deps-only, --wishes-only, --dry-run, --agent)
stew review APP                   show a pending branch's diff
stew accept APP / reject APP      merge or discard a pending branch
stew install APP / run APP        build+install / run
stew sync [--no-clone]            sync registry and apps across devices
stew schedule install|remove|status
stew hook install|remove|status|print
stew agents                       detected agents and their configured models
stew doctor                       health checks
stew log [APP] [--full]           run history (`--full` prints the latest local log as text)
stew remove APP                   unregister (never deletes code)
stew mcp                          MCP server on stdio
```

Every command accepts `--json` except `stew log --full`.

## Distribution

The release workflow builds separate `x86_64` and `aarch64` archives for Linux
and macOS on [GitHub Releases](https://github.com/matchcase/perpetual-stew/releases).
See the [installation instructions](../README.md#install) for source builds with
Cargo. AUR and Homebrew packaging are planned.

## Roadmap

* **v0.1 (current):** full CLI, manifest, worktree tending, review workflow,
  multi-device Git sync, scheduling, agent hooks, and stdio MCP server.
* **v0.2 (planned):** interactive TUI dashboard and desktop notifications when
  changes are waiting for review.
