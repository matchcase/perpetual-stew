//! `stew hook`: tells coding agents that stew exists, so that when one
//! finishes building a personal app it registers it, and when the owner
//! mentions an idea for one it becomes a wish.
//!
//! Claude Code and OpenCode get a skill. Codex, Gemini CLI and Antigravity
//! get a marked block in their global instructions file, which `stew hook
//! remove` takes out again without touching anything else.

use crate::ui;
use anyhow::{Context, Result};
use clap::Subcommand;
use serde_json::json;
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub enum Action {
    /// Install stew instructions into every agent found on this machine.
    Install {
        /// Only these agents (claude, codex, opencode, gemini). Repeatable.
        #[arg(long)]
        agent: Vec<String>,
    },
    /// Remove stew instructions from all agents.
    Remove,
    /// Show which agents have stew instructions.
    Status,
    /// Print the instructions, to paste somewhere stew doesn't know about.
    Print,
}

const BEGIN: &str =
    "<!-- perpetual-stew:begin (managed by `stew hook`; edits here are overwritten) -->";
const END: &str = "<!-- perpetual-stew:end -->";

const DESCRIPTION: &str = "Register personal apps you build for the user with Perpetual Stew (`stew`), \
their package manager for agent-built apps, and record their feature ideas as wishes. \
Use when you finish building a small app, tool or script for the user's own use, when the user mentions \
an idea for one of their personal apps, or asks what personal apps they have.";

pub fn instructions() -> String {
    r#"# Perpetual Stew

The user manages the personal apps that agents build for them with Perpetual Stew, a CLI called `stew`. Stew keeps those apps alive: it updates their dependencies on a schedule, fixes breakage, and has an agent build the features on each app's wishlist.

**When you finish building something for the user's own use** (an app, a CLI tool, a script, a widget; not a library, not work for an employer, not a repo they already maintain), offer to register it, and run this once they agree:

    stew adopt <project dir> --description "<one line>" --category <a,b> --agent <your CLI name> [--model <your model id, if you know it>]

The app should live somewhere permanent (not /tmp) in its own directory, which becomes its own git repository if it isn't one; stew refuses a folder inside another repository. `stew adopt` detects the build and test commands and writes `stew.toml`: check that file and fix the commands if they're wrong, then commit it. Good tests matter because stew only merges changes that pass them. Adopting doesn't install anything: leave installing and PATH changes to the user, or to `stew install <package>` if they ask. If an app moves, run `stew adopt` again at its new location.

**When the user mentions an idea or a wish for one of their stew apps**, record it instead of losing it:

    stew wish <package> "<what they want, in one sentence>" --detail "<specifics>" --priority low|normal|high

Add `--later` if it's beyond what current models can do and should wait for a more capable one.

Other useful commands: `stew list` (all their apps), `stew show <package>`, `stew wishes <package>`, `stew path <package>` (where it lives on this machine). Every command accepts `--json`.

If stew gets in your way (a confusing error, wrong detection, a missing option), report it and carry on: `stew feedback "what happened + what would have helped"`. If a stew command fails because your sandbox can't write outside the project, give the user the exact command to run themselves instead of retrying.

Don't run `stew tend`, `stew accept`, `stew sync` or `stew remove` unless the user asks: those change code or other devices. If the environment variable STEW_AGENT_RUN is set, stew is already running you to maintain a package, so don't call stew at all.
"#
    .to_string()
}

fn home() -> Option<PathBuf> {
    std::env::var_os("STEW_HOOK_HOME")
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()))
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Skill,
    Block,
}

struct Target {
    agent: &'static str,
    /// Directory whose existence means the agent is installed.
    root: PathBuf,
    file: PathBuf,
    kind: Kind,
}

fn targets() -> Vec<Target> {
    let Some(h) = home() else { return vec![] };
    let env_dir = |var: &str, default: PathBuf| {
        std::env::var_os(var)
            .filter(|_| std::env::var_os("STEW_HOOK_HOME").is_none())
            .map(PathBuf::from)
            .unwrap_or(default)
    };
    let claude = env_dir("CLAUDE_CONFIG_DIR", h.join(".claude"));
    let codex = env_dir("CODEX_HOME", h.join(".codex"));
    let opencode = h.join(".config/opencode");
    let gemini = h.join(".gemini");
    vec![
        Target {
            agent: "claude",
            file: claude.join("skills/perpetual-stew/SKILL.md"),
            root: claude,
            kind: Kind::Skill,
        },
        Target {
            agent: "opencode",
            file: opencode.join("skills/perpetual-stew/SKILL.md"),
            root: opencode,
            kind: Kind::Skill,
        },
        Target {
            agent: "codex",
            file: codex.join("AGENTS.md"),
            root: codex,
            kind: Kind::Block,
        },
        Target {
            agent: "gemini",
            file: gemini.join("GEMINI.md"),
            root: gemini,
            kind: Kind::Block,
        },
    ]
}

fn skill() -> String {
    format!(
        "---\nname: perpetual-stew\ndescription: {DESCRIPTION}\n---\n\n{}",
        instructions()
    )
}

