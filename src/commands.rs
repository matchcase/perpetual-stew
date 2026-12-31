//! Command implementations. Each prints for humans, or JSON with `--json`.

use crate::app::Ctx;
use crate::config::{Config, Paths};
use crate::manifest::{self, Manifest, Priority, WishStatus};
use crate::registry::{self, Entry, Outcome, Registry, Run};
use crate::{Cmd, agents, ecosystem, git, hooks, mcp, schedule, sync, tend, ui};
use anyhow::{Context, Result, bail};
use chrono::{Local, Utc};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What bare `stew` does: the package list once set up, a welcome otherwise.
pub fn default_command() -> Cmd {
    let initialized = Paths::resolve()
        .map(|p| Registry::is_initialized(&p.registry()))
        .unwrap_or(false);
    if initialized {
        Cmd::List { category: None }
    } else {
        println!(
            "Perpetual Stew keeps the apps your agents built for you alive.\n\n\
             Get started:\n  \
             stew init                 set up on this device\n  \
             stew adopt <dir>          register an app\n  \
             stew wish <app> \"…\"       tell it what you want next\n  \
             stew tend <app>           update dependencies and grant wishes\n\n\
             `stew help` lists every command."
        );
        std::process::exit(0);
    }
}

pub fn dispatch(cmd: Cmd, json: bool) -> Result<()> {
    match cmd {
        Cmd::Init { remote } => init(remote, json),
        Cmd::Hook { action } => hooks::run(action, json),
        Cmd::Mcp => mcp::serve(),
        Cmd::Schedule { action } => schedule::run(action, json),
        Cmd::Feedback { text } => feedback(&text.join(" "), json),
        cmd => {
            let mut ctx = Ctx::load(json)?;
            if mutates(&cmd) {
                ensure_writable(&ctx)?;
            }
            run(&mut ctx, cmd)
        }
    }
}

/// Commands that write to the registry or a package.
fn mutates(cmd: &Cmd) -> bool {
    match cmd {
        Cmd::Wish {
            text,
            done,
            drop,
            defer,
            ..
        } => text.is_some() || done.is_some() || drop.is_some() || defer.is_some(),
        Cmd::Tend { dry_run, .. } => !dry_run,
        Cmd::Adopt { .. }
        | Cmd::New { .. }
        | Cmd::Tag { .. }
        | Cmd::Accept { .. }
        | Cmd::Reject { .. }
        | Cmd::Install { .. }
        | Cmd::Remove { .. }
        | Cmd::Sync { .. } => true,
        _ => false,
    }
}

/// Fails before anything is changed if the registry can't be written, which
/// is what happens inside most agent sandboxes. A half-applied command (wish
/// in stew.toml, registry not updated) is worse than none.
fn ensure_writable(ctx: &Ctx) -> Result<()> {
    if let Err(e) = ctx.reg.lock() {
        let args: Vec<String> = std::env::args()
            .skip(1)
            .map(|a| {
                if a.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_./,:=@".contains(c))
                {
                    a
                } else {
                    format!("'{}'", a.replace('\'', "'\\''"))
                }
            })
            .collect();
        bail!(
            "stew can't write to its registry at {} ({e}). Nothing was changed. \
             If this is an agent sandbox, run this outside it instead:\n  stew {}",
            ctx.reg.root.display(),
            args.join(" ")
        );
    }
    Ok(())
}

fn run(ctx: &mut Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Adopt {
            path,
            name,
            description,
            category,
            agent,
            model,
            force,
        } => adopt(ctx, path, name, description, category, agent, model, force),
        Cmd::New {
            name,
            dir,
            description,
            category,
        } => new(ctx, &name, dir, description, category),
        Cmd::List { category } => list(ctx, category),
        Cmd::Show { package } => show(ctx, &package),
        Cmd::Wish {
            package,
            text,
            detail,
            priority,
            later,
            done,
            drop,
            defer,
        } => wish(
            ctx, &package, text, detail, priority, later, done, drop, defer,
        ),
        Cmd::Wishes { package, all } => wishes(ctx, package.as_deref(), all),
        Cmd::Tag { package, changes } => tag(ctx, &package, &changes),
        Cmd::Tend {
            packages,
            all,
            due,
            deps_only,
            wishes_only,
            wish,
            agent,
            dry_run,
        } => {
            let opts = tend::Options {
                agent,
                deps: !wishes_only && wish.is_empty(),
                wishes: !deps_only,
                only_wishes: wish,
                dry_run,
            };
            tend_many(ctx, packages, all, due, &opts)
        }
        Cmd::Review { package, stat } => review(ctx, &package, stat),
        Cmd::Accept { package } => accept(ctx, &package),
        Cmd::Reject { package } => reject(ctx, &package),
        Cmd::Install { package } => install_pkg(ctx, &package),
        Cmd::Run { package, args } => run_pkg(ctx, &package, &args),
        Cmd::Path { package } => {
            println!("{}", ctx.reg.require_path(&package)?.display());
            Ok(())
        }
        Cmd::Log {
            package,
            full,
            limit,
        } => log(ctx, package, full, limit),
        Cmd::Remove { package } => remove(ctx, &package),
        Cmd::Sync { no_clone } => sync::sync(ctx, !no_clone),
        Cmd::Agents => list_agents(ctx),
        Cmd::Doctor => doctor(ctx),
        Cmd::Init { .. }
        | Cmd::Hook { .. }
        | Cmd::Mcp
        | Cmd::Schedule { .. }
        | Cmd::Feedback { .. }
        | Cmd::Completions { .. } => unreachable!(),
    }
}

// ---------------------------------------------------------------- feedback

