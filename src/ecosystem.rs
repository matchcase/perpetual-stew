//! Detects what kind of project a directory holds and suggests the commands
//! stew should use to build, test, install and update it.

use crate::manifest::Commands;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct Detected {
    pub ecosystem: &'static str,
    pub commands: Commands,
}

fn s(v: &str) -> Option<String> {
    Some(v.to_string())
}

pub fn detect(dir: &Path) -> Detected {
    let has = |f: &str| dir.join(f).exists();

    if has("Cargo.toml") {
        return Detected {
            ecosystem: "rust",
            commands: Commands {
                build: s("cargo build --release"),
                test: s("cargo test"),
                install: s("cargo install --path . --locked --force"),
                run: None,
                update_deps: s("cargo update"),
                audit: which::which("cargo-audit").ok().and(s("cargo audit")),
            },
        };
    }
    if has("package.json") {
        let pkg: serde_json::Value = std::fs::read_to_string(dir.join("package.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let script = |k: &str| {
            pkg.get("scripts")
                .and_then(|sc| sc.get(k))
                .and_then(|v| v.as_str())
                .filter(|v| !v.contains("no test specified"))
                .is_some()
        };
        let pm = if has("pnpm-lock.yaml") {
            "pnpm"
        } else if has("bun.lockb") || has("bun.lock") {
            "bun"
        } else if has("yarn.lock") {
            "yarn"
        } else {
            "npm"
        };
        let run = |k: &str| script(k).then(|| format!("{pm} run {k}"));
        return Detected {
            ecosystem: "node",
            commands: Commands {
                build: run("build"),
                test: script("test").then(|| format!("{pm} test")),
                install: None,
                run: script("start").then(|| format!("{pm} start")),
                update_deps: s(match pm {
                    "pnpm" => "pnpm update",
                    "bun" => "bun update",
                    "yarn" => "yarn upgrade",
                    _ => "npm update",
                }),
                audit: (pm == "npm" || pm == "pnpm")
                    .then(|| format!("{pm} audit --audit-level=high")),
            },
        };
    }
    if has("pyproject.toml") || has("requirements.txt") || has("setup.py") || any_ext(dir, "py") {
        let uv = has("uv.lock");
        let deps_text: String = [
            "pyproject.toml",
            "requirements.txt",
            "requirements-dev.txt",
            "setup.cfg",
        ]
        .iter()
        .filter_map(|f| std::fs::read_to_string(dir.join(f)).ok())
        .collect();
        let uses_pytest = deps_text.contains("pytest") || has("pytest.ini") || has("conftest.py");
        let test_dir = ["tests", "test"].into_iter().find(|d| dir.join(d).is_dir());
        let root_tests = files(dir)
            .iter()
            .any(|f| f.ends_with(".py") && (f.starts_with("test_") || f.ends_with("_test.py")));
        let test = if uses_pytest && (test_dir.is_some() || root_tests) {
            Some(
                if uv {
                    "uv run pytest -p no:cacheprovider"
                } else {
                    "python3 -m pytest -p no:cacheprovider"
                }
                .to_string(),
            )
        } else if let Some(d) = test_dir {
            Some(format!("python3 -m unittest discover -s {d}"))
        } else if root_tests {
            Some("python3 -m unittest discover".to_string())
        } else {
            None
        };
        return Detected {
            ecosystem: "python",
            commands: Commands {
                // Catches syntax errors even in apps without tests.
                build: Some("python3 -m compileall -q -x '/[.]?venv/' .".to_string()),
                test,
                install: (has("pyproject.toml") && which::which("uv").is_ok())
                    .then(|| "uv tool install --force .".to_string()),
                run: None,
                update_deps: uv.then(|| "uv lock --upgrade && uv sync".to_string()),
                audit: None,
            },
        };
    }
    if has("go.mod") {
        return Detected {
            ecosystem: "go",
            commands: Commands {
                build: s("go build ./..."),
                test: s("go test ./..."),
                install: s("go install ."),
                run: None,
                update_deps: s("go get -u ./... && go mod tidy"),
                audit: which::which("govulncheck").ok().and(s("govulncheck ./...")),
            },
        };
    }
    if has("Makefile") || has("makefile") {
        let text = std::fs::read_to_string(dir.join("Makefile"))
            .or_else(|_| std::fs::read_to_string(dir.join("makefile")))
            .unwrap_or_default();
        let target = |t: &str| text.lines().any(|l| l.starts_with(&format!("{t}:")));
        return Detected {
            ecosystem: "make",
            commands: Commands {
                build: s("make"),
                test: target("test").then(|| "make test".to_string()),
                install: target("install").then(|| "make install".to_string()),
                ..Default::default()
            },
        };
    }
    if has("index.html") {
        return Detected {
            ecosystem: "web",
            commands: Commands {
                run: Some("xdg-open index.html 2>/dev/null || open index.html".into()),
                ..Default::default()
            },
        };
    }
    if any_ext(dir, "sh") {
        let tests = has("test.sh") || has("tests");
        return Detected {
            ecosystem: "shell",
            commands: Commands {
                // Syntax check every script.
                build: Some("for f in *.sh; do bash -n \"$f\" || exit 1; done".to_string()),
                test: has("test.sh")
                    .then(|| "bash test.sh".to_string())
                    .or_else(|| {
                        (tests && dir.join("tests").is_dir()).then(|| {
                            "for t in tests/*.sh; do bash \"$t\" || exit 1; done".to_string()
                        })
                    }),
                ..Default::default()
            },
        };
    }
    Detected {
        ecosystem: "other",
        commands: Commands::default(),
    }
}

fn files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_file())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn any_ext(dir: &Path, ext: &str) -> bool {
    files(dir).iter().any(|f| f.ends_with(&format!(".{ext}")))
}

