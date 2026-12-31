//! `stew.toml`: the per-package manifest. It lives in the package's own repo
//! so the wishlist and maintenance policy travel with the code.

use anyhow::{Context, Result, bail};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FILE: &str = "stew.toml";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub package: Package,
    #[serde(default)]
    pub commands: Commands,
    #[serde(default)]
    pub maintain: Maintain,
    #[serde(default, rename = "wish", skip_serializing_if = "Vec::is_empty")]
    pub wishes: Vec<Wish>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ecosystem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<NaiveDate>,
    /// Which agent and model first built this package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Origin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Shell commands, run with `sh -c` from the package root.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Commands {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Mechanical dependency update, tried before any agent is involved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_deps: Option<String>,
    /// Security audit. Its output is handed to the agent; failure doesn't block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Maintain {
    /// Agent to use for this package; falls back to the global default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// `daily`, `weekly`, `monthly`, `manual`, or a number of days like `10d`.
    #[serde(default = "default_schedule")]
    pub schedule: String,
    /// Merge verified changes without waiting for `stew accept`.
    /// Refused unless a `test` command exists.
    #[serde(default)]
    pub auto_merge: bool,
    /// Merge verified dependency-only updates (no agent involved) without
    /// review. Also needs a `test` command.
    #[serde(default = "yes")]
    pub auto_merge_deps: bool,
    #[serde(default = "yes")]
    pub deps: bool,
    #[serde(default = "yes")]
    pub wishes: bool,
    #[serde(default = "one")]
    pub wishes_per_run: usize,
    /// Standing instructions included in every agent brief,
    /// e.g. "keep it a single file" or "no new dependencies".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

fn default_schedule() -> String {
    "weekly".into()
}
fn yes() -> bool {
    true
}
fn one() -> usize {
    1
}

impl Default for Maintain {
    fn default() -> Self {
        Maintain {
            agent: None,
            schedule: default_schedule(),
            auto_merge: false,
            auto_merge_deps: true,
            deps: true,
            wishes: true,
            wishes_per_run: 1,
            notes: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
}

impl std::str::FromStr for Priority {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "low" | "l" => Priority::Low,
            "normal" | "n" | "medium" => Priority::Normal,
            "high" | "h" => Priority::High,
            _ => bail!("priority must be low, normal or high"),
        })
    }
}

