//! `stew tend`: one maintenance pass over a package.
//!
//! The pass works in a throwaway git worktree, so the owner's checkout is
//! never touched until a verified change is merged. Stew runs the
//! build/test commands itself and doesn't take the agent's word for it.

use crate::agents::{self, Agent};
use crate::app::Ctx;
use crate::exec::{self, run_logged, shell};
use crate::git;
use crate::manifest::{Manifest, Wish, WishStatus};
use crate::registry::{self, Outcome, Run};
use crate::ui;
use anyhow::{Context, Result, bail};
use chrono::{Local, Utc};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const REPORT_FILE: &str = ".stew-report.json";
const VERIFY_TIMEOUT: Duration = Duration::from_secs(20 * 60);

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub agent: Option<String>,
    pub deps: bool,
    pub wishes: bool,
    /// Work on these wishes instead of the automatic pick.
    pub only_wishes: Vec<u32>,
    pub dry_run: bool,
}

#[derive(Debug, Default, Deserialize)]
struct Report {
    #[serde(default)]
    completed_wishes: Vec<u32>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    notes_for_owner: Option<String>,
}

enum ReportRead {
    Missing,
    Invalid(String),
    Valid(Report),
}

fn append_note(notes: &mut Option<String>, msg: impl AsRef<str>) {
    let msg = msg.as_ref().trim();
    if msg.is_empty() {
        return;
    }
    match notes {
        Some(existing) if !existing.is_empty() => {
            existing.push_str("\n\n");
            existing.push_str(msg);
        }
        _ => *notes = Some(msg.to_string()),
    }
}

struct Verify {
    /// False when the package has no build or test command.
    ran: bool,
    passed: bool,
    output: String,
}

fn untracked(dir: &Path) -> Vec<String> {
    git::git(dir, &["ls-files", "--others", "--exclude-standard"])
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default()
}

/// Runs build and test. Files they create (caches, build output a
/// .gitignore doesn't cover) are deleted so they never get committed.
fn verify(m: &Manifest, dir: &Path, log: &Path) -> Result<Verify> {
    let before = untracked(dir);
    let result = verify_inner(m, dir, log);
    for f in untracked(dir) {
        if !before.contains(&f) {
            let _ = std::fs::remove_file(dir.join(&f));
        }
    }
    result
}

fn verify_inner(m: &Manifest, dir: &Path, log: &Path) -> Result<Verify> {
    let mut ran = false;
    for (label, cmd) in [("build", &m.commands.build), ("test", &m.commands.test)] {
        let Some(cmd) = cmd else { continue };
        ran = true;
        let out = run_logged(
            shell(cmd, dir),
            &format!("[{label}] {cmd}"),
            log,
            Some(VERIFY_TIMEOUT),
        )?;
        if !out.success {
            return Ok(Verify {
                ran,
                passed: false,
                output: format!("`{cmd}` failed:\n{}", out.tail(80)),
            });
        }
    }
    Ok(Verify {
        ran,
        passed: true,
        output: String::new(),
    })
}

/// Removes the worktree (and optionally the branch) however the pass ends.
struct Workspace<'a> {
    repo: &'a Path,
    path: PathBuf,
    branch: String,
    keep_branch: bool,
}

impl Drop for Workspace<'_> {
    fn drop(&mut self) {
        git::worktree_remove(self.repo, &self.path);
        if !self.keep_branch {
            let _ = git::delete_branch(self.repo, &self.branch);
        }
    }
}

/// One package at a time per machine: a second `tend` waits for nobody, it
/// just refuses.
struct Lock(PathBuf);

impl Lock {
    fn take(dir: &Path, name: &str) -> Result<Lock> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("{name}.lock"));
        if let Ok(meta) = std::fs::metadata(&path) {
            let holder_alive = std::fs::read_to_string(&path)
                .ok()
                .and_then(|p| p.trim().parse::<u32>().ok())
                .is_some_and(process_alive);
            let ancient = meta
                .modified()
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > Duration::from_secs(6 * 3600));
            if holder_alive && !ancient {
                bail!(
                    "`{name}` is already being tended (lock: {}). Delete the lock if that's wrong",
                    path.display()
                );
            }
        }
        std::fs::write(&path, std::process::id().to_string())?;
        Ok(Lock(path))
    }
}