fn block() -> String {
    format!("{BEGIN}\n{}{END}\n", instructions())
}

/// Replaces the managed block in `text`, or appends it.
pub fn upsert_block(text: &str, block: &str) -> String {
    match (text.find(BEGIN), text.find(END)) {
        (Some(b), Some(e)) if e > b => {
            let after = &text[e + END.len()..];
            let after = after.strip_prefix('\n').unwrap_or(after);
            format!("{}{block}{after}", &text[..b])
        }
        _ => {
            let mut out = text.to_string();
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(block);
            out
        }
    }
}

pub fn strip_block(text: &str) -> String {
    match (text.find(BEGIN), text.find(END)) {
        (Some(b), Some(e)) if e > b => {
            let before = text[..b].trim_end_matches('\n');
            let after = text[e + END.len()..].trim_start_matches('\n');
            match (before.is_empty(), after.is_empty()) {
                (true, _) => after.to_string(),
                (false, true) => format!("{before}\n"),
                (false, false) => format!("{before}\n\n{after}"),
            }
        }
        _ => text.to_string(),
    }
}

fn is_installed(t: &Target) -> bool {
    match t.kind {
        Kind::Skill => t.file.exists(),
        Kind::Block => std::fs::read_to_string(&t.file)
            .map(|s| s.contains(BEGIN))
            .unwrap_or(false),
    }
}

pub fn installed_count() -> usize {
    targets().iter().filter(|t| is_installed(t)).count()
}

fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

pub fn run(action: Action, json: bool) -> Result<()> {
    let ts = targets();
    match action {
        Action::Print => {
            print!("{}", instructions());
            Ok(())
        }
        Action::Status => {
            let v: Vec<_> = ts
                .iter()
                .map(|t| {
                    json!({
                        "agent": t.agent,
                        "present": t.root.is_dir(),
                        "installed": is_installed(t),
                        "file": t.file,
                    })
                })
                .collect();
            if json {
                return ui::json(&v);
            }
            for t in &ts {
                let state = if is_installed(t) {
                    "installed"
                } else if t.root.is_dir() {
                    "not installed"
                } else {
                    "agent not found"
                };
                println!(
                    "  {:<9} {:<16} {}",
                    t.agent,
                    state,
                    ui::dim(&t.file.display().to_string())
                );
            }
            println!("\nAntigravity (agy) reads ~/.gemini/GEMINI.md too.");
            Ok(())
        }
        Action::Install { agent } => {
            let mut done = vec![];
            for t in &ts {
                if !agent.is_empty()
                    && !agent
                        .iter()
                        .any(|a| a == t.agent || (a == "agy" && t.agent == "gemini"))
                {
                    continue;
                }
                if !t.root.is_dir() {
                    continue;
                }
                match t.kind {
                    Kind::Skill => write(&t.file, &skill())?,
                    Kind::Block => {
                        let existing = std::fs::read_to_string(&t.file).unwrap_or_default();
                        write(&t.file, &upsert_block(&existing, &block()))?;
                    }
                }
                done.push(json!({ "agent": t.agent, "file": t.file }));
                if !json {
                    ui::ok(format!("{}: {}", t.agent, t.file.display()));
                }
            }
            if json {
                return ui::json(&done);
            }
            if done.is_empty() {
                println!(
                    "No supported agents found. `stew hook print` shows the instructions to paste in yourself."
                );
            } else {
                ui::note(
                    "agents will now offer to `stew adopt` personal apps they build, and record your ideas as wishes",
                );
                ui::note(
                    "for MCP-capable agents you can also add `stew mcp` as a stdio MCP server",
                );
            }
            Ok(())
        }
        Action::Remove => {
            let mut removed = vec![];
            for t in &ts {
                if !is_installed(t) {
                    continue;
                }
                match t.kind {
                    Kind::Skill => {
                        std::fs::remove_file(&t.file)?;
                        if let Some(dir) = t.file.parent() {
                            let _ = std::fs::remove_dir(dir);
                        }
                    }
                    Kind::Block => {
                        let text = std::fs::read_to_string(&t.file)?;
                        write(&t.file, &strip_block(&text))?;
                    }
                }
                removed.push(t.agent);
                if !json {
                    ui::ok(format!("removed from {}", t.agent));
                }
            }
            if json {
                return ui::json(&removed);
            }
            if removed.is_empty() {
                println!("Nothing to remove.");
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_roundtrip_preserves_user_text() {
        let original = "# My rules\n\nBe terse.\n";
        let with = upsert_block(original, &block());
        assert!(with.starts_with(original));
        assert!(with.contains("stew adopt"));
        // Idempotent.
        assert_eq!(upsert_block(&with, &block()), with);
        assert_eq!(strip_block(&with), original);

        let middle = format!("{with}\n## More rules\n");
        let stripped = strip_block(&middle);
        assert!(stripped.contains("Be terse.") && stripped.contains("## More rules"));
        assert!(!stripped.contains("perpetual-stew"));

        assert_eq!(strip_block(&upsert_block("", &block())), "");
    }
}
