mod agents;
mod app;
mod commands;
mod config;
mod ecosystem;
mod exec;
mod git;
mod hooks;
mod manifest;
mod mcp;
mod registry;
mod schedule;
mod sync;
mod tend;
mod ui;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// Perpetual Stew: keeps the apps your agents built for you alive.
///
/// Register an app with `stew adopt`, tell it what you want next with
/// `stew wish`, and let `stew tend` update its dependencies and build your
/// wishes with the coding agent you already use. Changes are made on a
/// separate branch and verified before anything is merged.
#[derive(Parser)]
#[command(name = "stew", version, about, long_about, max_term_width = 100)]
struct Cli {
    /// Machine-readable output, for scripts and agents.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Set up stew on this device.
    Init {
        /// Git remote for syncing the registry between devices
        /// (e.g. a private repo: git@github.com:you/stew-registry.git).
        #[arg(long)]
        remote: Option<String>,
    },
    /// Register an existing project as a stew package.
    Adopt {
        /// Project directory. Defaults to the current directory.
        path: Option<PathBuf>,
        /// Package name. Defaults to the directory name.
        #[arg(long)]
        name: Option<String>,
        /// One-line description.
        #[arg(long, short)]
        description: Option<String>,
        /// Categories, comma-separated (e.g. desktop,utility).
        #[arg(long, short, value_delimiter = ',')]
        category: Vec<String>,
        /// The agent that built it (claude, codex, opencode, agy, gemini…).
        #[arg(long)]
        agent: Option<String>,
        /// The model that built it.
        #[arg(long)]
        model: Option<String>,
        /// Adopt even if the directory looks too big to be one app.
        #[arg(long)]
        force: bool,
    },
    /// Create a new, empty package.
    New {
        name: String,
        /// Parent directory. Defaults to the configured packages_dir (~/stew).
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long, short)]
        description: Option<String>,
        #[arg(long, short, value_delimiter = ',')]
        category: Vec<String>,
    },
    /// List packages, their status and open wish counts.
    #[command(alias = "ls", visible_alias = "status")]
    List {
        /// Only packages in this category.
        #[arg(long, short)]
        category: Option<String>,
    },
    /// Show a package's details, wishlist and recent runs.
    Show { package: String },
    /// Add a wish, or change one.
    Wish {
        package: String,
        /// What you want, in a sentence.
        text: Option<String>,
        /// More detail for the agent.
        #[arg(long)]
        detail: Option<String>,
        #[arg(long, short, default_value = "normal")]
        priority: manifest::Priority,
        /// Leave it for a future, more capable model.
        #[arg(long)]
        later: bool,
        /// Mark wish ID as done.
        #[arg(long, value_name = "ID", conflicts_with_all = ["text", "drop", "defer"])]
        done: Option<u32>,
        /// Drop wish ID.
        #[arg(long, value_name = "ID", conflicts_with_all = ["text", "done", "defer"])]
        drop: Option<u32>,
        /// Make wish ID wait for a newer model.
        #[arg(long, value_name = "ID", conflicts_with_all = ["text", "done", "drop"])]
        defer: Option<u32>,
    },
    /// List wishes: one package's, or every package's.
    Wishes {
        package: Option<String>,
        /// Include done and dropped wishes.
        #[arg(long, short)]
        all: bool,
    },
    /// Add or remove categories: `stew tag emoji +desktop -cli`.
    Tag {
        package: String,
        #[arg(allow_hyphen_values = true, required = true)]
        changes: Vec<String>,
    },
    /// Run maintenance: update dependencies, fix breakage, grant wishes.
    Tend {
        /// Packages to tend. Use --all or --due for many.
        packages: Vec<String>,
        /// Every package checked out on this device.
        #[arg(long, conflicts_with = "due")]
        all: bool,
        /// Packages whose schedule says they're due (what the timer runs).
        #[arg(long)]
        due: bool,
        /// Only update dependencies.
        #[arg(long, conflicts_with = "wishes_only")]
        deps_only: bool,
        /// Only work on wishes.
        #[arg(long)]
        wishes_only: bool,
        /// Work on this wish (repeatable). Skips the automatic choice.
        #[arg(long = "wish", value_name = "ID")]
        wish: Vec<u32>,
        /// Agent to use this time.
        #[arg(long)]
        agent: Option<String>,
        /// Show what would happen without doing it.
        #[arg(long, short = 'n')]
        dry_run: bool,
    },
    /// Show the change waiting for review.
    Review {
        package: String,
        /// Only the summary and file list, not the full diff.
        #[arg(long)]
        stat: bool,
    },
    /// Merge the change waiting for review.
    Accept { package: String },
    /// Discard the change waiting for review.
    Reject { package: String },
    /// Build and install a package on this device.
    Install { package: String },
    /// Run a package.
    Run {
        package: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Print a package's directory (`cd $(stew path emoji)`).
    Path { package: String },
    /// Maintenance history.
    Log {
        /// Package. Omit for all packages.
        package: Option<String>,
        /// Print the full log of the latest run.
        #[arg(long)]
        full: bool,
        #[arg(long, short = 'n', default_value_t = 15)]
        limit: usize,
    },
    /// Unregister a package. Never deletes its files.
    Remove { package: String },
    /// Sync the registry and packages with your other devices.
    Sync {
        /// Don't clone packages that are missing on this device.
        #[arg(long)]
        no_clone: bool,
    },
    /// Coding agents stew can use.
    Agents,
    /// Run maintenance automatically (systemd timer, launchd or cron).
    Schedule {
        #[command(subcommand)]
        action: schedule::Action,
    },
    /// Teach your coding agents about stew.
    Hook {
        #[command(subcommand)]
        action: hooks::Action,
    },
    /// Check that everything is set up correctly.
    Doctor,
    /// Serve stew's tools over MCP (stdio), for agents that speak MCP.
    Mcp,
    /// Report a problem or idea about stew itself.
    Feedback {
        /// What happened, and what would have helped.
        #[arg(required = true, trailing_var_arg = true)]
        text: Vec<String>,
    },
    /// Print a shell completion script: `stew completions zsh > _stew`.
    Completions { shell: clap_complete::Shell },
}

fn main() {
    let cli = Cli::parse();
    ui::set_quiet(cli.json);
    let command = match cli.command {
        Some(Cmd::Completions { shell }) => {
            let mut cmd = <Cli as clap::CommandFactory>::command();
            clap_complete::generate(shell, &mut cmd, "stew", &mut std::io::stdout());
            return;
        }
        Some(c) => c,
        None => commands::default_command(),
    };
    if let Err(e) = commands::dispatch(command, cli.json) {
        ui::fail(format!("{e:#}"));
        std::process::exit(1);
    }
}