fn process_alive(pid: u32) -> bool {
    if cfg!(target_os = "linux") {
        return Path::new(&format!("/proc/{pid}")).exists();
    }
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(true)
}

/// Removes worktrees and branches left by a run that was killed before it
/// could clean up. Call only while holding the package's lock.
fn clean_abandoned(ctx: &Ctx, repo: &Path, name: &str) {
    let Ok(rd) = std::fs::read_dir(ctx.paths.worktrees()) else {
        return;
    };
    let prefix = format!("{name}-");
    let recorded: Vec<String> = ctx.reg.runs(name).into_iter().map(|r| r.id).collect();
    for entry in rd.flatten() {
        let file_name = entry.file_name().to_string_lossy().to_string();
        let Some(id) = file_name.strip_prefix(&prefix) else {
            continue;
        };
        if !entry.path().is_dir() {
            continue;
        }
        git::worktree_remove(repo, &entry.path());
        let branch = format!("stew/{id}");
        if !recorded.iter().any(|r| r == id) && git::branch_exists(repo, &branch) {
            let _ = git::delete_branch(repo, &branch);
        }
        ui::note(format!("cleaned up an interrupted run ({id})"));
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Runs one maintenance pass. Returns the recorded run, or None for a dry run.
pub fn tend(ctx: &mut Ctx, name: &str, opts: &Options) -> Result<Option<Run>> {
    let repo = ctx.reg.require_path(name)?;
    let manifest = Manifest::load(&repo)?;
    if let Some(p) = ctx.reg.pending_run(name) {
        bail!(
            "`{name}` has a change waiting for review from {}. Run `stew review {name}`, then `stew accept` or `stew reject`",
            ui::ago(p.started)
        );
    }
    if !git::has_commits(&repo) {
        bail!(
            "`{name}` has no commits yet. Commit your work first so stew has a base to branch from"
        );
    }
    let base = git::current_branch(&repo)
        .with_context(|| format!("`{name}` is on a detached HEAD; check out a branch first"))?;
    let base_sha = git::head(&repo)?;

    let do_deps = opts.deps && manifest.maintain.deps && manifest.commands.update_deps.is_some();
    let agent = agents::pick(
        &ctx.config,
        opts.agent.as_deref(),
        manifest.maintain.agent.as_deref(),
    );
    let model_key = agent.as_ref().ok().map(|a| a.model_key());
    let runs = ctx.reg.runs(name);
    let wishes: Vec<Wish> = if !opts.only_wishes.is_empty() {
        opts.only_wishes
            .iter()
            .map(|id| {
                manifest
                    .wishes
                    .iter()
                    .find(|w| w.id == *id && w.status == WishStatus::Open)
                    .cloned()
                    .with_context(|| format!("`{name}` has no open wish #{id}"))
            })
            .collect::<Result<_>>()?
    } else if opts.wishes && manifest.maintain.wishes {
        match &model_key {
            Some(k) => registry::eligible_wishes(&manifest, &runs, k)
                .into_iter()
                .take(manifest.maintain.wishes_per_run.max(1))
                .cloned()
                .collect(),
            None => vec![],
        }
    } else {
        vec![]
    };

    if opts.dry_run {
        ui::heading(format!("Plan for {name}"));
        match &manifest.commands.update_deps {
            Some(c) if do_deps => ui::step(format!("update dependencies: `{c}`")),
            _ => ui::note("no dependency update"),
        }
        if let Some(c) = &manifest.commands.audit {
            ui::step(format!("audit: `{c}`"));
        }
        for w in &wishes {
            ui::step(format!("wish #{} [{}] {}", w.id, w.priority, w.title));
        }
        match &agent {
            Ok(a) => ui::note(format!(
                "agent: {} ({})",
                a.name,
                model_key.as_deref().unwrap_or("")
            )),
            Err(e) => ui::note(format!("agent: none ({e})")),
        }
        ui::note(verify_description(&manifest));
        return Ok(None);
    }
    if !do_deps && wishes.is_empty() && manifest.commands.audit.is_none() {
        ui::note(format!("{name}: nothing to do"));
        return Ok(None);
    }

    let _lock = Lock::take(&ctx.paths.worktrees(), name)?;
    ui::heading(format!("Tending {name}"));
    clean_abandoned(ctx, &repo, name);
    let started_at = Utc::now();
    let clock = Instant::now();
    let run_id = registry::new_run_id(&ctx.reg.device);
    let branch = format!("stew/{run_id}");
    let log = ctx.paths.logs().join(format!("{run_id}.log"));
    let wt_path = ctx.paths.worktrees().join(format!("{name}-{run_id}"));
    std::fs::create_dir_all(ctx.paths.worktrees())?;
    git::worktree_add(&repo, &wt_path, &branch, &base_sha)?;
    let mut ws = Workspace {
        repo: &repo,
        path: wt_path.clone(),
        branch: branch.clone(),
        keep_branch: false,
    };
    let wt = wt_path.as_path();

    ui::note(format!("log: {}", log.display()));

    let mut run = Run {
        id: run_id.clone(),
        package: name.to_string(),
        device: ctx.reg.device.clone(),
        started: started_at,
        seconds: 0,
        outcome: Outcome::NoChange,
        agent: None,
        model_key: None,
        branch: None,
        base: Some(base.clone()),
        deps_updated: false,
        wishes_attempted: vec![],
        wishes_completed: vec![],
        summary: String::new(),
        details: None,
        notes: None,
    };
    let mut summary: Vec<String> = vec![];

    // 1. Mechanical dependency update: no agent, no tokens.
    if do_deps {
        let cmd = manifest.commands.update_deps.as_deref().unwrap_or_default();
        ui::step(format!("updating dependencies: {cmd}"));
        let out = run_logged(
            shell(cmd, wt),
            &format!("[deps] {cmd}"),
            &log,
            Some(VERIFY_TIMEOUT),
        )?;
        if !out.success {
            ui::warn("dependency update command failed; continuing without it");
            let _ = git::git(wt, &["checkout", "--", "."]);
        }
        run.deps_updated = out.success && git::is_dirty(wt);
        if run.deps_updated {
            summary.push("updated dependencies".into());
        } else {
            ui::note("dependencies already current");
        }
    }

    // 2. Security audit: findings become a task for the agent.
    let mut audit_findings = None;
    if let Some(cmd) = &manifest.commands.audit {
        ui::step(format!("auditing: {cmd}"));
        let out = run_logged(
            shell(cmd, wt),
            &format!("[audit] {cmd}"),
            &log,
            Some(VERIFY_TIMEOUT),
        )?;
        if !out.success {
            ui::warn("audit reported issues");
            audit_findings = Some(out.tail(60));
        }
    }

    if !run.deps_updated && wishes.is_empty() && audit_findings.is_none() {
        ui::ok(format!("{name}: up to date, nothing to do"));
        run.summary = "up to date".into();
        return finish(ctx, run, clock).map(Some);
    }

    // 3. Does it still build?
    ui::step(verify_description(&manifest));
    let mut check = verify(&manifest, wt, &log)?;
    if !check.passed {
        ui::warn("verification failed after the dependency update");
    }

    // 4. Agent work: fix the build, address the audit, grant wishes.
    let needs_agent = !check.passed || audit_findings.is_some() || !wishes.is_empty();
    let mut report_state = ReportRead::Missing;
    let mut agent_ran = false;
    let mut agent_errored = false;
    let mut escaped = false;
    if needs_agent {
        match &agent {
            Err(e) => {
                ui::warn(format!("no agent available: {e}"));
                if !check.passed {
                    append_note(
                        &mut run.notes,
                        format!("dependency update broke the build and no agent could fix it: {e}"),
                    );
                }
            }
            Ok(agent) => {
                run.agent = Some(agent.name.clone());
                run.model_key = model_key.clone();
                run.wishes_attempted = wishes.iter().map(|w| w.id).collect();
                let rounds = ctx.config.max_rounds.max(1);
                for round in 1..=rounds {
                    let failure = (!check.passed).then(|| check.output.clone());
                    let prompt = brief(
                        &manifest,
                        &wishes,
                        run.deps_updated,
                        failure.as_deref(),
                        audit_findings.as_deref(),
                        round,
                    );
                    ui::step(format!(
                        "{} is working (round {round}/{rounds}, up to {} min)…",
                        agent.label, ctx.config.agent_timeout_minutes
                    ));
                    let before = checkout_fingerprint(&repo);
                    let wt_before = worktree_fingerprint(wt);
                    let result = run_agent(ctx, agent, &manifest, &prompt, wt, &log, &run_id);
                    if checkout_fingerprint(&repo) != before {
                        ui::fail(format!(
                            "your checkout at {} changed while {} was working (outside its worktree). Check `git status` there",
                            repo.display(),
                            agent.name
                        ));
                        escaped = true;
                    }
                    let wt_changed = worktree_fingerprint(wt) != wt_before;
                    match result {
                        Ok(true) => {
                            agent_ran = true;
                            agent_errored = false;
                        }
                        Ok(false) => {
                            ui::warn(format!("{} exited with an error (see log)", agent.name));
                            if wt_changed {
                                agent_ran = true;
                            }
                            if !agent_ran {
                                run.outcome = Outcome::AgentError;
                                run.summary = format!("{} failed to run", agent.name);
                                return finish(ctx, run, clock).map(Some);
                            }
                            agent_errored = true;
                        }
                        Err(e) => {
                            run.outcome = Outcome::AgentError;
                            run.summary = format!("could not start {}: {e}", agent.name);
                            return finish(ctx, run, clock).map(Some);
                        }
                    }
                    ui::step("verifying the agent's work");
                    check = verify(&manifest, wt, &log)?;
                    if check.passed {
                        break;
                    }
                    ui::warn("verification failed");
                }
                report_state = read_report(wt);
            }
        }
    }

    // 5. Record what got done.
    let verified = check.passed;
    if escaped {
        append_note(
            &mut run.notes,
            "WARNING: the owner's checkout changed while the agent was working, outside its worktree.",
        );
    }
    if agent_errored {
        append_note(
            &mut run.notes,
            "The agent exited with an error after modifying the worktree; leaving the change for review.",
        );
    }
    let missing_wish_report =
        agent_ran && !run.wishes_attempted.is_empty() && !matches!(report_state, ReportRead::Valid(_));
    if agent_ran {
        match &report_state {
            ReportRead::Valid(report) => {
                if !agent_errored {
                    run.wishes_completed = report
                        .completed_wishes
                        .iter()
                        .copied()
                        .filter(|id| run.wishes_attempted.contains(id))
                        .collect();
                } else if !report.completed_wishes.is_empty() {
                    append_note(
                        &mut run.notes,
                        format!(
                            "Because the agent exited with an error, reported wishes were left open. Review the diff and mark any completed wish with `stew wish {name} --done <id>`."
                        ),
                    );
                }
                run.details = report.summary.clone();
                if let Some(note) = &report.notes_for_owner {
                    append_note(&mut run.notes, note);
                }
            }
            ReportRead::Missing => {
                if !run.wishes_attempted.is_empty() && verified {
                    append_note(
                        &mut run.notes,
                        format!(
                            "The agent did not write {REPORT_FILE}, so attempted wishes were left open. Review the diff and mark any completed wish with `stew wish {name} --done <id>`."
                        ),
                    );
                }
            }
            ReportRead::Invalid(err) => {
                if !run.wishes_attempted.is_empty() && verified {
                    append_note(
                        &mut run.notes,
                        format!(
                            "The agent wrote an invalid {REPORT_FILE} ({err}), so attempted wishes were left open. Review the diff and mark any completed wish with `stew wish {name} --done <id>`."
                        ),
                    );
                } else {
                    append_note(
                        &mut run.notes,
                        format!("The agent wrote an invalid {REPORT_FILE} ({err})."),
                    );
                }
            }
        }
        if !run.wishes_completed.is_empty() && verified {
            let mut wt_manifest = Manifest::load(wt).unwrap_or_else(|_| manifest.clone());
            for id in &run.wishes_completed {
                if let Ok(w) = wt_manifest.wish_mut(*id) {
                    w.status = WishStatus::Done;
                    w.closed = Some(Local::now().date_naive());
                }
            }
            wt_manifest.save(wt)?;
            for id in &run.wishes_completed {
                if let Some(w) = wishes.iter().find(|w| w.id == *id) {
                    summary.push(format!("wish #{}: {}", w.id, short(&w.title, 60)));
                }
            }
        }
        if audit_findings.is_some() {
            summary.push("addressed audit findings".into());
        }
        if summary.is_empty() {
            if let Some(detail) = &run.details {
                summary.push(short(detail, 72));
            } else if agent_errored {
                summary.push("agent changes (exited with error)".into());
            } else if missing_wish_report {
                summary.push("agent changes (no report)".into());
            } else {
                summary.push("agent changes".into());
            }
        }
    }
    run.summary = if summary.is_empty() {
        "no changes".into()
    } else {
        summary.join("; ")
    };

    let message = commit_message(name, &run, &wishes);
    git::commit(wt, &message, None)?;
    let changed = git::head(wt)? != base_sha;
    if !changed {
        ui::ok(format!("{name}: no changes"));
        run.outcome = Outcome::NoChange;
        if run.details.is_none() {
            run.summary = "no changes".into();
        }
        return finish(ctx, run, clock).map(Some);
    }

    if !verified {
        let diff_path = ctx.paths.logs().join(format!("{run_id}.diff"));
        if let Ok(d) = git::git(wt, &["diff", &base_sha, "HEAD"]) {
            let _ = std::fs::write(&diff_path, d);
        }
        ui::fail(format!(
            "{name}: changes failed verification and were discarded (diff saved to {})",
            diff_path.display()
        ));
        run.outcome = Outcome::Failed;
        let why = exec::tail_lines(&check.output, 15);
        append_note(&mut run.notes, why);
        return finish(ctx, run, clock).map(Some);
    }

    run.branch = Some(branch.clone());
    ws.keep_branch = true;
    drop(ws);

    // An agent that edits how it is verified or merged never gets auto-merged.
    let touched_policy = git::git(
        &repo,
        &["show", &format!("{branch}:{}", crate::manifest::FILE)],
    )
    .and_then(|text| Manifest::parse(&text))
    .map(|after| {
        toml::to_string(&after.commands).ok() != toml::to_string(&manifest.commands).ok()
            || toml::to_string(&after.maintain).ok() != toml::to_string(&manifest.maintain).ok()
    })
    .unwrap_or(true);
    if touched_policy && agent_ran {
        ui::warn("the change edits stew.toml's [commands] or [maintain]; leaving it for review");
        append_note(
            &mut run.notes,
            "The agent changed stew.toml's [commands] or [maintain] section. Check that before accepting.",
        );
    }
    let policy = &manifest.maintain;
    let wants_auto = policy.auto_merge || (policy.auto_merge_deps && !agent_ran);
    let can_auto = wants_auto
        && manifest.commands.test.is_some()
        && check.ran
        && !touched_policy
        && !escaped
        && !agent_errored
        && !missing_wish_report;
    if policy.auto_merge && manifest.commands.test.is_none() {
        ui::warn(
            "auto_merge is on but the package has no test command; leaving the change for review",
        );
    }
    if can_auto {
        match merge_into(&repo, &base, &branch, name) {
            Ok(()) => {
                run.outcome = Outcome::Merged;
                if let Ok(m) = Manifest::load(&repo) {
                    crate::commands::refresh_entry(ctx, name, &m);
                }
                ui::ok(format!("{name}: merged into {base}: {}", run.summary));
                let r = finish(ctx, run, clock)?;
                if ctx
                    .reg
                    .local(name)
                    .and_then(|l| l.installed.as_ref())
                    .is_some()
                    && let Err(e) = crate::commands::install_pkg(ctx, name)
                {
                    ui::warn(format!("reinstall failed: {e:#}"));
                }
                return Ok(Some(r));
            }
            Err(e) => ui::warn(format!(
                "couldn't merge automatically ({e:#}); leaving it for review"
            )),
        }
    }
    run.outcome = Outcome::Pending;
    let status_label = if check.ran {
        "verified"
    } else {
        "unverified: no build or test command"
    };
    ui::ok(format!("{name}: {} ({status_label})", run.summary));
    ui::note(format!(
        "review with `stew review {name}`, then `stew accept {name}` or `stew reject {name}`"
    ));
    finish(ctx, run, clock).map(Some)
}

/// HEAD plus the porcelain status of the owner's checkout: detects Git-visible
/// changes made outside the worktree.
fn checkout_fingerprint(repo: &Path) -> String {
    format!(
        "{}\n{}",
        git::head(repo).unwrap_or_default(),
        git::git(repo, &["status", "--porcelain", "--untracked-files=all"]).unwrap_or_default()
    )
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// HEAD, porcelain status, tracked diff, and untracked file hashes for a
/// worktree, used to detect whether an agent round modified files even if
/// `update_deps` dirtied the worktree beforehand.
fn worktree_fingerprint(wt: &Path) -> String {
    let mut fp = format!(
        "{}\n{}\n{}",
        git::head(wt).unwrap_or_default(),
        git::git(wt, &["status", "--porcelain", "--untracked-files=all"]).unwrap_or_default(),
        git::git(wt, &["diff", "HEAD"]).unwrap_or_default(),
    );
    for rel in untracked(wt) {
        if let Ok(bytes) = std::fs::read(wt.join(&rel)) {
            fp.push_str(&format!("\nU:{rel}:{}:{:016x}", bytes.len(), fnv1a64(&bytes)));
        }
    }
    fp
}

fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!(
            "{}…",
            s.chars().take(max - 1).collect::<String>().trim_end()
        )
    }
}

fn verify_description(m: &Manifest) -> String {
    let cmds: Vec<&str> = [&m.commands.build, &m.commands.test]
        .into_iter()
        .flatten()
        .map(|s| s.as_str())
        .collect();
    if cmds.is_empty() {
        "verify: no build or test command, so changes always wait for review".into()
    } else {
        format!("verifying: {}", cmds.join(" && "))
    }
}

fn finish(ctx: &mut Ctx, mut run: Run, clock: Instant) -> Result<Run> {
    run.seconds = clock.elapsed().as_secs();
    ctx.reg.save_run(&run)?;
    ctx.reg.commit(&format!(
        "stew: tend {} ({})",
        run.package,
        run.outcome.as_str()
    ))?;
    Ok(run)
}

/// Merges a verified branch into the owner's checkout, only if that checkout
/// is still on the branch the work started from.
pub fn merge_into(repo: &Path, base: &str, branch: &str, name: &str) -> Result<()> {
    let current = git::current_branch(repo).unwrap_or_default();
    if current != base {
        bail!("{name} is now on `{current}`, not `{base}`; check out `{base}` first");
    }
    git::merge(repo, branch, &format!("stew: merge {branch}"))?;
    git::delete_branch(repo, branch)?;
    Ok(())
}

fn run_agent(
    ctx: &Ctx,
    agent: &Agent,
    manifest: &Manifest,
    prompt: &str,
    wt: &Path,
    log: &Path,
    run_id: &str,
) -> Result<bool> {
    let prompt_file = ctx.paths.logs().join(format!("{run_id}.prompt.md"));
    std::fs::write(&prompt_file, prompt)?;
    let eco = manifest.package.ecosystem.as_deref().unwrap_or("other");
    let cmd = agent.command(prompt, &prompt_file, wt, &agents::allowed_tools(eco));
    let out = run_logged(
        cmd,
        &format!("[agent] {} (prompt: {})", agent.name, prompt_file.display()),
        log,
        Some(Duration::from_secs(ctx.config.agent_timeout_minutes * 60)),
    )?;
    if out.timed_out {
        ui::warn(format!("{} timed out", agent.name));
    }
    Ok(out.success)
}

fn read_report(wt: &Path) -> ReportRead {
    let path = wt.join(REPORT_FILE);
    let result = match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Report>(&text) {
            Ok(report) => ReportRead::Valid(report),
            Err(err) => ReportRead::Invalid(err.to_string()),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => ReportRead::Missing,
        Err(err) => ReportRead::Invalid(err.to_string()),
    };
    let _ = std::fs::remove_file(path);
    result
}

fn commit_message(name: &str, run: &Run, wishes: &[Wish]) -> String {
    let mut msg = format!("stew: {}\n\n", run.summary);
    if let Some(d) = &run.details {
        msg.push_str(&format!("{d}\n\n"));
    }
    msg.push_str(&format!("Package: {name}\n"));
    if let (Some(a), Some(m)) = (&run.agent, &run.model_key) {
        msg.push_str(&format!("Agent: {a} ({m})\n"));
    }
    for w in wishes {
        let state = if run.wishes_completed.contains(&w.id) {
            "done"
        } else {
            "attempted"
        };
        msg.push_str(&format!("Wish #{} ({state}): {}\n", w.id, w.title));
    }
    msg.push_str(&format!("Stew-Run: {}\n", run.id));
    msg
}

/// The brief handed to the agent.
pub fn brief(
    m: &Manifest,
    wishes: &[Wish],
    deps_updated: bool,
    failure: Option<&str>,
    audit: Option<&str>,
    round: u32,
) -> String {
    let p = &m.package;
    let mut b = String::new();
    b.push_str(&format!(
        "You are maintaining `{}`, a small app its owner had an AI agent build for personal use. \
         It is tracked by Perpetual Stew, which keeps such apps healthy and growing over time.\n\n",
        p.name
    ));
    if let Some(d) = &p.description {
        b.push_str(&format!("What it is: {d}\n\n"));
    }
    b.push_str("## Ground rules\n\n");
    b.push_str("- You are in a git worktree on a throwaway branch. Edit files in place. Do not commit, push, or switch branches: stew commits and the owner reviews.\n");
    b.push_str("- Keep the app working the way the owner is used to. Don't rename commands, move config files, or change defaults unless a task requires it.\n");
    b.push_str("- Keep changes focused. Don't add dependencies unless a task needs one.\n");
    let verify: Vec<&str> = [&m.commands.build, &m.commands.test]
        .into_iter()
        .flatten()
        .map(|s| s.as_str())
        .collect();
    if !verify.is_empty() {
        b.push_str(&format!(
            "- After you finish, stew will run `{}`. Your work is discarded if that fails, so run it yourself before finishing.\n",
            verify.join(" && ")
        ));
    }
    if let Some(n) = &m.maintain.notes {
        b.push_str(&format!("- The owner's standing instructions: {n}\n"));
    }
    b.push('\n');

    let mut task = 1;
    if let Some(f) = failure {
        if round > 1 {
            b.push_str(&format!(
                "## Task {task}: your previous attempt failed verification\n\n"
            ));
        } else if deps_updated {
            b.push_str(&format!(
                "## Task {task}: fix the build after a dependency update\n\n\
                 Dependencies were just updated with `{}`. Adapt the code to the new versions. \
                 Only pin an older version if a new release is actually broken, and say why in your report.\n\n",
                m.commands.update_deps.as_deref().unwrap_or("the update command")
            ));
        } else {
            b.push_str(&format!(
                "## Task {task}: the build is broken; fix it first\n\n"
            ));
        }
        b.push_str(&format!("```\n{f}\n```\n\n"));
        task += 1;
    }
    if let Some(a) = audit {
        b.push_str(&format!(
            "## Task {task}: security audit findings\n\n\
             The security audit reported the issues below. Fix them by upgrading or replacing the affected \
             dependencies, or by changing the code that uses them. If something can't be fixed safely, explain it in your report.\n\n\
             ```\n{a}\n```\n\n"
        ));
        task += 1;
    }
    if !wishes.is_empty() {
        b.push_str(&format!(
            "## Task {task}: features the owner asked for\n\n\
             Implement these, in order. Doing one well beats doing all of them badly. \
             Add or update tests where the project has them, and update the README if behavior changes.\n\n"
        ));
        for w in wishes {
            b.push_str(&format!(
                "- Wish #{} ({} priority): {}\n",
                w.id, w.priority, w.title
            ));
            if let Some(d) = &w.detail {
                for line in d.lines() {
                    b.push_str(&format!("  {line}\n"));
                }
            }
        }
        b.push('\n');
    }
    b.push_str(&format!(
        "## When you're done\n\n\
         Write `{REPORT_FILE}` in the project root (stew reads it and deletes it):\n\n\
         ```json\n{{\"completed_wishes\": [1], \"summary\": \"one sentence on what changed\", \"notes_for_owner\": \"anything the owner should know, or null\"}}\n```\n\n\
         List only wishes you fully implemented. If you couldn't finish one, leave it out and say why in notes_for_owner: \
         it will be retried later by a more capable model.\n"
    ));
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Priority;

    #[test]
    fn brief_mentions_everything_relevant() {
        let mut m = Manifest::new("emoji");
        m.commands.test = Some("cargo test".into());
        m.commands.update_deps = Some("cargo update".into());
        m.maintain.notes = Some("stay tiny".into());
        m.add_wish(
            "search by keyword",
            Some("like :smile:".into()),
            Priority::High,
        );
        let w = m.wishes.clone();
        let b = brief(&m, &w, true, Some("error[E0425]"), None, 1);
        assert!(b.contains("cargo update"));
        assert!(b.contains("error[E0425]"));
        assert!(b.contains("Wish #1 (high priority): search by keyword"));
        assert!(b.contains("  like :smile:"));
        assert!(b.contains("stay tiny"));
        assert!(b.contains(REPORT_FILE));
        assert!(b.contains("Task 2"));
    }
}
