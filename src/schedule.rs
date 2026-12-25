//! Scheduled maintenance: a systemd user timer on Linux, a launchd agent on
//! macOS, a crontab line elsewhere. The job runs `stew tend --due` once a day;
//! each package's own `schedule` decides whether it's due.

use crate::config::Paths;
use crate::ui;
use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde_json::json;
use std::path::PathBuf;
use std::process::Command;

#[derive(Subcommand)]
pub enum Action {
    /// Install the daily job.
    Install {
        /// Time of day, HH:MM (24h). A random delay of up to 30 minutes is added.
        #[arg(long, default_value = "03:00")]
        at: String,
    },
    /// Remove the daily job.
    Remove,
    /// Show whether the job is installed.
    Status,
}

const UNIT: &str = "perpetual-stew";
const LABEL: &str = "dev.perpetual-stew.tend";

fn systemd_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.config_dir().join("systemd/user"))
}

fn launchd_plist() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| {
        b.home_dir()
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist"))
    })
}

fn use_systemd() -> bool {
    cfg!(target_os = "linux") && which::which("systemctl").is_ok()
}

/// A description of the installed job, if any.
pub fn installed() -> Option<String> {
    if cfg!(target_os = "macos") {
        return launchd_plist()
            .filter(|p| p.exists())
            .map(|_| format!("launchd ({LABEL})"));
    }
    if let Some(d) = systemd_dir()
        && d.join(format!("{UNIT}.timer")).exists()
    {
        return Some(format!("systemd timer ({UNIT}.timer)"));
    }
    crate::exec::capture("crontab", &["-l"])
        .filter(|c| c.contains("stew tend --due") || c.contains("stew\" tend --due"))
        .map(|_| "cron".to_string())
}

fn parse_time(at: &str) -> Result<(u32, u32)> {
    let (h, m) = at.split_once(':').context("time must be HH:MM")?;
    let (h, m): (u32, u32) = (h.parse()?, m.parse()?);
    if h > 23 || m > 59 {
        bail!("time must be HH:MM");
    }
    Ok((h, m))
}

pub fn run(action: Action, json: bool) -> Result<()> {
    match action {
        Action::Install { at } => install(&at, json),
        Action::Remove => remove(json),
        Action::Status => {
            let s = installed();
            if json {
                return ui::json(&json!({ "installed": s }));
            }
            match s {
                Some(s) => ui::ok(format!("installed: {s}")),
                None => {
                    println!("Not installed. `stew schedule install` sets up daily maintenance.")
                }
            }
            Ok(())
        }
    }
}

