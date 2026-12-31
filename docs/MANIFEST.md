# `stew.toml` reference

`stew.toml` lives in the root of each app's repository. `stew adopt` writes it,
filling `[commands]` from what it detects (Cargo, npm/pnpm/yarn/bun, uv/pip, Go,
Make, shell scripts, static HTML). Edit it freely. Stew rewrites the file when you add wishes
or tags, so comments in it are not preserved.

## `[package]`

| Key | Type | Meaning |
|---|---|---|
| `name` | string | Required. Use 1–64 lowercase ASCII letters, digits, `-` or `_`. The name must be unique and cannot start with `-`. |
| `description` | string | One line, shown in `stew list` and given to agents. |
| `categories` | [string] | Free-form tags, managed with `stew tag`. |
| `ecosystem` | string | `rust`, `node`, `python`, `go`, `make`, `shell`, `web` or `other`. Decides which toolchain commands a Claude agent may run in edits mode. |
| `created` | date | When it was adopted. |
| `origin.agent`, `origin.model` | string | What built it. |

## `[commands]`

Shell commands run with `sh -c` from the app's root. Every key is optional.

| Key | Used by | Notes |
|---|---|---|
| `build` | `tend` (verification) | Must exit 0 for a change to be kept. |
| `test` | `tend` (verification) | Must exit 0. Required for `auto_merge`. |
| `install` | `stew install` | Also re-run after a merge on devices where the app is installed. |
| `run` | `stew run` | Extra arguments are appended safely. |
| `update_deps` | `tend` | The mechanical update, tried before any agent is involved. |
| `audit` | `tend` | A security audit. A non-zero exit hands its output to the agent as a task. |

Build and test each time out after 20 minutes.

## `[maintain]`

| Key | Default | Meaning |
|---|---|---|
| `agent` | global default | Which agent tends this app. |
| `schedule` | `"weekly"` | `daily`, `weekly`, `biweekly`, `monthly`, `manual`, or a number of days such as `"10d"`. Used by `stew tend --due`. |
| `auto_merge` | `false` | Merge every verified change without review, including agent-written ones. Needs a `test` command. |
| `auto_merge_deps` | `true` | Merge verified dependency updates that needed no agent without review. Needs a `test` command. |
| `deps` | `true` | Update dependencies during `tend`. |
| `wishes` | `true` | Work on wishes during `tend`. |
| `wishes_per_run` | `1` | How many wishes one run attempts. |
| `notes` | none | Standing instructions included in every agent brief, e.g. `"no new dependencies"` or `"keep the UI keyboard-only"`. |

## `[[wish]]`

Managed with `stew wish`. You can also edit wishes by hand.

| Key | Meaning |
|---|---|
| `id` | Stable number; referenced as `#id`. |
| `title` | The wish in one sentence. |
| `detail` | Optional longer description for the agent. |
| `priority` | `low`, `normal` or `high`. Higher priority goes first. |
| `status` | `open`, `done` or `dropped`. |
| `added`, `closed` | Quoted ISO date strings (`"YYYY-MM-DD"`, e.g. `"2026-12-09"`). |

Which models have tried a wish is recorded in the registry's run history, not
here. That keeps the manifest stable and lets every device see the attempts.

## The agent's report

At the end of a run, the agent writes `.stew-report.json` in the worktree.
Stew reads it, then deletes it before committing:

```json
{ "completed_wishes": [3], "summary": "Added fuzzy search.", "notes_for_owner": "Pinned foo to 1.2: 1.3 breaks on ARM." }
```

If an agent writes no valid report (or exits with an error after modifying
files), stew does not infer that attempted wishes were completed. Attempted
wishes stay `open` and the change always waits for review, even when
`auto_merge = true`. After reviewing the diff, mark any finished wish with
`stew wish <app> --done <id>`.
