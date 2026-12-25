# Perpetual Stew

**A package manager for the personal apps your coding agents build for you.**

You asked Claude for an emoji picker, Codex for a script that tidies your bank exports, OpenCode for a tray widget. They work, so you stopped touching them. Months later the dependencies are stale, the ideas you had for them are forgotten, a much better model is out, and you can't remember which laptop the widget lives on.

`stew` keeps those apps alive, the way a perpetual stew is never emptied and keeps cooking:

- **Healthy.** On a schedule it updates dependencies and runs security audits, and it has an agent fix whatever breaks. Auto-merges require a passing `test` command, and agent edits wait for `stew accept` by default.
- **Growing.** Each app has a wishlist. An agent works through it over time. When a wish is too hard for today's model, it waits and is retried automatically once you switch to a newer one.
- **Organized.** One list of every app, with categories, status, history and changes waiting for review.
- **Everywhere.** The registry syncs across your devices through a git remote you own. Apps are cloned and installed on each machine.
- **Agent-agnostic.** Works with Claude Code, Codex, OpenCode, Antigravity and Gemini CLI, or any agent you can run from a shell. Your agents also learn about stew, so they register the apps they build for you.

```
$ stew
PACKAGE       STATUS  WISHES  TENDED  CATEGORIES   DESCRIPTION
bank-tidy     ok      0       2d ago  finance,cli  Normalizes bank CSV exports
emoji-pick    review  2       1h ago  desktop,fun  Emoji picker with fuzzy search
tray-weather  due     1       9d ago  desktop      Weather in the system tray

1 change waiting for review: `stew review <package>`
```

## Install

Install the `stew` binary from GitHub with Git and Rust 1.89 or newer.

```sh
cargo install --git https://github.com/matchcase/perpetual-stew --locked
```

If you already have a local checkout, run this from its root instead.

```sh
cargo install --path . --locked
```

Once published on crates.io, you can also run `cargo install perpetual-stew`.