fn install(at: &str, json: bool) -> Result<()> {
    let (hour, minute) = parse_time(at)?;
    let exe = std::env::current_exe()?;
    let path_env = std::env::var("PATH").unwrap_or_default();
    let stew_home = std::env::var("STEW_HOME").ok();
    let paths = Paths::resolve()?;

    let how = if use_systemd() {
        let dir = systemd_dir().context("no config directory")?;
        std::fs::create_dir_all(&dir)?;
        let mut env = format!("Environment=\"PATH={path_env}\"\n");
        if let Some(h) = &stew_home {
            env.push_str(&format!("Environment=\"STEW_HOME={h}\"\n"));
        }
        std::fs::write(
            dir.join(format!("{UNIT}.service")),
            format!(
                "[Unit]\nDescription=Perpetual Stew: tend agent-built packages\n\n\
                 [Service]\nType=oneshot\n{env}ExecStart=\"{}\" tend --due\nNice=10\n",
                exe.display()
            ),
        )?;
        std::fs::write(
            dir.join(format!("{UNIT}.timer")),
            format!(
                "[Unit]\nDescription=Daily Perpetual Stew maintenance\n\n\
                 [Timer]\nOnCalendar=*-*-* {hour:02}:{minute:02}:00\nPersistent=true\nRandomizedDelaySec=30m\n\n\
                 [Install]\nWantedBy=timers.target\n"
            ),
        )?;
        let ok = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status()?
            .success()
            && Command::new("systemctl")
                .args(["--user", "enable", "--now", &format!("{UNIT}.timer")])
                .status()?
                .success();
        if !ok {
            bail!("systemctl failed; the unit files are in {}", dir.display());
        }
        format!("systemd timer, daily at {hour:02}:{minute:02} (logs: journalctl --user -u {UNIT})")
    } else if cfg!(target_os = "macos") {
        let plist = launchd_plist().context("no home directory")?;
        std::fs::create_dir_all(plist.parent().unwrap_or(&plist))?;
        let log = paths.logs().join("scheduled.log");
        std::fs::create_dir_all(paths.logs())?;
        let mut env = format!("<key>PATH</key><string>{}</string>", xml(&path_env));
        if let Some(h) = &stew_home {
            env.push_str(&format!("<key>STEW_HOME</key><string>{}</string>", xml(h)));
        }
        std::fs::write(
            &plist,
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array><string>{}</string><string>tend</string><string>--due</string></array>
  <key>StartCalendarInterval</key>
  <dict><key>Hour</key><integer>{hour}</integer><key>Minute</key><integer>{minute}</integer></dict>
  <key>EnvironmentVariables</key><dict>{env}</dict>
  <key>StandardOutPath</key><string>{log}</string>
  <key>StandardErrorPath</key><string>{log}</string>
  <key>LowPriorityIO</key><true/>
  <key>Nice</key><integer>10</integer>
</dict>
</plist>
"#,
                xml(&exe.to_string_lossy()),
                log = xml(&log.to_string_lossy()),
            ),
        )?;
        let _ = Command::new("launchctl")
            .args(["unload", &plist.to_string_lossy()])
            .status();
        if !Command::new("launchctl")
            .args(["load", &plist.to_string_lossy()])
            .status()?
            .success()
        {
            bail!("launchctl load failed for {}", plist.display());
        }
        format!(
            "launchd agent, daily at {hour:02}:{minute:02} (log: {})",
            log.display()
        )
    } else {
        let line = format!(
            "{minute} {hour} * * * PATH=\"{path_env}\" {}\"{}\" tend --due",
            stew_home
                .map(|h| format!("STEW_HOME=\"{h}\" "))
                .unwrap_or_default(),
            exe.display()
        );
        if json {
            return ui::json(&json!({ "installed": false, "crontab_line": line }));
        }
        println!("No systemd or launchd here. Add this line with `crontab -e`:\n\n{line}");
        return Ok(());
    };
    if json {
        return ui::json(&json!({ "installed": how }));
    }
    ui::ok(format!("installed: {how}"));
    ui::note("each package is tended when its own schedule (weekly by default) says it's due");
    Ok(())
}

fn remove(json: bool) -> Result<()> {
    let mut removed = false;
    if let Some(dir) = systemd_dir()
        && dir.join(format!("{UNIT}.timer")).exists()
    {
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "--now", &format!("{UNIT}.timer")])
            .status();
        std::fs::remove_file(dir.join(format!("{UNIT}.timer")))?;
        let _ = std::fs::remove_file(dir.join(format!("{UNIT}.service")));
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
        removed = true;
    }
    if let Some(p) = launchd_plist()
        && p.exists()
    {
        let _ = Command::new("launchctl")
            .args(["unload", &p.to_string_lossy()])
            .status();
        std::fs::remove_file(&p)?;
        removed = true;
    }
    if json {
        return ui::json(&json!({ "removed": removed }));
    }
    if removed {
        ui::ok("scheduled maintenance removed");
    } else if installed().as_deref() == Some("cron") {
        println!(
            "The job is in your crontab; remove the `stew tend --due` line with `crontab -e`."
        );
    } else {
        println!("No scheduled job was installed.");
    }
    Ok(())
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
