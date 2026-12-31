# Perpetual Stew

**Update dependencies, run checks, and grow your personal apps in a separate Git worktree.** Give each app a wishlist, pick a coding agent, and review every change from one CLI.

You asked an agent for an emoji picker, a script that tidies bank exports, or a tray widget. They work, so you stop touching them. Months later dependencies are stale, the ideas you had are forgotten, a stronger model ships, and you can't remember which laptop the widget lives on.

`stew` keeps those apps alive, the way a perpetual stew is never emptied and keeps cooking:

- **Healthy.** Runs dependency updates and security audits on a schedule, then invokes an agent to fix breakage. Auto-merge requires a configured `test` command; agent-authored edits wait for `stew accept` by default.
- **Growing.** Each app keeps a wishlist in `stew.toml`. Wishes that today's model can't finish wait and become eligible again when you switch to a newer model.
- **Organized.** One view across all your apps, with categories, status, run history, and pending diffs.
- **Multi-device.** The registry syncs through a Git remote you own. `stew sync` clones apps with remotes onto each machine, and `stew install` builds and installs them locally.
- **Agent-agnostic.** Ships presets for Claude Code, Codex, OpenCode, Antigravity, and Gemini CLI, plus custom CLI templates and a stdio MCP server.

```
$ stew
PACKAGE       STATUS  WISHES  TENDED  CATEGORIES   DESCRIPTION
bank-tidy     ok      0       2d ago  finance,cli  Normalizes bank CSV exports
emoji-pick    review  2       1h ago  desktop,fun  Emoji picker with fuzzy search
tray-weather  due     1       9d ago  desktop      Weather in the system tray

1 change waiting for review: `stew review <package>`
```

## Install

Requires Git and Rust 1.89 or newer to build from source:

```sh
cargo install --git https://github.com/matchcase/perpetual-stew --locked
```