fn feedback(text: &str, json: bool) -> Result<()> {
    let text = text.trim();
    if text.is_empty() {
        bail!("say what happened");
    }
    let paths = Paths::resolve()?;
    let config = Config::load(&paths.config_file)?;
    let message = format!("stew {}: {text}", env!("CARGO_PKG_VERSION"));
    let filed_to = match config.feedback_command.as_deref() {
        Some([program, args @ ..]) => {
            let out = Command::new(program)
                .args(args)
                .arg(&message)
                .stdin(std::process::Stdio::null())
                .output()
                .with_context(|| format!("running feedback_command `{program}`"))?;
            if !out.status.success() {
                bail!(
                    "feedback_command failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            program.clone()
        }
        _ => {
            let path = paths.data.join("feedback.md");
            std::fs::create_dir_all(&paths.data)?;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?;
            use std::io::Write;
            writeln!(
                f,
                "- [ ] {} - {message}",
                Local::now().format("%Y-%m-%d %H:%M")
            )?;
            path.display().to_string()
        }
    };
    if json {
        return ui::json(&json!({ "filed": true, "to": filed_to }));
    }
    ui::ok(format!("thanks, noted ({filed_to})"));
    Ok(())
}

// ---------------------------------------------------------------- init

fn init(remote: Option<String>, json: bool) -> Result<()> {
    let paths = Paths::resolve()?;
    let mut config = Config::load(&paths.config_file)?;
    let root = paths.registry();
    let fresh = !Registry::is_initialized(&root);

    if fresh {
        let mut joined = false;
        if let Some(url) = &remote {
            // Another device may have created the registry already: join it.
            std::fs::create_dir_all(root.parent().unwrap_or(&root))?;
            let cloned = Command::new("git")
                .args(["clone", "-q", url, &root.to_string_lossy()])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            joined = cloned && Registry::is_initialized(&root);
            if cloned && !joined {
                // An empty remote: initialize inside the clone.
                Registry::init(&root)?;
            } else if !cloned {
                let _ = std::fs::remove_dir_all(&root);
                Registry::init(&root)?;
                git::git(&root, &["remote", "add", "origin", url])?;
            }
        } else {
            Registry::init(&root)?;
        }
        if !json {
            if joined {
                ui::ok(format!(
                    "joined the existing registry at {}",
                    remote.as_deref().unwrap_or("")
                ));
            } else {
                ui::ok(format!("created the registry at {}", root.display()));
            }
        }
    } else if let Some(url) = &remote {
        if git::remote_url(&root).is_some() {
            git::git(&root, &["remote", "set-url", "origin", url])?;
        } else {
            git::git(&root, &["remote", "add", "origin", url])?;
        }
    }
    if remote.is_some() {
        config.sync.remote = remote.clone();
    }
    if !paths.config_file.exists() || remote.is_some() {
        config.save(&paths.config_file)?;
    }

    let reg = Registry::load(&root, &config.device(&paths.data))?;
    reg.commit(&format!("stew: register device {}", reg.device))?;

    if json {
        return ui::json(&json!({
            "registry": root,
            "config": paths.config_file,
            "device": reg.device,
            "remote": config.sync.remote,
        }));
    }
    if !fresh && remote.is_none() {
        ui::ok("stew is already set up");
    }
    ui::note(format!("device: {}", reg.device));
    ui::note(format!("config: {}", paths.config_file.display()));
    if config.sync.remote.is_some() {
        let mut ctx = Ctx::load(false)?;
        if let Err(e) = sync::sync(&mut ctx, true) {
            ui::warn(format!("first sync failed: {e:#}"));
        }
    } else {
        ui::note("to sync across devices: `stew init --remote <git url of a private repo>`");
    }
    match agents::pick(&config, None, None) {
        Ok(a) => ui::note(format!(
            "default agent: {} (change with default_agent in config)",
            a.name
        )),
        Err(e) => ui::warn(e),
    }
    println!();
    println!(
        "Next: `stew adopt <dir>` to register an app, and `stew hook install` so your agents know about stew."
    );
    Ok(())
}

// ---------------------------------------------------------------- adopt / new

fn register(ctx: &mut Ctx, dir: &Path, m: &Manifest) -> Result<Entry> {
    let name = &m.package.name;
    if let Some(existing) = ctx.reg.path(name)
        && existing.canonicalize()? != dir.canonicalize()?
    {
        bail!(
            "a package named `{name}` is already registered at {}. Pick another name with --name",
            existing.display()
        );
    }
    let entry = Entry {
        name: name.clone(),
        remote: git::remote_url(dir),
        description: m.package.description.clone(),
        categories: m.package.categories.clone(),
        added: ctx
            .reg
            .get(name)
            .map(|e| e.added)
            .unwrap_or_else(|| Local::now().date_naive()),
        origin: ctx
            .reg
            .get(name)
            .map(|e| e.origin.clone())
            .unwrap_or_else(|| ctx.reg.device.clone()),
        open_wishes: m.open_wishes().cloned().collect(),
    };
    ctx.reg.upsert(entry.clone());
    ctx.reg.set_local(name, dir.canonicalize()?);
    ctx.reg.commit(&format!("stew: adopt {name}"))?;
    Ok(entry)
}

const DEFAULT_GITIGNORE: &str = "\
# Added by `stew adopt`. Build output, dependencies and secrets stay out of git.
target/
node_modules/
.venv/
venv/
__pycache__/
*.pyc
.pytest_cache/
.DS_Store
.env
.env.*
*.pem
*.key
";

/// Most personal apps have a few dozen files. A first commit far bigger than
/// this almost always means the wrong directory.
const MAX_FIRST_COMMIT_FILES: usize = 1500;

/// Makes sure `dir` is the root of its own git repository, creating one if
/// needed. Returns true if it created one.
fn prepare_repo(dir: &Path, force: bool) -> Result<bool> {
    let home = directories::BaseDirs::new().and_then(|b| b.home_dir().canonicalize().ok());
    if dir.parent().is_none() || Some(dir) == home.as_deref() {
        bail!(
            "refusing to adopt {}: point stew at the app's own directory",
            dir.display()
        );
    }
    if git::is_repo(dir) {
        let top =
            PathBuf::from(git::git(dir, &["rev-parse", "--show-toplevel"])?).canonicalize()?;
        if top != dir {
            bail!(
                "{} is inside the git repository at {}. stew manages whole repositories: \
                 adopt that repository (`stew adopt {}`), or move the app out of it so it can have its own",
                dir.display(),
                top.display(),
                top.display()
            );
        }
        return Ok(false);
    }
    let wrote_ignore = !dir.join(".gitignore").exists();
    if wrote_ignore {
        std::fs::write(dir.join(".gitignore"), DEFAULT_GITIGNORE)?;
    }
    git::init(dir)?;
    let files = git::git(dir, &["add", "-A", "--dry-run"])
        .map(|s| s.lines().count())
        .unwrap_or(0);
    if files > MAX_FIRST_COMMIT_FILES && !force {
        let _ = std::fs::remove_dir_all(dir.join(".git"));
        if wrote_ignore {
            let _ = std::fs::remove_file(dir.join(".gitignore"));
        }
        bail!(
            "{} has {files} files to commit, which is a lot for one app. Check it's the right directory, \
             add a .gitignore for build output, or pass --force",
            dir.display()
        );
    }
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn adopt(
    ctx: &mut Ctx,
    path: Option<PathBuf>,
    name: Option<String>,
    description: Option<String>,
    categories: Vec<String>,
    agent: Option<String>,
    model: Option<String>,
    force: bool,
) -> Result<()> {
    let dir = path.unwrap_or_else(|| PathBuf::from("."));
    let dir = dir
        .canonicalize()
        .with_context(|| format!("{} doesn't exist", dir.display()))?;
    if dir.is_file() {
        bail!(
            "{} is a file. A stew package is a directory: move it into its own folder \
             (e.g. ~/apps/<name>/) and adopt that",
            dir.display()
        );
    }
    if !dir.is_dir() {
        bail!("{} is not a directory", dir.display());
    }
    if dir.starts_with(ctx.paths.data.canonicalize().unwrap_or_default()) {
        bail!("that's inside stew's own data directory");
    }
    let created_repo = prepare_repo(&dir, force)?;
    let tmp = std::env::temp_dir().canonicalize().unwrap_or_default();
    let temporary = dir.starts_with(&tmp) || dir.starts_with("/tmp") || dir.starts_with("/var/tmp");

    let detected = ecosystem::detect(&dir);
    let existed = Manifest::exists(&dir);
    let mut m = if existed {
        let m = Manifest::load(&dir)?;
        if let Some(n) = &name
            && *n != m.package.name
        {
            bail!(
                "{} already names this package `{}`",
                manifest::FILE,
                m.package.name
            );
        }
        m
    } else {
        let name = match name {
            Some(n) => n,
            None => manifest::slugify(&dir.file_name().unwrap_or_default().to_string_lossy()),
        };
        manifest::validate_name(&name)?;
        let mut m = Manifest::new(&name);
        m.package.ecosystem = Some(detected.ecosystem.to_string());
        m.commands = detected.commands.clone();
        m
    };
    if description.is_some() {
        m.package.description = description;
    }
    for c in categories {
        let c = c.trim().to_lowercase();
        if !c.is_empty() && !m.package.categories.contains(&c) {
            m.package.categories.push(c);
        }
    }
    if agent.is_some() || model.is_some() {
        let o = m.package.origin.get_or_insert_with(Default::default);
        if agent.is_some() {
            o.agent = agent;
        }
        if model.is_some() {
            o.model = model;
        }
    }
    m.save(&dir)?;
    if created_repo {
        git::commit(&dir, "Initial commit (via stew adopt)", None)?;
    } else {
        git::commit(&dir, "stew: add stew.toml", Some(&[manifest::FILE]))?;
    }
    let entry = register(ctx, &dir, &m)?;

    let mut warnings: Vec<String> = vec![];
    if temporary {
        warnings.push(format!(
            "{} is in a temporary directory that may be wiped. Move it somewhere permanent and run `stew adopt` there",
            dir.display()
        ));
    }
    if m.commands.test.is_none() {
        warnings.push("no test command: changes will always wait for your review".into());
    }
    if entry.remote.is_none() {
        warnings.push("no git remote: this package won't reach your other devices until you add one (`git remote add origin …`)".into());
    }
    if ctx.json {
        return ui::json(
            &json!({ "package": entry, "path": dir, "manifest": m, "warnings": warnings }),
        );
    }
    ui::ok(format!(
        "{} {} ({})",
        if existed { "updated" } else { "adopted" },
        ui::bold(&m.package.name),
        dir.display()
    ));
    if created_repo {
        ui::note("initialized a git repository and committed the current files");
    }
    if !existed {
        ui::note(format!("detected: {}", detected.ecosystem));
        let c = &m.commands;
        for (k, v) in [
            ("build", &c.build),
            ("test", &c.test),
            ("install", &c.install),
            ("update", &c.update_deps),
            ("audit", &c.audit),
        ] {
            if let Some(v) = v {
                ui::note(format!("  {k:<8}{v}"));
            }
        }
        ui::note(format!(
            "edit {} to change these",
            dir.join(manifest::FILE).display()
        ));
    }
    for w in &warnings {
        ui::warn(w);
    }
    println!("Add ideas with `stew wish {} \"…\"`.", m.package.name);
    Ok(())
}

fn new(
    ctx: &mut Ctx,
    name: &str,
    dir: Option<PathBuf>,
    description: Option<String>,
    categories: Vec<String>,
) -> Result<()> {
    manifest::validate_name(name)?;
    if ctx.reg.get(name).is_some() {
        bail!("`{name}` is already registered");
    }
    let parent = dir.unwrap_or_else(|| ctx.config.packages_dir());
    let path = parent.join(name);
    if path.exists() && std::fs::read_dir(&path)?.next().is_some() {
        bail!("{} already exists and isn't empty", path.display());
    }
    std::fs::create_dir_all(&path)?;
    git::init(&path)?;
    let mut m = Manifest::new(name);
    m.package.description = description.clone();
    m.package.categories = categories.iter().map(|c| c.trim().to_lowercase()).collect();
    m.save(&path)?;
    std::fs::write(
        path.join("README.md"),
        format!("# {name}\n\n{}\n", description.as_deref().unwrap_or("")),
    )?;
    git::commit(&path, "stew: new package", None)?;
    let entry = register(ctx, &path, &m)?;
    if ctx.json {
        return ui::json(&json!({ "package": entry, "path": path }));
    }
    ui::ok(format!("created {} at {}", ui::bold(name), path.display()));
    println!(
        "Describe what it should do, and an agent will build it:\n  stew wish {name} \"…\" && stew tend {name}"
    );
    Ok(())
}

// ---------------------------------------------------------------- list / show

#[derive(serde::Serialize)]
struct Row {
    name: String,
    status: &'static str,
    description: Option<String>,
    categories: Vec<String>,
    open_wishes: Option<usize>,
    last_tended: Option<chrono::DateTime<Utc>>,
    path: Option<PathBuf>,
    remote: Option<String>,
}

fn is_due(m: &Manifest, last: Option<&Run>) -> bool {
    match (m.schedule_days(), last) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(days), Some(r)) => (Utc::now() - r.started).num_days() >= days,
    }
}

fn status_of(ctx: &Ctx, e: &Entry) -> (&'static str, Option<Manifest>, Option<Run>) {
    let last = ctx.reg.last_run(&e.name);
    let Some(path) = ctx.reg.path(&e.name) else {
        let status = if ctx.reg.local(&e.name).is_some() {
            "missing"
        } else {
            "elsewhere"
        };
        return (status, None, last);
    };
    let Ok(m) = Manifest::load(&path) else {
        return ("broken", None, last);
    };
    let status = if ctx.reg.pending_run(&e.name).is_some() {
        "review"
    } else {
        match last.as_ref().map(|r| r.outcome) {
            Some(Outcome::Failed) => "failed",
            Some(Outcome::AgentError) => "agent error",
            _ if is_due(&m, last.as_ref()) => "due",
            _ => "ok",
        }
    };
    (status, Some(m), last)
}

/// Updates the registry's cached copy of a package's manifest data.
pub fn refresh_entry(ctx: &mut Ctx, name: &str, m: &Manifest) {
    if let Some(e) = ctx.reg.get(name).cloned() {
        let path = ctx.reg.path(name);
        ctx.reg.upsert(Entry {
            description: m.package.description.clone(),
            categories: m.package.categories.clone(),
            open_wishes: m.open_wishes().cloned().collect(),
            remote: path
                .as_deref()
                .and_then(git::remote_url)
                .or(e.remote.clone()),
            ..e
        });
    }
}

#[derive(serde::Serialize)]
struct WishView {
    package: String,
    #[serde(flatten)]
    wish: manifest::Wish,
    /// open, waiting (a model tried and it waits for a newer one), done or dropped.
    state: &'static str,
    tried_by: Vec<String>,
}

/// A package's wishes with their state. Reads the checkout when it can,
/// otherwise the registry's copy (open wishes only). The bool says whether
/// the cache was used.
fn wish_views(ctx: &Ctx, name: &str, all: bool) -> Result<(Vec<WishView>, bool)> {
    let entry = ctx.reg.require(name)?;
    let (list, cached) = match ctx.reg.path(name).map(|p| Manifest::load(&p)) {
        Some(Ok(m)) => (m.wishes, false),
        Some(Err(e)) => return Err(e),
        None => (entry.open_wishes.clone(), true),
    };
    let runs = ctx.reg.runs(name);
    Ok((
        list.into_iter()
            .filter(|w| all || w.status == WishStatus::Open)
            .map(|w| {
                let mut tried_by: Vec<String> = runs
                    .iter()
                    .filter(|r| r.spent_wishes().contains(&w.id))
                    .filter_map(|r| r.model_key.clone())
                    .collect();
                tried_by.dedup();
                let state = match w.status {
                    WishStatus::Open if tried_by.is_empty() => "open",
                    WishStatus::Open => "waiting",
                    WishStatus::Done => "done",
                    WishStatus::Dropped => "dropped",
                };
                WishView {
                    package: name.to_string(),
                    wish: w,
                    state,
                    tried_by,
                }
            })
            .collect(),
        cached,
    ))
}

fn list(ctx: &Ctx, category: Option<String>) -> Result<()> {
    let category = category.map(|c| c.to_lowercase());
    let mut rows = vec![];
    for e in ctx.reg.entries() {
        let (status, m, last) = status_of(ctx, e);
        let categories = m
            .as_ref()
            .map(|m| m.package.categories.clone())
            .unwrap_or_else(|| e.categories.clone());
        if let Some(c) = &category
            && !categories.contains(c)
        {
            continue;
        }
        rows.push(Row {
            name: e.name.clone(),
            status,
            description: m
                .as_ref()
                .and_then(|m| m.package.description.clone())
                .or_else(|| e.description.clone()),
            categories,
            open_wishes: Some(
                m.as_ref()
                    .map(|m| m.open_wishes().count())
                    .unwrap_or(e.open_wishes.len()),
            ),
            last_tended: last.map(|r| r.started),
            path: ctx.reg.path(&e.name),
            remote: e.remote.clone(),
        });
    }
    if ctx.json {
        return ui::json(&rows);
    }
    if rows.is_empty() {
        if category.is_some() {
            println!("No packages in that category.");
        } else {
            println!("No packages yet. Register one with `stew adopt <dir>`.");
        }
        return Ok(());
    }
    let table: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            vec![
                r.name.clone(),
                r.status.to_string(),
                r.open_wishes
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "-".into()),
                r.last_tended.map(ui::ago).unwrap_or_else(|| "never".into()),
                r.categories.join(","),
                r.description.clone().unwrap_or_default(),
            ]
        })
        .collect();
    ui::table(
        &[
            "PACKAGE",
            "STATUS",
            "WISHES",
            "TENDED",
            "CATEGORIES",
            "DESCRIPTION",
        ],
        &table,
        Some(1),
    );
    let reviews = rows.iter().filter(|r| r.status == "review").count();
    if reviews > 0 {
        println!(
            "\n{reviews} change{} waiting for review: `stew review <package>`",
            if reviews == 1 { "" } else { "s" }
        );
    }
    Ok(())
}

