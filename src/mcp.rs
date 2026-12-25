//! `stew mcp`: a minimal stdio MCP server, for agents that prefer tools over
//! shell commands. Each tool runs this binary with `--json`, so the MCP
//! surface behaves exactly like the CLI.
//!
//! Only safe operations are exposed: reading, adopting, wishing, tagging.
//! Anything that changes code (tend, accept, sync) stays a human decision.

use anyhow::Result;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::process::Command;

const PROTOCOL: &str = "2025-06-18";

fn tools() -> Value {
    json!([
        {
            "name": "stew_list",
            "description": "List the user's personal, agent-built apps managed by Perpetual Stew, with status, open wish count and categories.",
            "inputSchema": { "type": "object", "properties": {
                "category": { "type": "string", "description": "Only packages in this category" }
            }}
        },
        {
            "name": "stew_show",
            "description": "Details for one stew package: path, commands, wishlist and recent maintenance runs.",
            "inputSchema": { "type": "object", "required": ["package"], "properties": {
                "package": { "type": "string" }
            }}
        },
        {
            "name": "stew_adopt",
            "description": "Register a project directory as a stew package, so it gets dependency updates and wishlist work over time. Use when you've finished building an app or tool for the user's personal use and they agree.",
            "inputSchema": { "type": "object", "required": ["path"], "properties": {
                "path": { "type": "string", "description": "Absolute path to the project" },
                "name": { "type": "string", "description": "Package name (lowercase, digits, -). Defaults to the directory name" },
                "description": { "type": "string", "description": "One line describing the app" },
                "categories": { "type": "array", "items": { "type": "string" } },
                "agent": { "type": "string", "description": "Your agent name, e.g. claude, codex" },
                "model": { "type": "string", "description": "Your model id" }
            }}
        },
        {
            "name": "stew_wish",
            "description": "Record a feature the user wants in one of their stew packages. An agent builds it during a later maintenance run.",
            "inputSchema": { "type": "object", "required": ["package", "text"], "properties": {
                "package": { "type": "string" },
                "text": { "type": "string", "description": "The wish in one sentence" },
                "detail": { "type": "string" },
                "priority": { "type": "string", "enum": ["low", "normal", "high"] },
                "later": { "type": "boolean", "description": "Wait for a more capable future model" }
            }}
        },
        {
            "name": "stew_wishes",
            "description": "List wishes with their state (open, waiting for a newer model, done): one package's, or all packages' when package is omitted.",
            "inputSchema": { "type": "object", "properties": {
                "package": { "type": "string" },
                "all": { "type": "boolean", "description": "Include done and dropped wishes" }
            }}
        },
        {
            "name": "stew_tag",
            "description": "Add or remove categories on a stew package.",
            "inputSchema": { "type": "object", "required": ["package"], "properties": {
                "package": { "type": "string" },
                "add": { "type": "array", "items": { "type": "string" } },
                "remove": { "type": "array", "items": { "type": "string" } }
            }}
        }
    ])
}

fn s<'a>(args: &'a Value, k: &str) -> Option<&'a str> {
    args.get(k)
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
}

fn list(args: &Value, k: &str) -> Vec<String> {
    args.get(k)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// Maps a tool call to CLI arguments.
fn to_argv(name: &str, args: &Value) -> Result<Vec<String>, String> {
    let need = |k: &str| s(args, k).map(String::from).ok_or(format!("missing `{k}`"));
    let mut v: Vec<String> = vec!["--json".into()];
    match name {
        "stew_list" => {
            v.push("list".into());
            if let Some(c) = s(args, "category") {
                v.extend(["--category".into(), c.into()]);
            }
        }
        "stew_show" => v.extend(["show".into(), need("package")?]),
        "stew_adopt" => {
            v.extend(["adopt".into(), need("path")?]);
            for k in ["name", "description", "agent", "model"] {
                if let Some(x) = s(args, k) {
                    v.extend([format!("--{k}"), x.into()]);
                }
            }
            let cats = list(args, "categories");
            if !cats.is_empty() {
                v.extend(["--category".into(), cats.join(",")]);
            }
        }
        "stew_wish" => {
            v.extend(["wish".into(), need("package")?, need("text")?]);
            if let Some(d) = s(args, "detail") {
                v.extend(["--detail".into(), d.into()]);
            }
            if let Some(p) = s(args, "priority") {
                v.extend(["--priority".into(), p.into()]);
            }
            if args.get("later").and_then(|x| x.as_bool()) == Some(true) {
                v.push("--later".into());
            }
        }
        "stew_wishes" => {
            v.push("wishes".into());
            if let Some(p) = s(args, "package") {
                v.push(p.into());
            }
            if args.get("all").and_then(|x| x.as_bool()) == Some(true) {
                v.push("--all".into());
            }
        }
        "stew_tag" => {
            v.extend(["tag".into(), need("package")?]);
            let changes: Vec<String> = list(args, "add")
                .into_iter()
                .map(|c| format!("+{c}"))
                .chain(list(args, "remove").into_iter().map(|c| format!("-{c}")))
                .collect();
            if changes.is_empty() {
                return Err("give `add` or `remove`".into());
            }
            v.extend(changes);
        }
        other => return Err(format!("unknown tool `{other}`")),
    }
    Ok(v)
}

fn call(name: &str, args: &Value) -> Value {
    let argv = match to_argv(name, args) {
        Ok(a) => a,
        Err(e) => return json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
    };
    let exe = std::env::current_exe().unwrap_or_else(|_| "stew".into());
    match Command::new(exe).args(&argv).env("NO_COLOR", "1").output() {
        Ok(out) => {
            let text = if out.status.success() {
                String::from_utf8_lossy(&out.stdout).to_string()
            } else {
                String::from_utf8_lossy(&out.stderr).trim().to_string()
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": !out.status.success() })
        }
        Err(e) => {
            json!({ "content": [{ "type": "text", "text": e.to_string() }], "isError": true })
        }
    }
}

fn respond(req: &Value) -> Option<Value> {
    let id = req.get("id")?.clone();
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => json!({
            "protocolVersion": params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or(PROTOCOL),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "perpetual-stew", "version": env!("CARGO_PKG_VERSION") },
            "instructions": crate::hooks::instructions(),
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            call(name, &args)
        }
        _ => {
            return Some(json!({
                "jsonrpc": "2.0", "id": id,
                "error": { "code": -32601, "message": format!("method not found: {method}") }
            }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub fn serve() -> Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(req) => respond(&req),
            Err(e) => Some(json!({
                "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": format!("parse error: {e}") }
            })),
        };
        if let Some(r) = reply {
            writeln!(stdout, "{r}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_tools_to_cli() {
        let v = to_argv(
            "stew_wish",
            &json!({"package": "emoji", "text": "search", "later": true}),
        )
        .unwrap();
        assert_eq!(v, ["--json", "wish", "emoji", "search", "--later"]);
        let v = to_argv(
            "stew_tag",
            &json!({"package": "e", "add": ["x"], "remove": ["y"]}),
        )
        .unwrap();
        assert_eq!(v, ["--json", "tag", "e", "+x", "-y"]);
        assert!(to_argv("stew_show", &json!({})).is_err());
        assert!(to_argv("stew_tend", &json!({})).is_err());
    }

    #[test]
    fn handshake() {
        let r = respond(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}})).unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
        assert!(respond(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        let r = respond(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).unwrap();
        assert_eq!(r["result"]["tools"].as_array().unwrap().len(), 6);
    }
}
