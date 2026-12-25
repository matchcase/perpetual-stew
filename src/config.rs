//! Machine-local configuration and well-known paths.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Paths {
    pub config_file: PathBuf,
    pub data: PathBuf,
}

impl Paths {
    /// `STEW_HOME` puts everything under one directory, for tests and for
    /// people who prefer it; otherwise XDG / platform conventions apply.
    pub fn resolve() -> Result<Self> {
        if let Some(home) = std::env::var_os("STEW_HOME") {
            let home = PathBuf::from(home);
            return Ok(Paths {
                config_file: home.join("config.toml"),
                data: home.join("data"),
            });
        }
        let dirs = directories::ProjectDirs::from("", "", "perpetual-stew")
            .context("could not determine a home directory")?;
        Ok(Paths {
            config_file: dirs.config_dir().join("config.toml"),
            data: dirs.data_dir().to_path_buf(),
        })
    }

    pub fn registry(&self) -> PathBuf {
        self.data.join("registry")
    }
    pub fn worktrees(&self) -> PathBuf {
        self.data.join("worktrees")
    }
    pub fn logs(&self) -> PathBuf {
        self.data.join("logs")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
// A misplaced or misspelled key is an error, never silently ignored.
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Name of this machine in the registry. Defaults to the hostname.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// Agent used when a package doesn't name one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_agent: Option<String>,
    /// Where `stew sync` clones packages that live on other devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packages_dir: Option<PathBuf>,
    /// Whether this device runs scheduled maintenance. Turn off on machines
    /// that should only receive updates, so packages aren't tended twice.
    #[serde(default = "yes")]
    pub maintainer: bool,
    /// Minutes before an agent run is killed.
    #[serde(default = "default_timeout")]
    pub agent_timeout_minutes: u64,
    /// Agent rounds per run: after a failed verification the agent is shown
    /// the failure and gets another try.
    #[serde(default = "default_rounds")]
    pub max_rounds: u32,
    /// Where `stew feedback` sends reports: a command that gets the message as
    /// its last argument, e.g. ["my-backlog", "--tag", "stew"]. Unset: a file
    /// in stew's data directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback_command: Option<Vec<String>>,
    #[serde(default)]
    pub sync: SyncConfig,
    /// Per-agent overrides of the built-in presets, or entirely new agents.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: BTreeMap<String, AgentConfig>,
}

fn yes() -> bool {
    true
}
fn default_timeout() -> u64 {
    30
}
fn default_rounds() -> u32 {
    2
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
// A misplaced or misspelled key is an error, never silently ignored.
#[serde(deny_unknown_fields)]
pub struct SyncConfig {
    /// Git remote for the registry, e.g. a private GitHub repo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Trust {
    /// File edits plus the package's own toolchain. The default.
    #[default]
    Edits,
    /// Unrestricted: the agent may run any command without asking.
    Full,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
// A misplaced or misspelled key is an error, never silently ignored.
#[serde(deny_unknown_fields)]
pub struct AgentConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Argument template. Placeholders: {prompt}, {prompt_file}, {workdir},
    /// {allowed_tools}.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    /// Model id. Changing it makes deferred wishes eligible again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// How the model is passed, e.g. ["--model", "{model}"].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_args: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<Trust>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(toml::from_str("")?);
        }
        let text = std::fs::read_to_string(path)?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::write(path, toml::to_string_pretty(self)?)?;
        Ok(())
    }

    /// This device's name in the registry. Decided once (from the hostname)
    /// and remembered in the data directory, because hostnames aren't stable:
    /// sandboxes and containers report their own.
    pub fn device(&self, data: &Path) -> String {
        if let Some(d) = &self.device {
            return d.clone();
        }
        let file = data.join("device");
        if let Some(d) = std::fs::read_to_string(&file)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            return d;
        }
        let h = gethostname::gethostname().to_string_lossy().to_string();
        let slug = crate::manifest::slugify(&h);
        let name = if slug == "package" {
            "this-device".into()
        } else {
            slug
        };
        if std::fs::create_dir_all(data).is_ok() {
            let _ = std::fs::write(&file, format!("{name}\n"));
        }
        name
    }

    pub fn packages_dir(&self) -> PathBuf {
        self.packages_dir.clone().unwrap_or_else(|| {
            directories::UserDirs::new()
                .map(|u| u.home_dir().join("stew"))
                .unwrap_or_else(|| PathBuf::from("stew"))
        })
    }
}