Check [GitHub Releases](https://github.com/matchcase/perpetual-stew/releases) for prebuilt Linux and macOS binaries. Stew uses Git to track changes. You'll need a coding agent CLI for wishes and fixes. Dependency updates that pass verification can run without an agent.

## Quick start

[Try the 30-second demo](docs/DEMO.md) to register a sample app and add a wish in a temporary registry. No agent or account required.

```sh
stew init                                   # set up on this device
stew adopt ~/code/emoji-pick -c desktop     # register an app (detects build/test commands)
stew wish emoji-pick "fuzzy search, so 'thmb' finds 👍" -p high
stew status                                 # check the app and its open wish count
stew tend emoji-pick                        # update deps, then an agent works on the wish
stew review emoji-pick                      # read the diff
stew accept emoji-pick                      # merge it (or: stew reject)

stew schedule install                       # tend everything automatically, daily
stew hook install                           # teach your agents about stew
stew init --remote git@github.com:you/stew-registry.git   # sync across devices
```

## How tending works

`stew tend` never touches your checkout while it works:

```
git worktree on a throwaway branch (stew/<run-id>)
  1. dependency update        cargo update / npm update / uv lock --upgrade / go get -u ...   (no agent, no tokens)
  2. security audit           cargo audit / npm audit / govulncheck, when available
  3. verify                   your build and test commands, run by stew
  4. agent, if needed         fixes the build, addresses audit findings, grants wishes
  5. verify again             stew runs the commands itself; the agent's say-so isn't enough
  6. commit on the branch     dependency-only updates that pass merge on their own;
                              agent-written changes wait for `stew accept` unless you opt in to auto_merge
```

If verification fails, the agent sees the failure and gets another round (`max_rounds`, default 2). If it still fails, the branch is discarded and the diff is saved to the run's log.

## Wishes and future models

```sh
stew wish tray-weather "show tomorrow's forecast on hover"
stew wish tray-weather "rewrite as a native GTK4 app" --later   # leave it for a future model
stew wishes tray-weather
```

When an agent tries a wish and doesn't finish it, stew records which **model** tried. That wish isn't retried by the same model; it waits. When a stronger model ships, change one line:

```toml
# ~/.config/perpetual-stew/config.toml
[agents.claude]
model = "claude-opus-5-5"
```

Every waiting wish, across all your apps, becomes eligible again. If you don't pin a model, the agent CLI's version stands in for it, because CLI upgrades usually bring new default models.

## Agents

| Agent | Command | Default ("edits") mode |
|---|---|---|
| Claude Code | `claude -p` | `acceptEdits`, plus Bash limited to the app's toolchain (`cargo`, `npm`, …) and read-only git |
| Codex | `codex exec` | `workspace-write` sandbox |
| OpenCode | `opencode run --standalone` | OpenCode's configured permissions |
| Antigravity | `agy -p` | `accept-edits` mode |
| Gemini CLI | `gemini` | `auto_edit` approval mode |

`stew agents` shows what's installed. Configure each in `config.toml`:

```toml
default_agent = "claude"

[agents.claude]
model = "claude-opus-5-5"
trust = "edits"          # or "full": no permission prompts at all. Only in a sandbox.

[agents.my-agent]        # any other CLI
command = "my-agent"
args = ["--non-interactive", "--task-file", "{prompt_file}"]
```

`stew feedback` appends to a file in stew's data directory. To route feedback to your own script, put `feedback_command` at the top of `config.toml`, before any section headers. Replace `my-backlog` with your script's name.

```toml
feedback_command = ["my-backlog", "--tag", "stew"]   # gets the message as its last argument
```

Unknown or misplaced keys in `config.toml` are an error, so a typo can't be silently ignored.

Placeholders in `args`: `{prompt}`, `{prompt_file}`, `{workdir}`, `{allowed_tools}`, `{model}`.

Scheduled runs happen without you there, so each agent has to stay logged in. For Claude Code, `claude setup-token` creates a long-lived credential for unattended jobs.

### Teaching agents about stew

`stew hook install` adds a short skill to Claude Code and OpenCode, and a marked block to `~/.codex/AGENTS.md` and `~/.gemini/GEMINI.md`, which Antigravity also reads. After that, when an agent finishes building a personal tool for you, it offers to `stew adopt` it, and when you mention an idea for one of your apps, it records a wish. `stew hook remove` takes it all out again.

For MCP-capable agents, `stew mcp` is a stdio MCP server with the same safe operations: list, show, adopt, wish, tag.

```sh
claude mcp add stew -- stew mcp
```

## Multiple devices

```sh
# first device
stew init --remote git@github.com:you/stew-registry.git    # use a private repo
# every other device
stew init --remote git@github.com:you/stew-registry.git    # joins the same registry
stew sync                                                  # clones your apps into ~/stew
stew install emoji-pick
```

The registry is a small Git repo with a shared index, one state file per device, and one file per maintenance run. Each app syncs through its own Git remote. Apps without one stay on the device they were made on, and `stew doctor` points them out.

Set `maintainer = false` in `config.toml` on devices that should only receive updates, so each app is tended once rather than once per machine.

## Safety

- Agents work in a separate git worktree. Your branch changes only on `stew accept`, dependency-only auto-merge (`auto_merge_deps`, on by default when a `test` command is configured), or opted-in agent auto-merge (`auto_merge = true`).
- Stew runs your build and test commands itself after the agent finishes.
- Dependency updates that pass your tests with no agent involved merge on their own (`auto_merge_deps`, on by default). Anything an agent wrote waits for `stew accept`, unless you set `auto_merge = true` for that app.
- Both kinds of auto-merge are refused unless the app has a `test` command. It's also skipped when the agent edited `stew.toml`'s `[commands]` or `[maintain]`, or touched anything outside its worktree. Auto-merge is only as good as your tests: an agent could still weaken a test file, so turn it on for apps whose tests you trust.
- The default trust level allows file edits plus the app's own toolchain. Toolchains run arbitrary code (`build.rs`, npm scripts), so this limits accidents, not a determined attacker. Use `trust = "full"` only inside a sandbox or VM.
- Every run is logged: agent, model, outcome, duration, the full transcript (`stew log --full`) and the exact brief the agent was given.
- `stew remove` unregisters an app and never deletes files.

## Commands

| | |
|---|---|
| `stew init [--remote URL]` | Set up, or join an existing registry |
| `stew adopt [DIR]` | Register a project; writes `stew.toml` |
| `stew new NAME` | Start an empty app: then `stew wish` + `stew tend` and an agent builds it |
| `stew status` / `stew list` / `stew` | See every app's status and wish count. Filter with `--category`. |
| `stew show APP` | Details, wishlist, recent runs |
| `stew wish APP "…"` | Add a wish; `--done ID`, `--drop ID`, `--defer ID`, `--later` |
| `stew wishes APP` | The wishlist, with which models have tried each wish |
| `stew tag APP +cat -cat` | Categorize |
| `stew tend [APP…] [--all\|--due]` | Maintain; `--deps-only`, `--wishes-only`, `--wish ID`, `--agent`, `--dry-run` |
| `stew review / accept / reject APP` | Handle a change waiting for review |
| `stew install / run / path APP` | Use an app |
| `stew log [APP] [--full]` | History |
| `stew sync` | Sync with your other devices |
| `stew schedule install\|remove\|status` | Daily maintenance via systemd, launchd or cron |
| `stew hook install\|remove\|status\|print` | Agent integration |
| `stew agents`, `stew doctor` | Inspect setup |
| `stew feedback "…"` | Report a problem with stew itself (agents are told to use this) |
| `stew mcp` | MCP server on stdio |
| `stew completions SHELL` | Shell completions |

Every command accepts `--json`.

## The manifest

Each app carries a `stew.toml`, which travels with its code. See the [manifest reference](docs/MANIFEST.md) for all settings and the [design overview](docs/DESIGN.md) for how the registry works.

```toml
[package]
name = "emoji-pick"
description = "Emoji picker with fuzzy search"
categories = ["desktop", "fun"]
ecosystem = "rust"

[commands]
build = "cargo build --release"
test = "cargo test"
install = "cargo install --path . --locked --force"
update_deps = "cargo update"

[maintain]
schedule = "weekly"
auto_merge = false
notes = "Keep it a single binary with no runtime config."

[[wish]]
id = 1
title = "fuzzy search, so 'thmb' finds 👍"
priority = "high"
status = "open"
added = 2026-12-09
```

## License

MIT or Apache-2.0, at your option.
