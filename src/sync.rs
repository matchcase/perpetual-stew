//! `stew sync`: brings the registry and every package up to date across
//! devices, using git remotes the owner controls.

use crate::app::Ctx;
use crate::git;
use crate::manifest::Manifest;
use crate::registry::{Entry, Registry};
use crate::ui;
use anyhow::Result;
use serde_json::json;
use std::process::Command;

pub fn sync(ctx: &mut Ctx, clone_missing: bool) -> Result<()> {
    let quiet = ctx.json;
    let say = |msg: String| {
        if !quiet {
            ui::step(msg)
        }
    };

    // Refresh the shared index from the manifests checked out here.
    let refreshed: Vec<Entry> = ctx
        .reg
        .entries()
        .iter()
        .filter_map(|e| {
            let path = ctx.reg.path(&e.name)?;
            let m = Manifest::load(&path).ok()?;
            Some(Entry {
                description: m.package.description.clone(),
                categories: m.package.categories.clone(),
                open_wishes: m.open_wishes().cloned().collect(),
                remote: git::remote_url(&path).or(e.remote.clone()),
                ..e.clone()
            })
        })
        .collect();
    for e in refreshed {
        ctx.reg.upsert(e);
    }
    let root = ctx.reg.root.clone();
    ctx.reg
        .commit(&format!("stew: sync from {}", ctx.reg.device))?;

    let mut report = json!({ "registry": "local only", "packages": [] });
    if git::remote_url(&root).is_some() {
        let lock = ctx.reg.lock()?;
        let branch = git::current_branch(&root)?;
        git::git(&root, &["fetch", "-q", "origin"])?;
        if git::ok(
            &root,
            &["rev-parse", "--verify", "-q", &format!("origin/{branch}")],
        ) {
            git::pull_rebase(&root, &branch)?;
        }
        git::git(&root, &["push", "-q", "-u", "origin", &branch])?;
        ctx.reg = Registry::load(&root, &ctx.reg.device)?;
        drop(lock);
        say("registry synced".into());
        report["registry"] = json!("synced");
    } else if !quiet {
        ui::note("registry has no remote; run `stew init --remote <url>` to sync between devices");
    }

    let mut results = vec![];
    let entries: Vec<Entry> = ctx.reg.entries().to_vec();
    for e in entries {
        let name = e.name.clone();
        match ctx.reg.path(&name) {
            Some(path) => {
                let state = sync_package(&path);
                if state != "up to date" && state != "no remote" {
                    say(format!("{name}: {state}"));
                }
                results.push(json!({ "package": name, "state": state }));
            }
            None if clone_missing => {
                let Some(url) = &e.remote else {
                    results.push(
                        json!({ "package": name, "state": "no remote; only on its origin device" }),
                    );
                    continue;
                };
                let dir = ctx.config.packages_dir();
                let target = dir.join(&name);
                if target.exists() && std::fs::read_dir(&target)?.next().is_some() {
                    if !quiet {
                        ui::warn(format!(
                            "{name}: {} exists and isn't empty; adopt it with `stew adopt {}`",
                            target.display(),
                            target.display()
                        ));
                    }
                    continue;
                }
                std::fs::create_dir_all(&dir)?;
                let ok = Command::new("git")
                    .args(["clone", "-q", url, &target.to_string_lossy()])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if ok {
                    ctx.reg.set_local(&name, target.clone());
                    say(format!("{name}: cloned to {}", target.display()));
                    results.push(json!({ "package": name, "state": "cloned" }));
                } else if !quiet {
                    ui::warn(format!("{name}: couldn't clone {url}"));
                }
            }
            None => {}
        }
    }
    ctx.reg
        .commit(&format!("stew: sync from {}", ctx.reg.device))?;
    if git::remote_url(&root).is_some() {
        let _lock = ctx.reg.lock()?;
        let branch = git::current_branch(&root)?;
        let _ = git::git(&root, &["push", "-q", "origin", &branch]);
    }
    report["packages"] = json!(results);
    if ctx.json {
        return ui::json(&report);
    }
    ui::ok("sync complete");
    Ok(())
}

/// Fast-forwards a package from its upstream and pushes local commits.
/// Never merges, rebases or touches a dirty checkout.
fn sync_package(path: &std::path::Path) -> String {
    if git::remote_url(path).is_none() {
        return "no remote".into();
    }
    if git::git(path, &["fetch", "-q", "origin"]).is_err() {
        return "fetch failed".into();
    }
    if !git::has_upstream(path) {
        return "branch has no upstream; push it once with `git push -u origin HEAD`".into();
    }
    let behind = git::ahead(path, "HEAD", "@{u}");
    let ahead = git::ahead(path, "@{u}", "HEAD");
    let mut out = vec![];
    if behind > 0 {
        if git::is_dirty(path) {
            return format!(
                "{behind} new commit(s) upstream, but there are uncommitted changes; skipped"
            );
        }
        match git::git(path, &["merge", "--ff-only", "-q", "@{u}"]) {
            Ok(_) => out.push(format!("pulled {behind} commit(s)")),
            Err(_) => return "diverged from upstream; resolve with git".into(),
        }
    }
    if ahead > 0 {
        match git::git(path, &["push", "-q"]) {
            Ok(_) => out.push(format!("pushed {ahead} commit(s)")),
            Err(_) => out.push("push failed".into()),
        }
    }
    if out.is_empty() {
        "up to date".into()
    } else {
        out.join(", ")
    }
}
