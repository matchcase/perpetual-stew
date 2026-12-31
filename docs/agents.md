# Agents and configuration

`stew` drives coding agents non-interactively during `stew tend`, and can also teach your agents to call `stew` when they finish building or updating a personal app.

## Built-in presets

| Agent | Command | Default (`edits`) mode |
|---|---|---|
| Claude Code (`claude`) | `claude -p` | `acceptEdits`, plus Bash limited to the app's toolchain (`cargo`, `npm`, ...) and read-only git |
| Codex CLI (`codex`) | `codex exec` | `workspace-write` sandbox |
| OpenCode (`opencode`) | `opencode run --standalone` | OpenCode's configured permissions |
| Antigravity CLI (`agy`) | `agy -p` | `accept-edits` mode |
| Gemini CLI (`gemini`) | `gemini` | `auto_edit` approval mode |

Run `stew agents` to see which CLIs are detected on `PATH`, their versions, configured models, and trust level.

## Config file locations

`stew` resolves configuration and data directories via `STEW_HOME` when set (`$STEW_HOME/config.toml` and `$STEW_HOME/data`), or standard platform paths otherwise:

| Platform | Config file | Data directory |
|---|---|---|
| Linux (XDG) | `~/.config/perpetual-stew/config.toml` | `~/.local/share/perpetual-stew` |
| macOS | `~/Library/Application Support/perpetual-stew/config.toml` | `~/Library/Application Support/perpetual-stew` |
| Windows | `%APPDATA%\perpetual-stew\config\config.toml` | `%APPDATA%\perpetual-stew\data` |

Unknown or misplaced keys in `config.toml` are rejected with an error so typos are never silently ignored.

## Configuring agents in `config.toml`

```toml
default_agent = "claude"
feedback_command = ["my-backlog", "--tag", "stew"]   # optional: top-level key before sections

[agents.claude]
model = "claude-opus-5-5"
trust = "edits"          # or "full": no permission prompts. Only in a sandbox or VM.

[agents.my-agent]        # any other CLI
command = "my-agent"
args = ["--non-interactive", "--task-file", "{prompt_file}"]
model_args = ["--model", "{model}"]
```

Available placeholders in `args` and `model_args`: `{prompt}`, `{prompt_file}`, `{workdir}`, `{allowed_tools}`, `{model}`.

- `model`: changing this value changes the model key recorded on runs, making waiting wishes across all apps eligible again. If unset, `stew` uses `<agent>:default@<cli-version>`.
- `trust`: `"edits"` (default) allows file edits plus the app's toolchain; `"full"` disables permission prompts.
- `enabled`: set `enabled = false` under `[agents.<name>]` to disable a detected preset.
- `feedback_command`: top-level setting (must appear before any `[section]` header) that receives the `stew feedback` message as its last argument. If unset, `stew feedback` appends to `feedback.md` in the data directory.

Scheduled runs happen unattended, so each configured agent CLI must already be authenticated. For Claude Code, `claude setup-token` creates a long-lived credential for unattended jobs.

## Teaching agents about stew

`stew hook install` installs a short skill for Claude Code and OpenCode, and a marked instruction block in `~/.codex/AGENTS.md` and `~/.gemini/GEMINI.md` (which Antigravity also reads). Agents then offer to register newly built personal apps with `stew adopt` and record ideas with `stew wish`. `stew hook remove` cleanly removes the skill and marked blocks.

For MCP-capable clients, `stew mcp` runs a stdio MCP server exposing the safe read/organize operations (`list`, `show`, `adopt`, `wish`, `tag`):

```sh
claude mcp add stew -- stew mcp
```
