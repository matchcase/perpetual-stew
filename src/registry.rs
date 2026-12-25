//! The registry: a git repository holding the shared package index, one
//! state file per device, and one file per maintenance run. Every writer
//! touches its own files, so syncing devices doesn't produce merge conflicts.

use anyhow::{Context, Result, bail};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Index {
    #[serde(default, rename = "package")]
    packages: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
    pub added: NaiveDate,
    /// Device the package was adopted on.
    pub origin: String,
    /// Copy of the open wishes, so they can be listed from devices (or
    /// sandboxes) that can't read the checkout.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_wishes: Vec<crate::manifest::Wish>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct DeviceState {
    #[serde(default)]
    packages: BTreeMap<String, Local>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Local {
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<Installed>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installed {
    pub commit: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// Verified and merged.
    Merged,
    /// Verified, waiting for `stew accept` / `stew reject`.
    Pending,
    /// Changes failed verification and were discarded.
    Failed,
    /// Nothing to do, or the agent changed nothing.
    NoChange,
    /// The owner rejected the pending change.
    Rejected,
    /// The agent couldn't run (missing, crashed, timed out). Not held against wishes.
    AgentError,
    /// Marker: the owner asked that these wishes wait for a newer model.
    Deferred,
}

impl Outcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Outcome::Merged => "merged",
            Outcome::Pending => "pending",
            Outcome::Failed => "failed",
            Outcome::NoChange => "no change",
            Outcome::Rejected => "rejected",
            Outcome::AgentError => "agent error",
            Outcome::Deferred => "deferred",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub package: String,
    pub device: String,
    pub started: DateTime<Utc>,
    pub seconds: u64,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default)]
    pub deps_updated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wishes_attempted: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wishes_completed: Vec<u32>,
    pub summary: String,
    /// The agent's own account of what it changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl Run {
    /// Wishes this run counts against for its model: tried and not finished,
    /// or finished and then rejected by the owner.
    pub fn spent_wishes(&self) -> Vec<u32> {
        match self.outcome {
            Outcome::AgentError => vec![],
            Outcome::Rejected | Outcome::Deferred => self.wishes_attempted.clone(),
            _ => self
                .wishes_attempted
                .iter()
                .copied()
                .filter(|w| !self.wishes_completed.contains(w))
                .collect(),
        }
    }
}

pub struct Registry {
    pub root: PathBuf,
    pub device: String,
    index: Index,
    local: DeviceState,
    /// Packages this process changed. On save, only these are written over
    /// what's on disk, so concurrent stew processes don't undo each other.
    touched: BTreeSet<String>,
    removed: BTreeSet<String>,
}

