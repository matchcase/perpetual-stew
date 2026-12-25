//! Subprocess helpers. Every long-running command's output goes to a log file
//! so it survives crashes and can be read with `stew log --full`.

use anyhow::{Context, Result};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Outcome {
    pub success: bool,
    pub timed_out: bool,
    pub output: String,
}

impl Outcome {
    /// The last `n` lines of output, which is where errors usually are.
    pub fn tail(&self, n: usize) -> String {
        tail_lines(&self.output, n)
    }
}

pub fn tail_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

/// A `sh -c` command running in `dir`.
pub fn shell(cmd: &str, dir: &Path) -> Command {
    let mut c = Command::new("sh");
    c.arg("-c")
        .arg(cmd)
        .current_dir(dir)
        .env("PYTHONDONTWRITEBYTECODE", "1");
    c
}

/// Runs `cmd`, appending its combined stdout/stderr to `log`, and kills the
/// whole process group if it exceeds `timeout`.
pub fn run_logged(
    mut cmd: Command,
    label: &str,
    log: &Path,
    timeout: Option<Duration>,
) -> Result<Outcome> {
    if let Some(parent) = log.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(log)
        .with_context(|| format!("opening log {}", log.display()))?;
    writeln!(file, "\n$ {label}")?;
    file.flush()?;
    let start_offset = file.seek(SeekFrom::End(0))?;

    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(file.try_clone()?))
        .stderr(Stdio::from(file.try_clone()?));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let started = Instant::now();
    let mut child = cmd
        .spawn()
        .with_context(|| format!("could not start `{label}`"))?;
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if let Some(t) = timeout
            && started.elapsed() > t
        {
            timed_out = true;
            kill_tree(&mut child);
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let duration = started.elapsed();

    let mut reader = File::open(log)?;
    reader.seek(SeekFrom::Start(start_offset))?;
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes)?;
    let output = String::from_utf8_lossy(&bytes).into_owned();

    let success = status.map(|s| s.success()).unwrap_or(false);
    writeln!(
        file,
        "[exit: {}{} after {:.1}s]",
        status
            .and_then(|s| s.code())
            .map(|c| c.to_string())
            .unwrap_or_else(|| "killed".into()),
        if timed_out { ", timed out" } else { "" },
        duration.as_secs_f64()
    )?;
    Ok(Outcome {
        success,
        timed_out,
        output,
    })
}

fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let pgid = child.id().to_string();
        let _ = Command::new("kill")
            .args(["-TERM", "--", &format!("-{pgid}")])
            .status();
        std::thread::sleep(Duration::from_secs(2));
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{pgid}")])
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

/// Runs a short command and returns trimmed stdout if it succeeded.
pub fn capture(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}