fn show(ctx: &Ctx, name: &str) -> Result<()> {
    let e = ctx.reg.require(name)?;
    let (status, m, _) = status_of(ctx, e);
    // Deferral markers aren't runs; they show up as wish states instead.
    let runs: Vec<Run> = ctx
        .reg
        .runs(name)
        .into_iter()
        .filter(|r| r.outcome != Outcome::Deferred)
        .collect();
    let (wishes, _) = wish_views(ctx, name, false)?;
    if ctx.json {
        return ui::json(&json!({
            "entry": e,
            "status": status,
            "path": ctx.reg.path(name),
            "manifest": m,
            "wishes": wishes,
            "runs": runs.iter().rev().take(10).collect::<Vec<_>>(),
        }));
    }
    ui::heading(format!("{}  {}", e.name, ui::status(status, 0)));
    if let Some(d) = m
        .as_ref()
        .and_then(|m| m.package.description.clone())
        .or(e.description.clone())
    {
        println!("{d}");
    }
    println!();
    let kv = |k: &str, v: String| println!("  {}  {v}", ui::dim(&format!("{k:<11}")));
    match ctx.reg.path(name) {
        Some(p) => kv("path", p.display().to_string()),
        None => kv("path", "not on this device (stew sync)".into()),
    }
    kv("remote", e.remote.clone().unwrap_or_else(|| "none".into()));
    kv("added", format!("{} on {}", e.added, e.origin));
    if let Some(m) = &m {
        if !m.package.categories.is_empty() {
            kv("categories", m.package.categories.join(", "));
        }
        if let Some(o) = &m.package.origin {
            let by = [o.agent.clone(), o.model.clone()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" / ");
            if !by.is_empty() {
                kv("built by", by);
            }
        }
        kv(
            "ecosystem",
            m.package.ecosystem.clone().unwrap_or_else(|| "?".into()),
        );
        kv(
            "schedule",
            format!(
                "{}{}{}",
                m.maintain.schedule,
                if m.maintain.auto_merge {
                    ", auto-merge"
                } else {
                    ", review changes"
                },
                m.maintain
                    .agent
                    .as_ref()
                    .map(|a| format!(", agent {a}"))
                    .unwrap_or_default()
            ),
        );
        if let Some(i) = ctx.reg.local(name).and_then(|l| l.installed.clone()) {
            kv(
                "installed",
                format!("{} ({})", &i.commit[..i.commit.len().min(8)], ui::ago(i.at)),
            );
        }
    }
    if !wishes.is_empty() {
        println!();
        ui::heading(format!("Wishes ({} open)", wishes.len()));
        for v in &wishes {
            let waiting = if v.state == "waiting" {
                "  (waiting for a newer model)"
            } else {
                ""
            };
            println!(
                "  #{:<3} {:<7} {}{}",
                v.wish.id,
                v.wish.priority.to_string(),
                v.wish.title,
                ui::dim(waiting)
            );
        }
    }
    if !runs.is_empty() {
        println!();
        ui::heading("Recent runs");
        for r in runs.iter().rev().take(5) {
            println!(
                "  {:<10} {}  {}",
                ui::ago(r.started),
                ui::status(r.outcome.as_str(), 10),
                r.summary
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- wishes & tags

fn load_local(ctx: &Ctx, name: &str) -> Result<(PathBuf, Manifest)> {
    let path = ctx.reg.require_path(name)?;
    let m = Manifest::load(&path)?;
    Ok((path, m))
}

/// Saves and commits a package's manifest, and refreshes the registry's copy.
fn save_manifest(
    ctx: &mut Ctx,
    name: &str,
    path: &Path,
    m: &Manifest,
    message: &str,
) -> Result<()> {
    m.save(path)?;
    if git::is_repo(path) {
        git::commit(path, message, Some(&[manifest::FILE]))?;
    }
    refresh_entry(ctx, name, m);
    ctx.reg.commit(&format!("stew: update {name}"))?;
    Ok(())
}

/// Records that `ids` should wait for a model other than the current one.
fn defer_wishes(ctx: &mut Ctx, name: &str, m: &Manifest, ids: Vec<u32>) -> Result<String> {
    let agent = agents::pick(&ctx.config, None, m.maintain.agent.as_deref())?;
    let key = agent.model_key();
    let run = Run {
        id: registry::new_run_id(&ctx.reg.device),
        package: name.to_string(),
        device: ctx.reg.device.clone(),
        started: Utc::now(),
        seconds: 0,
        outcome: Outcome::Deferred,
        agent: Some(agent.name.clone()),
        model_key: Some(key.clone()),
        branch: None,
        base: None,
        deps_updated: false,
        wishes_attempted: ids,
        wishes_completed: vec![],
        summary: "deferred to a future model".into(),
        details: None,
        notes: None,
    };
    ctx.reg.save_run(&run)?;
    ctx.reg.commit(&format!("stew: defer wishes in {name}"))?;
    Ok(key)
}

#[allow(clippy::too_many_arguments)]
fn wish(
    ctx: &mut Ctx,
    name: &str,
    text: Option<String>,
    detail: Option<String>,
    priority: Priority,
    later: bool,
    done: Option<u32>,
    drop: Option<u32>,
    defer: Option<u32>,
) -> Result<()> {
    let (path, mut m) = load_local(ctx, name)?;
    if let Some(id) = done.or(drop) {
        let status = if done.is_some() {
            WishStatus::Done
        } else {
            WishStatus::Dropped
        };
        let w = m.wish_mut(id)?;
        w.status = status;
        w.closed = Some(Local::now().date_naive());
        let title = w.title.clone();
        let verb = if done.is_some() { "done" } else { "dropped" };
        save_manifest(ctx, name, &path, &m, &format!("stew: wish #{id} {verb}"))?;
        if ctx.json {
            return ui::json(&json!({ "id": id, "status": verb }));
        }
        ui::ok(format!("#{id} {title}: {verb}"));
        return Ok(());
    }
    if let Some(id) = defer {
        m.wish_mut(id)?;
        let key = defer_wishes(ctx, name, &m, vec![id])?;
        if ctx.json {
            return ui::json(&json!({ "id": id, "deferred_past": key }));
        }
        ui::ok(format!("#{id} will wait for a model newer than {key}"));
        return Ok(());
    }
    let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
        return wishes(ctx, Some(name), false);
    };
    let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    if let Some(w) = m.open_wishes().find(|w| same(&w.title, &text)) {
        if ctx.json {
            return ui::json(&json!({ "package": name, "id": w.id, "already_existed": true }));
        }
        ui::ok(format!("{name} already has this wish (#{})", w.id));
        return Ok(());
    }
    let id = m.add_wish(&text, detail, priority);
    save_manifest(
        ctx,
        name,
        &path,
        &m,
        &format!("stew: wish #{id}: {}", text.trim()),
    )?;
    let deferred = if later {
        Some(defer_wishes(ctx, name, &m, vec![id])?)
    } else {
        None
    };
    if ctx.json {
        return ui::json(&json!({ "package": name, "id": id, "deferred_past": deferred }));
    }
    ui::ok(format!("wish #{id} added to {name}"));
    if let Some(k) = deferred {
        ui::note(format!("it will wait for a model newer than {k}"));
    } else {
        ui::note(format!(
            "`stew tend {name}` to work on it now, or let the schedule get to it"
        ));
    }
    Ok(())
}

fn wishes(ctx: &Ctx, name: Option<&str>, all: bool) -> Result<()> {
    let names: Vec<String> = match name {
        Some(n) => vec![n.to_string()],
        None => ctx.reg.entries().iter().map(|e| e.name.clone()).collect(),
    };
    let mut views = vec![];
    let mut cached_from = vec![];
    for n in &names {
        let (v, cached) = wish_views(ctx, n, all)?;
        if cached && !v.is_empty() {
            cached_from.push(n.clone());
        }
        views.extend(v);
    }
    if ctx.json {
        return ui::json(&views);
    }
    if views.is_empty() {
        match name {
            Some(n) => println!(
                "No {}wishes for {n}. Add one with `stew wish {n} \"…\"`.",
                if all { "" } else { "open " }
            ),
            None => println!("No {}wishes yet.", if all { "" } else { "open " }),
        }
        return Ok(());
    }
    let rows: Vec<Vec<String>> = views
        .iter()
        .map(|v| {
            let state = if v.state == "waiting" {
                format!("waiting (tried by {})", v.tried_by.join(", "))
            } else {
                v.state.to_string()
            };
            let mut row = vec![
                format!("#{}", v.wish.id),
                v.wish.priority.to_string(),
                state,
                v.wish.title.clone(),
            ];
            if name.is_none() {
                row.insert(0, v.package.clone());
            }
            row
        })
        .collect();
    if name.is_none() {
        ui::table(&["PACKAGE", "ID", "PRIORITY", "STATE", "WISH"], &rows, None);
    } else {
        ui::table(&["ID", "PRIORITY", "STATE", "WISH"], &rows, None);
    }
    if !cached_from.is_empty() {
        ui::note(format!(
            "{} isn't readable here; showing the registry's copy of its open wishes",
            cached_from.join(", ")
        ));
    }
    Ok(())
}

fn tag(ctx: &mut Ctx, name: &str, changes: &[String]) -> Result<()> {
    let (path, mut m) = load_local(ctx, name)?;
    for c in changes {
        let (remove, cat) = match c.chars().next() {
            Some('-') => (true, &c[1..]),
            Some('+') => (false, &c[1..]),
            _ => (false, c.as_str()),
        };
        let cat = cat.trim().to_lowercase();
        if cat.is_empty() {
            continue;
        }
        m.package.categories.retain(|x| *x != cat);
        if !remove {
            m.package.categories.push(cat);
        }
    }
    m.package.categories.sort();
    save_manifest(ctx, name, &path, &m, "stew: update categories")?;
    if ctx.json {
        return ui::json(&m.package.categories);
    }
    ui::ok(format!(
        "{name}: {}",
        if m.package.categories.is_empty() {
            "no categories".into()
        } else {
            m.package.categories.join(", ")
        }
    ));
    Ok(())
}

// ---------------------------------------------------------------- tend

fn tend_many(
    ctx: &mut Ctx,
    packages: Vec<String>,
    all: bool,
    due: bool,
    opts: &tend::Options,
) -> Result<()> {
    if due && !ctx.config.maintainer {
        ui::note("this device isn't a maintainer (maintainer = false in config); skipping");
        return Ok(());
    }
    if due
        && ctx.config.sync.remote.is_some()
        && let Err(e) = sync::sync(ctx, true)
    {
        ui::warn(format!("sync before tending failed: {e:#}"));
    }
    let names: Vec<String> = if all || due {
        ctx.reg
            .entries()
            .iter()
            .filter(|e| ctx.reg.path(&e.name).is_some())
            .filter(|e| {
                !due || {
                    let (status, m, last) = status_of(ctx, e);
                    status != "review" && m.is_some_and(|m| is_due(&m, last.as_ref()))
                }
            })
            .map(|e| e.name.clone())
            .collect()
    } else if packages.is_empty() {
        let here = std::env::current_dir()?;
        match ctx.reg.name_at(&here) {
            Some(n) => vec![n],
            None => bail!("name a package, or use --all / --due"),
        }
    } else {
        packages
    };
    if names.is_empty() {
        if !ctx.json {
            ui::note("nothing is due");
        }
        return if ctx.json {
            ui::json(&Vec::<Run>::new())
        } else {
            Ok(())
        };
    }
    let mut results = vec![];
    let mut errors = 0;
    for (i, name) in names.iter().enumerate() {
        if i > 0 && !ctx.json {
            println!();
        }
        match tend::tend(ctx, name, opts) {
            Ok(Some(run)) => results.push(run),
            Ok(None) => {}
            Err(e) => {
                errors += 1;
                ui::fail(format!("{name}: {e:#}"));
            }
        }
    }
    if due
        && ctx.config.sync.remote.is_some()
        && let Err(e) = sync::sync(ctx, false)
    {
        ui::warn(format!("sync after tending failed: {e:#}"));
    }
    let pending: Vec<&str> = results
        .iter()
        .filter(|r| r.outcome == Outcome::Pending)
        .map(|r| r.package.as_str())
        .collect();
    if due && !pending.is_empty() {
        notify(
            "Perpetual Stew",
            &format!(
                "Ready for review: {}. Run `stew review`.",
                pending.join(", ")
            ),
        );
    }
    if ctx.json {
        ui::json(&results)?;
    } else if names.len() > 1 {
        println!();
        ui::heading("Summary");
        for r in &results {
            println!(
                "  {:<24} {}  {}",
                r.package,
                ui::status(r.outcome.as_str(), 10),
                r.summary
            );
        }
    }
    if errors > 0 && names.len() == errors {
        bail!("tending failed");
    }
    Ok(())
}

/// Best-effort desktop notification.
fn notify(title: &str, body: &str) {
    if cfg!(target_os = "macos") {
        let script = format!("display notification {:?} with title {:?}", body, title);
        let _ = Command::new("osascript").args(["-e", &script]).status();
    } else if which::which("notify-send").is_ok() {
        let _ = Command::new("notify-send")
            .args(["--app-name=Perpetual Stew", title, body])
            .status();
    }
}

// ---------------------------------------------------------------- review

fn pending(ctx: &Ctx, name: &str) -> Result<(PathBuf, Run, String, String)> {
    let path = ctx.reg.require_path(name)?;
    let run = ctx
        .reg
        .pending_run(name)
        .with_context(|| format!("`{name}` has no change waiting for review"))?;
    let branch = run.branch.clone().context("pending run has no branch")?;
    let base = run.base.clone().unwrap_or_else(|| "HEAD".into());
    if !git::branch_exists(&path, &branch) {
        bail!(
            "branch {branch} is gone from {}. Run `stew reject {name}` to clear the review",
            path.display()
        );
    }
    Ok((path, run, branch, base))
}

fn review(ctx: &Ctx, name: &str, stat: bool) -> Result<()> {
    let (path, run, branch, base) = pending(ctx, name)?;
    let range = format!("{base}...{branch}");
    if ctx.json {
        let diff = git::git(&path, &["diff", &range])?;
        return ui::json(&json!({ "run": run, "diff": diff }));
    }
    ui::heading(format!("{name}: {}", run.summary));
    ui::note(format!(
        "{} · {} · branch {branch}",
        ui::ago(run.started),
        run.model_key.as_deref().unwrap_or("no agent")
    ));
    if let Some(d) = &run.details {
        println!("\n{d}");
    }
    if let Some(n) = &run.notes {
        println!("\nNotes from the agent:\n{n}");
    }
    println!();
    let _ = Command::new("git")
        .current_dir(&path)
        .args(["--no-pager", "diff", "--stat", &range])
        .status();
    if !stat {
        let _ = Command::new("git")
            .current_dir(&path)
            .args(["diff", &range])
            .status();
    }
    println!("\n`stew accept {name}` to merge, `stew reject {name}` to discard.");
    Ok(())
}

fn update_run(ctx: &mut Ctx, mut run: Run, outcome: Outcome) -> Result<()> {
    run.outcome = outcome;
    ctx.reg.save_run(&run)?;
    ctx.reg
        .commit(&format!("stew: {} {}", outcome.as_str(), run.package))?;
    Ok(())
}

fn accept(ctx: &mut Ctx, name: &str) -> Result<()> {
    let (path, run, branch, base) = pending(ctx, name)?;
    tend::merge_into(&path, &base, &branch, name)?;
    let summary = run.summary.clone();
    if let Ok(m) = Manifest::load(&path) {
        refresh_entry(ctx, name, &m);
    }
    update_run(ctx, run, Outcome::Merged)?;
    if ctx.json {
        return ui::json(&json!({ "package": name, "merged": true }));
    }
    ui::ok(format!("{name}: merged into {base}: {summary}"));
    if ctx
        .reg
        .local(name)
        .and_then(|l| l.installed.as_ref())
        .is_some()
    {
        install_pkg(ctx, name)?;
    } else {
        ui::note(format!(
            "`stew install {name}` to install it on this device"
        ));
    }
    Ok(())
}

fn reject(ctx: &mut Ctx, name: &str) -> Result<()> {
    let path = ctx.reg.require_path(name)?;
    let run = ctx
        .reg
        .pending_run(name)
        .with_context(|| format!("`{name}` has no change waiting for review"))?;
    if let Some(b) = &run.branch
        && git::branch_exists(&path, b)
    {
        git::delete_branch(&path, b)?;
    }
    let tried = run.wishes_attempted.clone();
    let model = run.model_key.clone();
    update_run(ctx, run, Outcome::Rejected)?;
    if ctx.json {
        return ui::json(&json!({ "package": name, "rejected": true }));
    }
    ui::ok(format!("{name}: change discarded"));
    if !tried.is_empty() {
        ui::note(format!(
            "those wishes will wait for a model other than {}",
            model.unwrap_or_default()
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- install / run

pub fn install_pkg(ctx: &mut Ctx, name: &str) -> Result<()> {
    let (path, m) = load_local(ctx, name)?;
    let cmd = m.commands.install.clone().with_context(|| {
        format!("`{name}` has no install command. Set commands.install in its stew.toml")
    })?;
    if !ctx.json {
        ui::step(format!("installing {name}: {cmd}"));
    }
    let status = crate::exec::shell(&cmd, &path)
        .stdout(if ctx.json {
            std::process::Stdio::null()
        } else {
            std::process::Stdio::inherit()
        })
        .status()?;
    if !status.success() {
        bail!("`{cmd}` failed");
    }
    let commit = git::head(&path).unwrap_or_default();
    if let Some(l) = ctx.reg.local_mut(name) {
        l.installed = Some(registry::Installed {
            commit: commit.clone(),
            at: Utc::now(),
        });
    }
    ctx.reg
        .commit(&format!("stew: install {name} on {}", ctx.reg.device))?;
    if ctx.json {
        return ui::json(&json!({ "package": name, "commit": commit }));
    }
    ui::ok(format!(
        "installed {name} at {}",
        git::short(&path, &commit)
    ));
    Ok(())
}

fn run_pkg(ctx: &Ctx, name: &str, args: &[String]) -> Result<()> {
    let (path, m) = load_local(ctx, name)?;
    let cmd = m.commands.run.clone().with_context(|| {
        format!("`{name}` has no run command. Set commands.run in its stew.toml")
    })?;
    // Arguments go through "$@" so they're never re-parsed by the shell.
    let status = Command::new("sh")
        .arg("-c")
        .arg(format!("{cmd} \"$@\""))
        .arg(name)
        .args(args)
        .current_dir(&path)
        .status()?;
    std::process::exit(status.code().unwrap_or(1));
}

// ---------------------------------------------------------------- log / remove

fn log(ctx: &Ctx, package: Option<String>, full: bool, limit: usize) -> Result<()> {
    let mut runs: Vec<Run> = match &package {
        Some(p) => {
            ctx.reg.require(p)?;
            ctx.reg.runs(p)
        }
        None => ctx
            .reg
            .entries()
            .iter()
            .flat_map(|e| ctx.reg.runs(&e.name))
            .collect(),
    };
    runs.retain(|r| r.outcome != Outcome::Deferred);
    runs.sort_by_key(|r| std::cmp::Reverse(r.started));
    if full {
        let r = runs.first().context("no runs yet")?;
        let path = ctx.paths.logs().join(format!("{}.log", r.id));
        let text = std::fs::read_to_string(&path).with_context(|| {
            format!(
                "the log for {} isn't on this device (it ran on {})",
                r.id, r.device
            )
        })?;
        print!("{text}");
        return Ok(());
    }
    runs.truncate(limit);
    if ctx.json {
        return ui::json(&runs);
    }
    if runs.is_empty() {
        println!("No runs yet. `stew tend <package>` starts one.");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = runs
        .iter()
        .map(|r| {
            vec![
                ui::ago(r.started),
                r.package.clone(),
                r.outcome.as_str().to_string(),
                r.agent.clone().unwrap_or_else(|| "-".into()),
                ui::duration(r.seconds),
                r.summary.clone(),
            ]
        })
        .collect();
    ui::table(
        &["WHEN", "PACKAGE", "OUTCOME", "AGENT", "TOOK", "SUMMARY"],
        &rows,
        Some(2),
    );
    Ok(())
}

fn remove(ctx: &mut Ctx, name: &str) -> Result<()> {
    ctx.reg.require(name)?;
    let path = ctx.reg.path(name);
    ctx.reg.remove(name);
    ctx.reg.commit(&format!("stew: remove {name}"))?;
    if ctx.json {
        return ui::json(&json!({ "removed": name }));
    }
    ui::ok(format!("{name} is no longer managed by stew"));
    if let Some(p) = path {
        ui::note(format!("its files are untouched at {}", p.display()));
    }
    Ok(())
}

// ---------------------------------------------------------------- agents / doctor

fn list_agents(ctx: &Ctx) -> Result<()> {
    let default = agents::pick(&ctx.config, None, None).ok().map(|a| a.name);
    let all = agents::all(&ctx.config);
    if ctx.json {
        let v: Vec<_> = all
            .iter()
            .map(|a| {
                json!({
                    "name": a.name,
                    "installed": a.installed(),
                    "version": a.installed().then(|| a.version()).flatten(),
                    "model": a.model,
                    "trust": a.trust,
                    "enabled": a.enabled,
                    "default": default.as_deref() == Some(a.name.as_str()),
                })
            })
            .collect();
        return ui::json(&v);
    }
    let rows: Vec<Vec<String>> = all
        .iter()
        .map(|a| {
            let installed = a.installed();
            vec![
                format!(
                    "{}{}",
                    a.name,
                    if default.as_deref() == Some(a.name.as_str()) {
                        " *"
                    } else {
                        ""
                    }
                ),
                if !a.enabled {
                    "disabled".into()
                } else if installed {
                    "ok".into()
                } else {
                    "missing".into()
                },
                if installed {
                    a.version().unwrap_or_default()
                } else {
                    String::new()
                },
                a.model.clone().unwrap_or_else(|| "(cli default)".into()),
                format!("{:?}", a.trust).to_lowercase(),
            ]
        })
        .collect();
    ui::table(
        &["AGENT", "STATUS", "VERSION", "MODEL", "TRUST"],
        &rows,
        Some(1),
    );
    println!(
        "\n* default. Configure in {} under [agents.<name>]: model, trust (edits|full), command, args.",
        ctx.paths.config_file.display()
    );
    println!(
        "Setting a newer model makes wishes that earlier models couldn't finish eligible again."
    );
    Ok(())
}

fn doctor(ctx: &Ctx) -> Result<()> {
    let mut problems = 0;
    let mut check = |ok: bool, good: String, bad: String| {
        if ok {
            ui::ok(good);
        } else {
            problems += 1;
            ui::warn(bad);
        }
    };
    check(
        which::which("git").is_ok(),
        "git is installed".into(),
        "git is not on PATH".into(),
    );
    let agent = agents::pick(&ctx.config, None, None);
    check(
        agent.is_ok(),
        format!(
            "agent: {}",
            agent.as_ref().map(|a| a.name.as_str()).unwrap_or("")
        ),
        agent
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default(),
    );
    check(
        ctx.config.sync.remote.is_some(),
        format!(
            "registry syncs to {}",
            ctx.config.sync.remote.as_deref().unwrap_or("")
        ),
        "registry has no remote: packages stay on this device (`stew init --remote <url>`)".into(),
    );
    let sched = schedule::installed();
    check(
        sched.is_some(),
        format!("scheduled maintenance: {}", sched.unwrap_or_default()),
        "no schedule installed: packages are only tended when you run `stew tend` (`stew schedule install`)".into(),
    );
    let hooked = hooks::installed_count();
    check(
        hooked > 0,
        format!("{hooked} agent(s) know about stew"),
        "no agents know about stew yet (`stew hook install`)".into(),
    );
    for e in ctx.reg.entries() {
        let name = &e.name;
        match ctx.reg.path(name) {
            None => ui::note(format!("{name}: not on this device")),
            Some(p) => {
                let (status, m, _) = status_of(ctx, e);
                check(
                    m.is_some(),
                    format!("{name}: {status}"),
                    format!("{name}: stew.toml at {} is missing or invalid", p.display()),
                );
                if let Some(m) = m {
                    if e.remote.is_none() && git::remote_url(&p).is_none() {
                        ui::note(format!(
                            "{name}: no git remote, so it won't sync to other devices"
                        ));
                    }
                    if m.commands.build.is_none() && m.commands.test.is_none() {
                        ui::note(format!(
                            "{name}: no build or test command, so changes can't be verified"
                        ));
                    }
                    if let Some(r) = ctx.reg.pending_run(name)
                        && r.branch
                            .as_ref()
                            .is_some_and(|b| !git::branch_exists(&p, b))
                    {
                        check(
                            false,
                            String::new(),
                            format!(
                                "{name}: review branch is missing; `stew reject {name}` clears it"
                            ),
                        );
                    }
                }
            }
        }
    }
    if ctx.json {
        return ui::json(&json!({ "problems": problems }));
    }
    println!();
    if problems == 0 {
        ui::ok("all good");
    } else {
        println!("{problems} thing(s) to look at.");
    }
    Ok(())
}