/// Exclusive lock on the registry, released on drop.
pub struct RegistryLock(#[allow(dead_code)] std::fs::File);

impl Registry {
    pub fn is_initialized(root: &Path) -> bool {
        root.join("registry.toml").is_file()
    }

    pub fn init(root: &Path) -> Result<()> {
        std::fs::create_dir_all(root.join("devices"))?;
        std::fs::create_dir_all(root.join("runs"))?;
        if !root.join("registry.toml").exists() {
            std::fs::write(
                root.join("registry.toml"),
                "# Perpetual Stew registry: shared by all your devices.\n",
            )?;
        }
        if !root.join(".gitignore").exists() {
            std::fs::write(root.join(".gitignore"), "*.lock\n")?;
        }
        if !crate::git::is_repo(root) {
            crate::git::init(root)?;
        }
        crate::git::commit(root, "stew: initialize registry", None)?;
        Ok(())
    }

    fn read_disk(root: &Path, device: &str) -> Result<(Index, DeviceState)> {
        let index: Index = toml::from_str(&std::fs::read_to_string(root.join("registry.toml"))?)
            .context("parsing registry.toml")?;
        let dev_path = root.join("devices").join(format!("{device}.toml"));
        let local: DeviceState = if dev_path.exists() {
            toml::from_str(&std::fs::read_to_string(&dev_path)?)
                .with_context(|| format!("parsing {}", dev_path.display()))?
        } else {
            DeviceState::default()
        };
        Ok((index, local))
    }

    pub fn load(root: &Path, device: &str) -> Result<Self> {
        if !Self::is_initialized(root) {
            bail!("stew isn't set up yet. Run `stew init` first");
        }
        let (index, local) = Self::read_disk(root, device)?;
        Ok(Registry {
            root: root.to_path_buf(),
            device: device.to_string(),
            index,
            local,
            touched: BTreeSet::new(),
            removed: BTreeSet::new(),
        })
    }

    /// Waits for, then holds, the registry lock. Don't nest: a second lock
    /// in the same process deadlocks.
    pub fn lock(&self) -> Result<RegistryLock> {
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join("registry.lock"))?;
        f.lock()?;
        Ok(RegistryLock(f))
    }

    fn save_locked(&self) -> Result<()> {
        // Start from what's on disk now, then apply this process's changes.
        let (mut index, mut local) = Self::read_disk(&self.root, &self.device)?;
        for name in &self.removed {
            index.packages.retain(|e| &e.name != name);
            local.packages.remove(name);
        }
        for name in &self.touched {
            index.packages.retain(|e| &e.name != name);
            if let Some(e) = self.get(name) {
                index.packages.push(e.clone());
            }
            match self.local.packages.get(name) {
                Some(l) => {
                    local.packages.insert(name.clone(), l.clone());
                }
                None => {
                    local.packages.remove(name);
                }
            }
        }
        index.packages.sort_by(|a, b| a.name.cmp(&b.name));
        std::fs::write(
            self.root.join("registry.toml"),
            format!(
                "# Perpetual Stew registry: shared by all your devices.\n{}",
                toml::to_string_pretty(&index)?
            ),
        )?;
        std::fs::create_dir_all(self.root.join("devices"))?;
        std::fs::write(
            self.root
                .join("devices")
                .join(format!("{}.toml", self.device)),
            toml::to_string_pretty(&local)?,
        )?;
        Ok(())
    }

    /// Saves and records the change in the registry's git history.
    pub fn commit(&self, message: &str) -> Result<()> {
        let _lock = self.lock()?;
        self.save_locked()?;
        crate::git::commit(&self.root, message, None)?;
        Ok(())
    }

    pub fn entries(&self) -> &[Entry] {
        &self.index.packages
    }

    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.index.packages.iter().find(|e| e.name == name)
    }

    pub fn require(&self, name: &str) -> Result<&Entry> {
        self.get(name).with_context(|| {
            let close: Vec<&str> = self
                .index
                .packages
                .iter()
                .map(|e| e.name.as_str())
                .filter(|n| n.contains(name) || name.contains(n))
                .collect();
            if close.is_empty() {
                format!("no package named `{name}` (see `stew list`)")
            } else {
                format!(
                    "no package named `{name}`. Did you mean {}?",
                    close.join(", ")
                )
            }
        })
    }

    pub fn upsert(&mut self, entry: Entry) {
        match self
            .index
            .packages
            .iter_mut()
            .find(|e| e.name == entry.name)
        {
            Some(e) => *e = entry.clone(),
            None => self.index.packages.push(entry.clone()),
        }
        self.removed.remove(&entry.name);
        self.touched.insert(entry.name);
    }

    pub fn remove(&mut self, name: &str) {
        self.index.packages.retain(|e| e.name != name);
        self.local.packages.remove(name);
        self.touched.remove(name);
        self.removed.insert(name.to_string());
    }

    pub fn local(&self, name: &str) -> Option<&Local> {
        self.local.packages.get(name)
    }

    pub fn local_mut(&mut self, name: &str) -> Option<&mut Local> {
        self.touched.insert(name.to_string());
        self.local.packages.get_mut(name)
    }

    pub fn set_local(&mut self, name: &str, path: PathBuf) {
        let installed = self
            .local
            .packages
            .get(name)
            .and_then(|l| l.installed.clone());
        self.local
            .packages
            .insert(name.to_string(), Local { path, installed });
        self.touched.insert(name.to_string());
    }

    /// Path of the package's checkout on this device, if it exists on disk.
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        self.local(name)
            .map(|l| l.path.clone())
            .filter(|p| p.is_dir())
    }

    pub fn require_path(&self, name: &str) -> Result<PathBuf> {
        let entry = self.require(name)?;
        if let Some(p) = self.path(name) {
            return Ok(p);
        }
        if let Some(l) = self.local(name) {
            bail!(
                "`{name}`'s checkout at {} is gone or can't be read from here (moved, deleted, or outside a sandbox). \
                 If it moved, run `stew adopt <new path>`",
                l.path.display()
            );
        }
        if entry.remote.is_some() && crate::git::remote_url(&self.root).is_some() {
            bail!("`{name}` isn't on this device yet. Run `stew sync` to clone it");
        }
        bail!(
            "`{name}` lives on device `{}` and has no git remote, so it can't be cloned here",
            entry.origin
        )
    }

    /// Which package, if any, is registered at `dir`.
    pub fn name_at(&self, dir: &Path) -> Option<String> {
        let dir = dir.canonicalize().ok()?;
        self.local
            .packages
            .iter()
            .find(|(_, l)| l.path.canonicalize().ok().as_deref() == Some(dir.as_path()))
            .map(|(n, _)| n.clone())
    }

    // ---- runs ----

    fn runs_dir(&self, package: &str) -> PathBuf {
        self.root.join("runs").join(package)
    }

    pub fn save_run(&self, run: &Run) -> Result<()> {
        let dir = self.runs_dir(&run.package);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join(format!("{}.json", run.id)),
            serde_json::to_string_pretty(run)?,
        )?;
        Ok(())
    }

    /// All runs for a package, oldest first.
    pub fn runs(&self, package: &str) -> Vec<Run> {
        let Ok(rd) = std::fs::read_dir(self.runs_dir(package)) else {
            return vec![];
        };
        let mut runs: Vec<Run> = rd
            .flatten()
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .filter_map(|t| serde_json::from_str(&t).ok())
            .collect();
        runs.sort_by(|a, b| a.started.cmp(&b.started).then(a.id.cmp(&b.id)));
        runs
    }

    pub fn pending_run(&self, package: &str) -> Option<Run> {
        self.runs(package)
            .into_iter()
            .rev()
            .find(|r| r.outcome == Outcome::Pending)
    }

    /// Most recent real maintenance run (markers excluded).
    pub fn last_run(&self, package: &str) -> Option<Run> {
        self.runs(package)
            .into_iter()
            .rev()
            .find(|r| r.outcome != Outcome::Deferred)
    }
}

