//! Coding agents stew can hand work to. Built-in presets cover the popular
//! CLIs; any other agent is a `[agents.NAME]` entry in config.toml.

use crate::config::{AgentConfig, Config, Trust};
use anyhow::{Result, bail};
use serde::Serialize;
use std::path::Path;
use std::process::Command;

struct Preset {
    name: &'static str,
    label: &'static str,
    command: &'static str,
    edits: &'static [&'static str],
    full: &'static [&'static str],
    model_args: &'static [&'static str],
}

/// In order of preference when nothing is configured.
const PRESETS: &[Preset] = &[
    Preset {
        name: "claude",
        label: "Claude Code",
        command: "claude",
        edits: &[
            "-p",
            "{prompt}",
            "--permission-mode",
            "acceptEdits",
            "--allowedTools",
            "{allowed_tools}",
        ],
        full: &["-p", "{prompt}", "--dangerously-skip-permissions"],
        model_args: &["--model", "{model}"],
    },
    Preset {
        name: "codex",
        label: "Codex CLI",
        command: "codex",
        edits: &[
            "exec",
            "--sandbox",
            "workspace-write",
            "--skip-git-repo-check",
            "{prompt}",
        ],
        full: &[
            "exec",
            "--dangerously-bypass-approvals-and-sandbox",
            "--skip-git-repo-check",
            "{prompt}",
        ],
        model_args: &["-m", "{model}"],
    },
    Preset {
        name: "opencode",
        label: "OpenCode",
        command: "opencode",
        // --standalone: the shared background service ignores our working
        // directory and would edit whatever project it was started in.
        edits: &["run", "--standalone", "--archived", "{prompt}"],
        full: &["run", "--standalone", "--archived", "--auto", "{prompt}"],
        model_args: &["-m", "{model}"],
    },
    Preset {
        name: "agy",
        label: "Antigravity CLI",
        command: "agy",
        edits: &["-p", "{prompt}", "--mode", "accept-edits"],
        full: &["-p", "{prompt}", "--dangerously-skip-permissions"],
        model_args: &["--model", "{model}"],
    },
    Preset {
        name: "gemini",
        label: "Gemini CLI",
        command: "gemini",
        edits: &["--approval-mode", "auto_edit", "{prompt}"],
        full: &["--approval-mode", "yolo", "{prompt}"],
        model_args: &["-m", "{model}"],
    },
];

pub fn is_builtin(name: &str) -> bool {
    PRESETS.iter().any(|p| p.name == name)
}

#[derive(Debug, Clone, Serialize)]
pub struct Agent {
    pub name: String,
    pub label: String,
    pub command: String,
    pub args: Vec<String>,
    pub model: Option<String>,
    pub model_args: Vec<String>,
    pub trust: Trust,
    pub enabled: bool,
}

