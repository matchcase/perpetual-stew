//! Terminal output. Colors are used only when the stream is a terminal and
//! `NO_COLOR` is unset.

use chrono::{DateTime, Utc};
use owo_colors::{OwoColorize, Stream};
use std::sync::atomic::{AtomicBool, Ordering};

static QUIET: AtomicBool = AtomicBool::new(false);

/// In `--json` mode, progress messages are suppressed so stdout is pure JSON.
/// Warnings and errors still go to stderr.
pub fn set_quiet(q: bool) {
    QUIET.store(q, Ordering::Relaxed);
}

fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

pub fn ok(msg: impl std::fmt::Display) {
    if quiet() {
        return;
    }
    println!(
        "{} {msg}",
        "✓".if_supports_color(Stream::Stdout, |t| t.green())
    );
}

pub fn step(msg: impl std::fmt::Display) {
    if quiet() {
        return;
    }
    println!(
        "{} {msg}",
        "→".if_supports_color(Stream::Stdout, |t| t.cyan())
    );
}

pub fn note(msg: impl std::fmt::Display) {
    if quiet() {
        return;
    }
    println!(
        "  {}",
        msg.to_string()
            .if_supports_color(Stream::Stdout, |t| t.dimmed())
    );
}

pub fn warn(msg: impl std::fmt::Display) {
    eprintln!(
        "{} {msg}",
        "!".if_supports_color(Stream::Stderr, |t| t.yellow())
    );
}

pub fn fail(msg: impl std::fmt::Display) {
    eprintln!(
        "{} {msg}",
        "✗".if_supports_color(Stream::Stderr, |t| t.red())
    );
}

pub fn heading(msg: impl std::fmt::Display) {
    if quiet() {
        return;
    }
    println!(
        "{}",
        msg.to_string()
            .if_supports_color(Stream::Stdout, |t| t.bold())
    );
}

pub fn dim(s: &str) -> String {
    s.if_supports_color(Stream::Stdout, |t| t.dimmed())
        .to_string()
}

pub fn bold(s: &str) -> String {
    s.if_supports_color(Stream::Stdout, |t| t.bold())
        .to_string()
}

/// Colors a status word by meaning. Padding is applied before coloring so
/// columns stay aligned.
pub fn status(s: &str, width: usize) -> String {
    let padded = format!("{s:<width$}");
    match s {
        "ok" | "merged" | "done" => padded
            .if_supports_color(Stream::Stdout, |t| t.green())
            .to_string(),
        "review" | "pending" => padded
            .if_supports_color(Stream::Stdout, |t| t.yellow())
            .to_string(),
        "failed" | "agent error" | "missing" | "broken" => padded
            .if_supports_color(Stream::Stdout, |t| t.red())
            .to_string(),
        "due" => padded
            .if_supports_color(Stream::Stdout, |t| t.cyan())
            .to_string(),
        _ => padded
            .if_supports_color(Stream::Stdout, |t| t.dimmed())
            .to_string(),
    }
}

fn width(s: &str) -> usize {
    s.chars().count()
}

/// Prints an aligned table. `status_col` gets colored with [`status`].
pub fn table(headers: &[&str], rows: &[Vec<String>], status_col: Option<usize>) {
    let mut widths: Vec<usize> = headers.iter().map(|h| width(h)).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(width(cell));
        }
    }
    let last = headers.len() - 1;
    let header: Vec<String> = headers
        .iter()
        .enumerate()
        .map(|(i, h)| {
            if i == last {
                h.to_string()
            } else {
                format!("{h:<w$}", w = widths[i])
            }
        })
        .collect();
    println!("{}", dim(&header.join("  ")));
    for row in rows {
        let cells: Vec<String> = row
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let pad = widths[i].saturating_sub(width(c));
                if Some(i) == status_col {
                    status(c, widths[i])
                } else if i == last {
                    c.clone()
                } else {
                    format!("{c}{}", " ".repeat(pad))
                }
            })
            .collect();
        println!("{}", cells.join("  "));
    }
}

pub fn ago(t: DateTime<Utc>) -> String {
    let secs = (Utc::now() - t).num_seconds().max(0);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        86400..2_592_000 => format!("{}d ago", secs / 86400),
        _ => format!("{}mo ago", secs / 2_592_000),
    }
}

pub fn duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m{:02}s", secs / 60, secs % 60)
    }
}

/// Prints a value as pretty JSON.
pub fn json<T: serde::Serialize>(v: &T) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}
