# Changelog

## 0.1.0 (unreleased)

First release.

- `stew adopt` / `stew new`: register agent-built apps; build, test, install and update commands are detected for Rust, Node, Python, Go, Make and static web projects.
- `stew status` (also `stew list`) shows each app's maintenance status and open wish count.
- `stew tend`: dependency updates, security audits and wishlist work in an isolated git worktree, verified by stew before anything is merged. Failed verification is fed back to the agent for another round.
- Wishes that a model couldn't finish wait for a different model, then are retried automatically.
- Agent presets for Claude Code, Codex, OpenCode, Antigravity and Gemini CLI; any other CLI can be configured.
- Review flow: `stew review`, `stew accept`, `stew reject`; opt-in auto-merge for apps with tests.
- Multi-device sync through a git remote you own (`stew sync`), with conflict-free per-device state.
- Daily scheduled maintenance via systemd, launchd or cron (`stew schedule`).
- Agent integration: `stew hook install` (skills / AGENTS.md / GEMINI.md) and `stew mcp`.
- `--json` on every command, shell completions, `stew doctor`.
- `stew feedback` for agents and people to report friction with stew itself.
- Safe for concurrent use: a registry lock with merge-on-save; commands that would change something fail up front, changing nothing, when the registry isn't writable (agent sandboxes).
- `stew adopt` refuses folders nested in another repo, single files and huge directories, and adds a default `.gitignore` when it creates a repository.