fn owned(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

impl Agent {
    fn from_parts(name: &str, preset: Option<&Preset>, cfg: Option<&AgentConfig>) -> Agent {
        let trust = cfg.and_then(|c| c.trust).unwrap_or_default();
        let args = cfg
            .and_then(|c| c.args.clone())
            .or_else(|| {
                preset.map(|p| {
                    owned(match trust {
                        Trust::Edits => p.edits,
                        Trust::Full => p.full,
                    })
                })
            })
            .unwrap_or_else(|| vec!["{prompt}".into()]);
        Agent {
            name: name.to_string(),
            label: preset.map(|p| p.label).unwrap_or(name).to_string(),
            command: cfg
                .and_then(|c| c.command.clone())
                .or_else(|| preset.map(|p| p.command.to_string()))
                .unwrap_or_else(|| name.to_string()),
            args,
            model: cfg.and_then(|c| c.model.clone()),
            model_args: cfg
                .and_then(|c| c.model_args.clone())
                .or_else(|| preset.map(|p| owned(p.model_args)))
                .unwrap_or_default(),
            trust,
            enabled: cfg.and_then(|c| c.enabled).unwrap_or(true),
        }
    }

    pub fn installed(&self) -> bool {
        which::which(&self.command).is_ok()
    }

    pub fn version(&self) -> Option<String> {
        crate::exec::capture(&self.command, &["--version"])
            .and_then(|v| v.lines().next().map(|l| l.trim().to_string()))
    }

    /// Identifies "the model that tried". A wish that failed under one key is
    /// retried only under a different key. With no model configured, the CLI
    /// version stands in for it: CLI upgrades usually bring new default models.
    pub fn model_key(&self) -> String {
        match &self.model {
            Some(m) => format!("{}:{}", self.name, m),
            None => format!(
                "{}:default@{}",
                self.name,
                self.version().unwrap_or_else(|| "unknown".into())
            ),
        }
    }

    pub fn command(
        &self,
        prompt: &str,
        prompt_file: &Path,
        workdir: &Path,
        allowed_tools: &str,
    ) -> Command {
        let fill = |a: &str| {
            a.replace("{prompt_file}", &prompt_file.to_string_lossy())
                .replace("{workdir}", &workdir.to_string_lossy())
                .replace("{allowed_tools}", allowed_tools)
                .replace("{model}", self.model.as_deref().unwrap_or(""))
                // last, so a prompt that happens to contain "{model}" is left alone
                .replace("{prompt}", prompt)
        };
        let mut cmd = Command::new(&self.command);
        if self.model.is_some() {
            cmd.args(self.model_args.iter().map(|a| fill(a)));
        }
        cmd.args(self.args.iter().map(|a| fill(a)));
        cmd.current_dir(workdir);
        cmd.env("STEW_AGENT_RUN", "1");
        cmd
    }
}

/// `--allowedTools` value for Claude Code in edits mode: file tools, the
/// package's toolchain and read-only git.
pub fn allowed_tools(ecosystem: &str) -> String {
    let mut tools: Vec<String> = ["Read", "Edit", "Write", "Glob", "Grep"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for t in crate::ecosystem::toolchain(ecosystem) {
        tools.push(format!("Bash({t} *)"));
    }
    for g in ["git status", "git diff", "git log", "git show"] {
        tools.push(format!("Bash({g}*)"));
    }
    tools.join(",")
}

/// Every known agent: presets first, then custom ones from config.
pub fn all(config: &Config) -> Vec<Agent> {
    let mut out: Vec<Agent> = PRESETS
        .iter()
        .map(|p| Agent::from_parts(p.name, Some(p), config.agents.get(p.name)))
        .collect();
    for (name, cfg) in &config.agents {
        if !is_builtin(name) {
            out.push(Agent::from_parts(name, None, Some(cfg)));
        }
    }
    out
}

pub fn get(config: &Config, name: &str) -> Result<Agent> {
    all(config)
        .into_iter()
        .find(|a| a.name == name)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "unknown agent `{name}`. Built in: {}. Add others under [agents.{name}] in config.toml",
                PRESETS.iter().map(|p| p.name).collect::<Vec<_>>().join(", ")
            )
        })
}

/// Picks the agent for a run: explicit choice, then the package's preference,
/// then the configured default, then the first installed preset.
pub fn pick(config: &Config, explicit: Option<&str>, package: Option<&str>) -> Result<Agent> {
    if let Some(name) = explicit.or(package).or(config.default_agent.as_deref()) {
        let a = get(config, name)?;
        if !a.installed() {
            bail!(
                "agent `{name}` is not installed (`{}` not on PATH)",
                a.command
            );
        }
        if !a.enabled {
            bail!("agent `{name}` is disabled in config.toml");
        }
        return Ok(a);
    }
    all(config)
        .into_iter()
        .find(|a| a.enabled && a.installed())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "no coding agent found on PATH. Install one of claude, codex, opencode, agy or gemini, or configure one with `stew agents`"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_and_overrides() {
        let mut cfg: Config = toml::from_str("").unwrap();
        let c = get(&cfg, "claude").unwrap();
        assert!(c.args.contains(&"acceptEdits".to_string()));
        cfg.agents.insert(
            "claude".into(),
            AgentConfig {
                trust: Some(Trust::Full),
                model: Some("claude-opus-5-5".into()),
                ..Default::default()
            },
        );
        let c = get(&cfg, "claude").unwrap();
        assert!(c.args.iter().any(|a| a.contains("dangerously")));
        assert_eq!(c.model_key(), "claude:claude-opus-5-5");

        cfg.agents.insert(
            "mine".into(),
            AgentConfig {
                command: Some("my-agent".into()),
                args: Some(vec!["--task".into(), "{prompt_file}".into()]),
                ..Default::default()
            },
        );
        let m = get(&cfg, "mine").unwrap();
        let cmd = m.command("hi", Path::new("/tmp/p.md"), Path::new("/tmp"), "");
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(args, vec!["--task", "/tmp/p.md"]);
        assert!(get(&cfg, "nope").is_err());
    }

    #[test]
    fn allowed_tools_include_toolchain() {
        let t = allowed_tools("rust");
        assert!(t.contains("Bash(cargo *)"));
        assert!(t.starts_with("Read,Edit"));
    }
}
