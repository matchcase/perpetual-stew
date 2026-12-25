# Perpetual Stew — design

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

1. **Keep packages healthy.** Update dependencies and apply security fixes on a
   schedule, without breaking anything.
2. **Keep packages growing.** A per-package wishlist of features an agent works
   through over time. Wishes too hard for today's model wait for a newer one.
3. **See and manage everything.** One registry with categories, status,
   history and pending changes.
4. **Every device.** The registry syncs through a git remote you own, and
   packages are cloned and installed on each machine.
5. **Every agent.** Claude Code, Codex, OpenCode, Antigravity (`agy`), Gemini
   CLI, or any command you configure.

Non-goals: hosting packages or sharing them publicly (it's a *personal*
package manager), and running a server. Git is the transport.

## Core concepts

| Concept | What it is | Where it lives |
|---|---|---|
| **Package** | A git repository containing a `stew.toml` | anywhere on disk |
| **Manifest** | `stew.toml`: identity, build/test/install commands, maintenance policy, wishlist | package repo (travels with the code) |
| **Registry** | Index of packages: name, remote URL, categories | `$DATA/registry/registry.toml` (a git repo) |
| **Device state** | Where each package is checked out on *this* machine, what's installed | `$DATA/registry/devices/<device>.toml` |
| **Run record** | One JSON file per maintenance run | `$DATA/registry/runs/<package>/<run-id>.json` |
| **Run log** | Local transcript of commands and agent output | `$DATA/logs/<run-id>.log` |
| **Config** | Agents, defaults, sync remote | `$CONFIG/config.toml` (not synced: it's machine-specific) |

Each device tracks local checkout paths separately. To try Stew with a
temporary registry, follow the [30-second demo](DEMO.md).

## Tending (the maintenance loop)

`stew tend <pkg>` runs one maintenance pass:

```
worktree on branch stew/<run-id>
  1. Update dependencies if enabled.
  2. Run the configured audit.
  3. Run the app's build and tests.
  4. Ask the agent to handle failures, audit findings and eligible wishes.
  5. Verify the agent's changes and commit passing changes on the branch.
  6. Apply the app's merge policy or leave the branch for review.
```

Safety properties:

* Stew starts agents in a separate Git worktree.
* Stew runs the verify commands itself after the agent finishes.
* Auto-merge requires a `test` command. By default, verified dependency updates
  that needed no agent merge automatically. Agent edits wait for review unless
  you enable `auto_merge` in the [manifest](MANIFEST.md).
* Agents run with edit-level permissions by default, not full shell access.
  `trust = "full"` is an explicit per-agent opt-in.
* Every run is logged with agent, model, outcome, branch and duration.

### Wishes and "future models"

A wish is a feature request kept in `stew.toml`. When an agent tries a wish and
can't finish it (verification fails or the agent gives up), the attempt is
recorded with the **model id** that tried. The wish then waits: it becomes
eligible again only when you configure a different model for that agent. In
practice, when a stronger model ships you change one line of config, and every
deferred wish across all your packages gets another try.

Use `stew wish <pkg> "…" --later` to defer a new wish or
`stew wish <pkg> --defer <id>` to defer an existing one.

## Agent integration

There are two directions:

1. **Stew drives agents.** Each agent is a command template
   (`args = ["-p", "{prompt}", ...]`). Presets ship for claude, codex,
   opencode, agy and gemini. Any other agent works by adding a config entry.
2. **Agents drive stew.** `stew hook install` teaches each agent that stew
   exists (a Claude/OpenCode skill, plus a marked block in `AGENTS.md` /
   `GEMINI.md`). When the agent finishes building a personal tool it runs
   `stew adopt`, and it can add wishes with `stew wish`. `stew mcp` is a stdio
   MCP server exposing the same operations to any MCP-capable agent.

## Sync

`stew sync` commits the registry, pulls with rebase and pushes to its remote.
It clones missing packages with remotes. For existing checkouts it fetches
changes, fast-forwards clean branches when possible and pushes local commits
to their upstream. `stew install <pkg>` builds and installs a package locally.
Packages without a remote stay on the device they were made on, and
`stew doctor` warns about them.

## Scheduling

`stew schedule install` writes a systemd user timer (Linux), a launchd agent
(macOS) or prints a crontab line. The job runs `stew tend --due`, which tends
only the packages whose `schedule` interval has elapsed.

## CLI surface

```
stew init [--remote URL]          set up the registry
stew adopt [PATH]                 register a project (writes stew.toml, detects ecosystem)
stew new NAME                     create an empty package skeleton
stew status / list / ls           package status and wish counts (filter by category)
stew show PKG                     details, wishlist, recent runs
stew wish PKG "text"              add a wish; `stew wishes PKG` lists; `stew wish PKG --done ID`
stew tag PKG +cat -cat            categorize
stew tend [PKG|--all|--due]       run maintenance (--deps-only, --wishes-only, --dry-run, --agent)
stew review PKG                   show a pending branch's diff
stew accept PKG / reject PKG      merge or discard a pending branch
stew install PKG / run PKG        build+install / run
stew sync                         sync registry and packages across devices
stew schedule install|remove|status
stew hook install|remove|status
stew agents                       detected agents and their configured models
stew doctor                       health checks
stew log PKG                      run history
stew remove PKG                   unregister (never deletes code)
stew mcp                          MCP server on stdio
```

All read commands accept `--json`.

## Release plan

* **v0.1:** everything above except the TUI.
* **v0.2:** TUI dashboard (`stew` with no args), desktop notifications when
  changes are waiting for review.
* The release workflow builds separate x86_64 and aarch64 archives for Linux
  and macOS. See the [installation instructions](../README.md#install) for
  source builds and crates.io availability. AUR and Homebrew are planned.