From a local checkout, run `cargo install --path . --locked`. Prebuilt Linux and macOS archives are published on [GitHub Releases](https://github.com/matchcase/perpetual-stew/releases).

You need a coding agent CLI for wishes, audits, and build fixes. Dependency updates that pass verification can run without an agent.

## Quick start

Adopt an app, add a wish, and run one maintenance pass:

```sh
stew init                                   # set up on this device
stew adopt ~/code/emoji-pick -c desktop     # register an app (writes stew.toml)
stew wish emoji-pick "fuzzy search, so 'thmb' finds 👍" -p high
stew status                                 # check status and open wishes
stew tend emoji-pick                        # update deps, then let an agent work on the wish
stew review emoji-pick                      # inspect the diff on branch stew/<run-id>
stew accept emoji-pick                      # merge into your branch (or: stew reject)
```

To try `stew` in an isolated temporary directory first (no coding agent or remote needed), see the [30-second local demo](docs/DEMO.md). Running it produces:

```
$ stew init
ok created the registry at /tmp/stew.XXXXXX/registry/data/registry
...
$ stew adopt emoji-pick -c desktop
ok adopted emoji-pick (/tmp/stew.XXXXXX/emoji-pick)
$ stew wish emoji-pick "Find 👍 when I type thmb"
ok wish #1 added to emoji-pick
$ stew status
PACKAGE     STATUS  WISHES  TENDED  CATEGORIES  DESCRIPTION
emoji-pick  due     1       never   desktop
```

Once an app is working smoothly, add automation and cross-device sync as needed:

```sh
stew schedule install                       # tend due apps daily via systemd, launchd, or cron
stew hook install                           # teach your agents to adopt apps and record wishes
stew init --remote git@github.com:you/stew-registry.git
```

## How tending works

`stew tend` runs in a throwaway Git worktree so your active branch is untouched during maintenance:

```
git worktree on a throwaway branch (stew/<run-id>)
  1. dependency update   cargo update / npm update / uv lock --upgrade / go get -u ... (no agent)
  2. security audit      cargo audit / npm audit / govulncheck, when configured
  3. verify              build and test commands from stew.toml, run by stew
  4. agent, if needed    fixes broken builds, addresses audit findings, grants eligible wishes
  5. verify again        stew runs the commands itself; the agent's say-so isn't enough
  6. commit & policy     verified dep-only updates auto-merge by default (if a test command exists);
                         agent changes wait for `stew accept` unless auto_merge = true
```

If verification fails, the agent sees the failure tail and gets another round (`max_rounds`, default `2`). If verification still fails, the branch is discarded and the diff is saved to `<data>/logs/<run-id>.diff`.

## Wishes and future models

```sh
stew wish tray-weather "show tomorrow's forecast on hover"
stew wish tray-weather "rewrite as a native GTK4 app" --later   # wait for a future model
stew wishes tray-weather
```

Stew tracks wish outcomes explicitly:

- **Completed wishes:** marked `done` in `stew.toml` on the run's branch only when the agent explicitly lists them in `.stew-report.json` and verification succeeds without an agent error exit.
- **Unfinished, failed, rejected, or deferred wishes:** stay `open`, and stew records the **model** that tried (or deferred) them. That model skips them on future runs until you change the configured model (or upgrade an unpinned agent CLI whose version stands in for its default model).
- **Missing or invalid report:** if the agent leaves no valid `.stew-report.json`, stew does **not** assume attempted wishes were finished. They stay `open`, the run is held for review (never auto-merged), and you can mark completed ones after reviewing with `stew wish <app> --done <id>`.
- **Agent execution errors:** if the agent fails to start or exits non-zero without editing the worktree, the run is recorded as `agent-error` and is not held against the wish, so the same model retries next time. If the agent exits non-zero after leaving edits, stew keeps those edits as uncertain agent work and holds them for review.
- **Apps without configured checks:** if `stew.toml` defines neither `build` nor `test`, verification has no command to run; stew flags the branch as unverified and always leaves it for review.

When a stronger model ships, change one line in your config file and every waiting wish across all your apps becomes eligible again:

```toml
[agents.claude]
model = "claude-opus-5-5"
```

## Agents and configuration

`stew` ships presets for Claude Code, Codex CLI, OpenCode, Antigravity CLI, and Gemini CLI, and supports any custom shell CLI under `[agents.<name>]`. Run `stew agents` to inspect detected tools, `stew hook install` to teach agents about `stew`, or `stew mcp` for stdio MCP integration.

Configuration and data locations follow `STEW_HOME` when set (`$STEW_HOME/config.toml` and `$STEW_HOME/data`), or standard platform paths otherwise:

- **Linux:** `~/.config/perpetual-stew/config.toml` and `~/.local/share/perpetual-stew`
- **macOS:** `~/Library/Application Support/perpetual-stew/config.toml` and `~/Library/Application Support/perpetual-stew`
- **Windows:** `%APPDATA%\perpetual-stew\config\config.toml` and `%APPDATA%\perpetual-stew\data`

See [docs/agents.md](docs/agents.md) for the agent preset table, custom templates, `feedback_command`, hooks, and unattended auth notes.

## Multiple devices

```sh
# first device
stew init --remote git@github.com:you/stew-registry.git    # use a private repo

# every other device
stew init --remote git@github.com:you/stew-registry.git    # joins the same registry
stew sync                                                  # clones apps with remotes into ~/stew
stew install emoji-pick                                    # builds/installs locally (separate step)
```

The registry is a small Git repository with a shared index (`registry.toml`), one state file per device (`devices/<device>.toml`), and one JSON record per run (`runs/<app>/<run-id>.json`). `stew sync` pulls and pushes the registry, clones missing apps that have a Git remote into `packages_dir` (default `~/stew`), and fast-forwards or pushes clean checkouts. Installing an app locally is a separate `stew install <app>` step; once installed on a device, future merges re-run its `install` command automatically. Apps without a Git remote stay on their origin device, and `stew doctor` points them out.

Set `maintainer = false` in `config.toml` on devices that should only receive updates so scheduled maintenance runs on one machine.

## Safety

- **Isolated worktrees:** Agents run in a separate Git worktree. Your branch changes only on `stew accept`, verified dependency-only auto-merge (`auto_merge_deps`, enabled by default when a `test` command is configured and no agent participated), or opted-in agent auto-merge (`auto_merge = true`).
- **Auto-merge guardrails:** Both forms of auto-merge require a configured `test` command that actually ran and passed. Auto-merge is also skipped if the agent edits `stew.toml`'s `[commands]` or `[maintain]` sections, exits non-zero after modifying files, omits a valid `.stew-report.json` when attempting wishes, or changes Git state in your main checkout outside the worktree (checked by fingerprinting `HEAD` and `git status --porcelain --untracked-files=all` on your checkout before and after each agent round). Auto-merge is only as strong as your tests: an agent can still weaken a test file, so enable `auto_merge` only for apps whose tests you trust.
- **Permissions:** Default `trust = "edits"` allows file edits plus the app's toolchain. Toolchains execute arbitrary code (`build.rs`, npm scripts), so this limits accidents rather than a hostile agent. Use `trust = "full"` only inside a sandbox or VM.
- **Logs and prompts:** Every run records agent, model, outcome, duration, and summary in the registry. Full command/agent transcripts live locally on the device that ran the pass (`stew log [APP] --full`), and `<data>/logs/<run-id>.prompt.md` holds the brief from the run's latest round (overwritten on retry rounds).
- **Non-destructive removal:** `stew remove APP` unregisters an app and never deletes files.

## Commands

| Command | Description |
|---|---|
| `stew init [--remote URL]` | Set up, or join an existing registry |
| `stew adopt [DIR]` | Register an app; writes `stew.toml` |
| `stew new NAME` | Start an empty app: then `stew wish` + `stew tend` and an agent builds it |
| `stew status` / `stew list` / `stew` | See every app's status and wish count. Filter with `--category` |
| `stew show APP` | Details, wishlist, recent runs |
| `stew wish APP "..."` | Add a wish; `--done ID`, `--drop ID`, `--defer ID`, `--later` |
| `stew wishes [APP]` | List wishes and which models have tried each one |
| `stew tag APP +cat -cat` | Categorize an app |
| `stew tend [APP...] [--all\|--due]` | Maintain; `--deps-only`, `--wishes-only`, `--wish ID`, `--agent`, `--dry-run` |
| `stew review / accept / reject APP` | Inspect, merge, or discard a pending branch |
| `stew install / run / path APP` | Build/install, run, or print an app's directory |
| `stew remove APP` | Unregister an app (never deletes files) |
| `stew log [APP] [--full]` | Run history (`--full` prints the latest local transcript as plain text) |
| `stew sync [--no-clone]` | Sync registry and app repos across devices |
| `stew schedule install\|remove\|status` | Daily maintenance via systemd, launchd, or cron |
| `stew hook install\|remove\|status\|print` | Agent integration |
| `stew agents`, `stew doctor` | Inspect agent setup and registry health |
| `stew feedback "..."` | Report a problem with stew itself |
| `stew mcp` | MCP server on stdio |
| `stew completions SHELL` | Print shell completions |

Every command accepts `--json` except `stew log --full`, which prints the latest local log transcript as plain text.

## The manifest

Each app carries a `stew.toml` that travels with its code (the TOML section header is `[package]` for schema stability). See the [manifest reference](docs/MANIFEST.md) for all settings and the [design overview](docs/DESIGN.md) for how the registry works.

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
added = "2026-12-09"
```

## License

MIT or Apache-2.0, at your option.