impl std::fmt::Display for Priority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Priority::Low => "low",
            Priority::Normal => "normal",
            Priority::High => "high",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WishStatus {
    #[default]
    Open,
    Done,
    Dropped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Wish {
    pub id: u32,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub priority: Priority,
    #[serde(default)]
    pub status: WishStatus,
    pub added: NaiveDate,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<NaiveDate>,
}

impl Manifest {
    pub fn new(name: &str) -> Self {
        Manifest {
            package: Package {
                name: name.to_string(),
                description: None,
                categories: vec![],
                ecosystem: None,
                created: Some(Local::now().date_naive()),
                origin: None,
            },
            commands: Commands::default(),
            maintain: Maintain::default(),
            wishes: vec![],
        }
    }

    pub fn exists(dir: &Path) -> bool {
        dir.join(FILE).is_file()
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join(FILE);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self> {
        let m: Manifest = toml::from_str(text)?;
        validate_name(&m.package.name)?;
        Ok(m)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let text = format!(
            "# Perpetual Stew package manifest. Edit freely; see `stew help` and docs/MANIFEST.md.\n{}",
            toml::to_string_pretty(self)?
        );
        std::fs::write(dir.join(FILE), text)?;
        Ok(())
    }

    pub fn add_wish(&mut self, title: &str, detail: Option<String>, priority: Priority) -> u32 {
        let id = self.wishes.iter().map(|w| w.id).max().unwrap_or(0) + 1;
        self.wishes.push(Wish {
            id,
            title: title.trim().to_string(),
            detail,
            priority,
            status: WishStatus::Open,
            added: Local::now().date_naive(),
            closed: None,
        });
        id
    }

    pub fn wish_mut(&mut self, id: u32) -> Result<&mut Wish> {
        let name = self.package.name.clone();
        self.wishes
            .iter_mut()
            .find(|w| w.id == id)
            .with_context(|| format!("{name} has no wish #{id}"))
    }

    pub fn open_wishes(&self) -> impl Iterator<Item = &Wish> {
        self.wishes.iter().filter(|w| w.status == WishStatus::Open)
    }

    /// Schedule interval in days; None means manual only.
    pub fn schedule_days(&self) -> Option<i64> {
        parse_schedule(&self.maintain.schedule)
    }
}

pub fn parse_schedule(s: &str) -> Option<i64> {
    match s.trim().to_ascii_lowercase().as_str() {
        "daily" => Some(1),
        "weekly" => Some(7),
        "biweekly" | "fortnightly" => Some(14),
        "monthly" => Some(30),
        "manual" | "never" | "off" => None,
        other => other
            .strip_suffix('d')
            .unwrap_or(other)
            .parse::<i64>()
            .ok()
            .filter(|d| *d > 0),
    }
}

/// Package names become branch names, directory names and file names, so
/// they're restricted to a safe alphabet.
pub fn validate_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && !name.starts_with('-');
    if !ok {
        bail!("invalid package name `{name}`: use lowercase letters, digits, `-` and `_`");
    }
    Ok(())
}

/// Turns an arbitrary directory name into a valid package name.
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if (c == '-' || c == '_' || c == ' ' || c == '.') && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "package".into()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_parsing() {
        assert_eq!(parse_schedule("weekly"), Some(7));
        assert_eq!(parse_schedule("10d"), Some(10));
        assert_eq!(parse_schedule("3"), Some(3));
        assert_eq!(parse_schedule("manual"), None);
        assert_eq!(parse_schedule("0d"), None);
        assert_eq!(parse_schedule("nonsense"), None);
    }

    #[test]
    fn names() {
        assert!(validate_name("emoji-picker").is_ok());
        assert!(validate_name("Emoji").is_err());
        assert!(validate_name("../x").is_err());
        assert!(validate_name("-x").is_err());
        assert_eq!(slugify("My Emoji.Picker!"), "my-emoji-picker");
        assert_eq!(slugify("..."), "package");
    }

    #[test]
    fn roundtrip_and_wish_ids() {
        let mut m = Manifest::new("demo");
        assert_eq!(m.add_wish("a", None, Priority::Normal), 1);
        assert_eq!(m.add_wish("b", Some("more".into()), Priority::High), 2);
        m.wish_mut(1).unwrap().status = WishStatus::Done;
        let text = toml::to_string_pretty(&m).unwrap();
        let back: Manifest = toml::from_str(&text).unwrap();
        assert_eq!(back.wishes.len(), 2);
        assert_eq!(back.open_wishes().count(), 1);
        assert_eq!(back.maintain.schedule, "weekly");
    }

    #[test]
    fn minimal_manifest_parses() {
        let m: Manifest = toml::from_str("[package]\nname = \"x\"\n").unwrap();
        assert!(m.maintain.deps && m.maintain.wishes && !m.maintain.auto_merge);
    }

    #[test]
    fn readme_manifest_example_parses() {
        let readme = include_str!("../README.md");
        let start = readme
            .find("```toml\n[package]\nname = \"emoji-pick\"")
            .expect("README.md should contain the emoji-pick stew.toml example");
        let rest = &readme[start + "```toml\n".len()..];
        let end = rest
            .find("\n```")
            .expect("README.md manifest code block should be closed");
        let m = Manifest::parse(&rest[..end]).expect("README.md manifest example must parse");
        assert_eq!(m.package.name, "emoji-pick");
        assert_eq!(m.wishes.len(), 1);
        assert_eq!(
            m.wishes[0].added,
            NaiveDate::from_ymd_opt(2026, 12, 9).unwrap()
        );
    }
}
