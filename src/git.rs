//! Thin wrapper over the `git` CLI. Shelling out keeps the user's own
//! credentials, signing and hooks working exactly as they do in a terminal.

use anyhow::{Result, bail};
use std::path::Path;
use std::process::{Command, Stdio};

fn base(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir).stdin(Stdio::null());
    c
}

/// Runs git and returns trimmed stdout, or an error carrying stderr.
pub fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = base(dir).args(args).output()?;
    if !out.status.success() {
        bail!(
            "git {} failed in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

pub fn ok(dir: &Path, args: &[&str]) -> bool {
    base(dir)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn is_repo(dir: &Path) -> bool {
    dir.is_dir() && ok(dir, &["rev-parse", "--git-dir"])
}

pub fn has_commits(dir: &Path) -> bool {
    ok(dir, &["rev-parse", "--verify", "-q", "HEAD"])
}

pub fn current_branch(dir: &Path) -> Result<String> {
    git(dir, &["symbolic-ref", "--short", "HEAD"])
}

pub fn head(dir: &Path) -> Result<String> {
    git(dir, &["rev-parse", "HEAD"])
}

pub fn short(dir: &Path, rev: &str) -> String {
    git(dir, &["rev-parse", "--short", rev]).unwrap_or_else(|_| rev.to_string())
}

pub fn is_dirty(dir: &Path) -> bool {
    git(dir, &["status", "--porcelain"])
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

pub fn remote_url(dir: &Path) -> Option<String> {
    git(dir, &["remote", "get-url", "origin"])
        .ok()
        .filter(|s| !s.is_empty())
}

pub fn branch_exists(dir: &Path, branch: &str) -> bool {
    ok(
        dir,
        &[
            "rev-parse",
            "--verify",
            "-q",
            &format!("refs/heads/{branch}"),
        ],
    )
}

pub fn init(dir: &Path) -> Result<()> {
    git(dir, &["init", "-q"])?;
    Ok(())
}

/// `-c` flags supplying a fallback identity when the user has none configured,
/// so a stew commit never fails on a fresh machine.
fn identity_args(dir: &Path) -> Vec<String> {
    let has_email = git(dir, &["config", "user.email"])
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if has_email {
        vec![]
    } else {
        vec![
            "-c".into(),
            "user.name=Perpetual Stew".into(),
            "-c".into(),
            "user.email=stew@localhost".into(),
        ]
    }
}

/// Commits. With `paths`, commits only those paths; otherwise stages and
/// commits everything. Returns false when there was nothing to commit.
pub fn commit(dir: &Path, message: &str, paths: Option<&[&str]>) -> Result<bool> {
    match paths {
        Some(p) => {
            let mut args = vec!["add", "--"];
            args.extend_from_slice(p);
            git(dir, &args)?;
            let mut diff = vec!["diff", "--cached", "--quiet", "--"];
            diff.extend_from_slice(p);
            if ok(dir, &diff) {
                return Ok(false);
            }
        }
        None => {
            git(dir, &["add", "-A"])?;
            if ok(dir, &["diff", "--cached", "--quiet"]) {
                return Ok(false);
            }
        }
    }
    let mut args: Vec<String> = identity_args(dir);
    args.extend(["commit".into(), "-q".into(), "-m".into(), message.into()]);
    if let Some(p) = paths {
        args.push("--".into());
        args.extend(p.iter().map(|s| s.to_string()));
    }
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    git(dir, &refs)?;
    Ok(true)
}

/// Pulls with rebase from `origin/<branch>`.
pub fn pull_rebase(dir: &Path, branch: &str) -> Result<()> {
    let mut args = identity_args(dir);
    args.extend(
        ["pull", "-q", "--rebase", "origin", branch]
            .iter()
            .map(|s| s.to_string()),
    );
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    if let Err(e) = git(dir, &refs) {
        let _ = git(dir, &["rebase", "--abort"]);
        return Err(e);
    }
    Ok(())
}

pub fn has_upstream(dir: &Path) -> bool {
    ok(dir, &["rev-parse", "--abbrev-ref", "@{u}"])
}

/// Merges `branch` into the checked-out branch: fast-forward when possible,
/// a merge commit otherwise. Aborts and errors on conflict.
pub fn merge(dir: &Path, branch: &str, message: &str) -> Result<()> {
    if ok(dir, &["merge", "--ff-only", "-q", branch]) {
        return Ok(());
    }
    let mut args = identity_args(dir);
    args.extend(
        ["merge", "--no-ff", "-q", "-m", message, branch]
            .iter()
            .map(|s| s.to_string()),
    );
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    if let Err(e) = git(dir, &refs) {
        let _ = git(dir, &["merge", "--abort"]);
        bail!("merge of {branch} failed: {e}");
    }
    Ok(())
}

pub fn worktree_add(repo: &Path, path: &Path, branch: &str, base: &str) -> Result<()> {
    git(
        repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            branch,
            &path.to_string_lossy(),
            base,
        ],
    )?;
    Ok(())
}

pub fn worktree_remove(repo: &Path, path: &Path) {
    let _ = git(
        repo,
        &["worktree", "remove", "--force", &path.to_string_lossy()],
    );
    let _ = std::fs::remove_dir_all(path);
    let _ = git(repo, &["worktree", "prune"]);
}

pub fn delete_branch(repo: &Path, branch: &str) -> Result<()> {
    git(repo, &["branch", "-D", "-q", branch])?;
    Ok(())
}

/// Number of commits `branch` has that `base` doesn't.
pub fn ahead(dir: &Path, base: &str, branch: &str) -> usize {
    git(dir, &["rev-list", "--count", &format!("{base}..{branch}")])
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}