/// Command prefixes an agent may run without full shell trust: the package's
/// own toolchain, plus read-only git.
pub fn toolchain(ecosystem: &str) -> &'static [&'static str] {
    match ecosystem {
        "rust" => &["cargo", "rustc", "rustfmt"],
        "node" => &["npm", "npx", "pnpm", "yarn", "bun", "node", "tsc"],
        "python" => &["uv", "python", "python3", "pytest", "pip"],
        "shell" => &["bash", "sh", "shellcheck"],
        "go" => &["go", "gofmt"],
        "make" => &["make"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_rust_and_node() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("Cargo.toml"), "[package]").unwrap();
        let r = detect(d.path());
        assert_eq!(r.ecosystem, "rust");
        assert_eq!(r.commands.test.as_deref(), Some("cargo test"));

        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("package.json"),
            r#"{"scripts":{"build":"vite build","test":"echo \"Error: no test specified\" && exit 1"}}"#,
        )
        .unwrap();
        std::fs::write(d.path().join("pnpm-lock.yaml"), "").unwrap();
        let n = detect(d.path());
        assert_eq!(n.ecosystem, "node");
        assert_eq!(n.commands.build.as_deref(), Some("pnpm run build"));
        assert_eq!(n.commands.test, None);
        assert_eq!(n.commands.update_deps.as_deref(), Some("pnpm update"));
    }

    #[test]
    fn detects_python_scripts() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("dur.py"), "print(1)").unwrap();
        std::fs::create_dir(d.path().join("tests")).unwrap();
        let p = detect(d.path());
        assert_eq!(p.ecosystem, "python");
        assert_eq!(
            p.commands.test.as_deref(),
            Some("python3 -m unittest discover -s tests")
        );
        assert!(
            p.commands
                .build
                .unwrap()
                .starts_with("python3 -m compileall")
        );

        std::fs::write(d.path().join("requirements.txt"), "pytest\n").unwrap();
        assert!(detect(d.path()).commands.test.unwrap().contains("pytest"));

        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("tool.sh"), "echo").unwrap();
        std::fs::write(d.path().join("test.sh"), "true").unwrap();
        let sh = detect(d.path());
        assert_eq!(sh.ecosystem, "shell");
        assert_eq!(sh.commands.test.as_deref(), Some("bash test.sh"));
    }

    #[test]
    fn detects_make_targets() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("Makefile"), "all:\n\tcc x.c\ntest:\n\t./t\n").unwrap();
        let m = detect(d.path());
        assert_eq!(m.commands.test.as_deref(), Some("make test"));
        assert_eq!(m.commands.install, None);
    }
}