/// Open wishes the given model hasn't already spent, best first.
pub fn eligible_wishes<'a>(
    manifest: &'a crate::manifest::Manifest,
    runs: &[Run],
    model_key: &str,
) -> Vec<&'a crate::manifest::Wish> {
    let spent: Vec<u32> = runs
        .iter()
        .filter(|r| r.model_key.as_deref() == Some(model_key))
        .flat_map(|r| r.spent_wishes())
        .collect();
    let mut wishes: Vec<_> = manifest
        .open_wishes()
        .filter(|w| !spent.contains(&w.id))
        .collect();
    wishes.sort_by(|a, b| b.priority.cmp(&a.priority).then(a.id.cmp(&b.id)));
    wishes
}

pub fn new_run_id(device: &str) -> String {
    format!("{}-{}", Utc::now().format("%Y%m%d-%H%M%S"), device)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Manifest, Priority};

    fn run(outcome: Outcome, model: &str, attempted: &[u32], completed: &[u32]) -> Run {
        Run {
            id: "x".into(),
            package: "p".into(),
            device: "d".into(),
            started: Utc::now(),
            seconds: 0,
            outcome,
            agent: None,
            model_key: Some(model.into()),
            branch: None,
            base: None,
            deps_updated: false,
            wishes_attempted: attempted.to_vec(),
            wishes_completed: completed.to_vec(),
            summary: String::new(),
            details: None,
            notes: None,
        }
    }

    #[test]
    fn wishes_wait_for_a_new_model() {
        let mut m = Manifest::new("p");
        m.add_wish("easy", None, Priority::Normal);
        m.add_wish("hard", None, Priority::High);
        m.add_wish("later", None, Priority::Low);
        let runs = vec![
            run(Outcome::Failed, "a:v1", &[2], &[]),
            run(Outcome::AgentError, "a:v1", &[1], &[]),
            run(Outcome::Deferred, "a:v1", &[3], &[]),
        ];
        let ids = |k: &str| {
            eligible_wishes(&m, &runs, k)
                .iter()
                .map(|w| w.id)
                .collect::<Vec<_>>()
        };
        // v1 already failed #2 and was told to leave #3; an agent error doesn't count.
        assert_eq!(ids("a:v1"), vec![1]);
        // A new model gets everything, highest priority first.
        assert_eq!(ids("a:v2"), vec![2, 1, 3]);
    }

    #[test]
    fn registry_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        Registry::init(d.path()).unwrap();
        let mut r = Registry::load(d.path(), "laptop").unwrap();
        r.upsert(Entry {
            name: "emoji".into(),
            remote: None,
            description: Some("picker".into()),
            categories: vec!["desktop".into()],
            added: Utc::now().date_naive(),
            origin: "laptop".into(),
            open_wishes: vec![],
        });
        r.set_local("emoji", d.path().to_path_buf());
        r.commit("test").unwrap();
        let r2 = Registry::load(d.path(), "laptop").unwrap();
        assert_eq!(r2.entries().len(), 1);
        assert!(r2.path("emoji").is_some());
        let other = Registry::load(d.path(), "desktop").unwrap();
        assert!(other.path("emoji").is_none());
        assert!(
            other
                .require("emo")
                .unwrap_err()
                .to_string()
                .contains("emoji")
        );
    }
}
