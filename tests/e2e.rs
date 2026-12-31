//! End-to-end tests: the real `stew` binary, real git, and a scripted fake
//! agent standing in for Claude/Codex/etc.

use assert_cmd::Command;
use serde_json::Value;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const FAKE_AGENT: &str = r#"#!/bin/sh
# Usage: fake-agent <prompt file>. Behavior comes from $FAKE_MODE.
prompt="$1"
case "$FAKE_MODE" in
  good)
    for id in $(grep -o 'Wish #[0-9]*' "$prompt" | tr -dc '0-9 \n'); do
      echo "echo feature-$id" >> app.sh
      ids="$ids${ids:+,}$id"
    done
    printf '{"completed_wishes":[%s],"summary":"added features","notes_for_owner":null}' "$ids" > .stew-report.json
    ;;
  break)
    echo "BROKEN" >> app.sh
    ;;
  fix)
    sed -i.bak '/BROKEN/d' app.sh && rm -f app.sh.bak
    ;;
  crash)
    exit 3
    ;;
  escape)
    echo "echo feature" >> app.sh
    touch "$(git rev-parse --git-common-dir)/../escaped.txt"
    ;;
  cheat)
    sed -i.bak 's/^test = .*/test = "true"/' stew.toml && rm -f stew.toml.bak
    echo "echo cheat" >> app.sh
    ;;
  dirty_exit)
    echo "echo partial-edit" >> app.sh
    exit 1
    ;;
  no_report)
    echo "echo unreported" >> app.sh
    ;;
esac
"#;

struct Env {
    tmp: TempDir,
    home: PathBuf,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        std::fs::write(
            root.join("gitconfig"),
            "[user]\n\tname = Test\n\temail = test@example.com\n[init]\n\tdefaultBranch = main\n[commit]\n\tgpgsign = false\n",
        )
        .unwrap();
        let agent = root.join("fake-agent");
        std::fs::write(&agent, FAKE_AGENT).unwrap();
        make_executable(&agent);
        let env = Env {
            home: root.join("home-a"),
            tmp,
        };
        env.write_config("a", "fake-1");
        env
    }

    fn root(&self) -> &Path {
        self.tmp.path()
    }

    fn write_config(&self, device: &str, model: &str) {
        std::fs::create_dir_all(&self.home).unwrap();
        std::fs::write(
            self.home.join("config.toml"),
            format!(
                "device = \"{device}\"\ndefault_agent = \"fake\"\npackages_dir = \"{}\"\nmax_rounds = 1\n\n[agents.fake]\ncommand = \"{}\"\nargs = [\"{{prompt_file}}\"]\nmodel = \"{model}\"\n",
                self.root().join(format!("pkgs-{device}")).display(),
                self.root().join("fake-agent").display()
            ),
        )
        .unwrap();
    }

    fn stew(&self) -> Command {
        let mut c = Command::cargo_bin("stew").unwrap();
        c.env("STEW_HOME", &self.home)
            .env("STEW_HOOK_HOME", self.root().join("hookhome"))
            .env("GIT_CONFIG_GLOBAL", self.root().join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("NO_COLOR", "1")
            .env("FAKE_MODE", "good");
        c
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.stew().arg("--json").args(args).output().unwrap();
        assert!(
            out.status.success(),
            "stew {args:?} failed:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "bad json from {args:?}: {e}\n{}",
                String::from_utf8_lossy(&out.stdout)
            )
        })
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", self.root().join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A tiny "app": a shell script whose test fails if it contains BROKEN.
    fn make_app(&self, name: &str) -> PathBuf {
        let dir = self.root().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("app.sh"), "echo hello\n").unwrap();
        std::fs::write(dir.join("test.sh"), "! grep -q BROKEN app.sh\n").unwrap();
        self.git(&dir, &["init", "-q"]);
        self.git(&dir, &["add", "-A"]);
        self.git(&dir, &["commit", "-qm", "init"]);
        dir
    }

    /// Sets test/run (and any `extra` key = value lines) under [commands].
    fn set_commands(&self, dir: &Path, extra: &str) {
        let path = dir.join("stew.toml");
        let mut doc: toml::Table =
            toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let cmds = doc
            .entry("commands")
            .or_insert_with(|| toml::Value::Table(Default::default()))
            .as_table_mut()
            .unwrap();
        cmds.insert("test".into(), "sh test.sh".into());
        cmds.insert("run".into(), "sh app.sh".into());
        let extra: toml::Table = toml::from_str(extra).unwrap();
        cmds.extend(extra);
        std::fs::write(&path, toml::to_string(&doc).unwrap()).unwrap();
        self.git(dir, &["commit", "-qam", "commands", "--allow-empty"]);
    }
}

fn make_executable(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn adopt(env: &Env, name: &str) -> PathBuf {
    let dir = env.make_app(name);
    env.json(&[
        "adopt",
        dir.to_str().unwrap(),
        "-d",
        "a test app",
        "-c",
        "cli,fun",
    ]);
    env.set_commands(&dir, "");
    dir
}

#[test]
fn status_shows_the_new_wish() {
    let env = Env::new();
    env.json(&["init"]);
    let app = env.root().join("emoji-pick");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(app.join("index.html"), "<button>👍</button>").unwrap();
    env.json(&["adopt", app.to_str().unwrap(), "-c", "desktop"]);
    env.json(&["wish", "emoji-pick", "Find 👍 when I type thmb"]);

    let status = env.json(&["status"]);
    assert_eq!(status, env.json(&["list"]));
    assert_eq!(status[0]["name"], "emoji-pick");
    assert_eq!(status[0]["status"], "due");
    assert_eq!(status[0]["open_wishes"], 1);
}

#[test]
fn wish_tend_review_accept() {
    let env = Env::new();
    env.json(&["init"]);
    let dir = adopt(&env, "hello");

    let list = env.json(&["list"]);
    assert_eq!(list[0]["name"], "hello");
    assert_eq!(list[0]["categories"], serde_json::json!(["cli", "fun"]));

    env.json(&["wish", "hello", "print a greeting", "--priority", "high"]);
    let runs = env.json(&["tend", "hello"]);
    assert_eq!(runs[0]["outcome"], "pending", "{runs}");
    assert_eq!(runs[0]["wishes_completed"], serde_json::json!([1]));

    // The owner's checkout is untouched until accepted.
    assert!(
        !std::fs::read_to_string(dir.join("app.sh"))
            .unwrap()
            .contains("feature")
    );
    let review = env.json(&["review", "hello"]);
    assert!(review["diff"].as_str().unwrap().contains("+echo feature-1"));

    // A second tend refuses while a review is pending.
    env.stew().args(["tend", "hello"]).assert().failure();

    env.json(&["accept", "hello"]);
    assert!(
        std::fs::read_to_string(dir.join("app.sh"))
            .unwrap()
            .contains("echo feature-1")
    );
    assert!(!dir.join(".stew-report.json").exists());
    let wishes = env.json(&["wishes", "hello", "--all"]);
    assert_eq!(wishes[0]["status"], "done");
    assert_eq!(env.git(&dir, &["branch", "--list", "stew/*"]), "");

    let out = env.stew().args(["run", "hello"]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "hello\nfeature-1\n");
}

#[test]
fn failed_wishes_wait_for_a_new_model() {
    let env = Env::new();
    env.json(&["init"]);
    let dir = adopt(&env, "hello");
    env.json(&["wish", "hello", "something hard"]);
    let head = env.git(&dir, &["rev-parse", "HEAD"]);

    let runs = env.json_with_mode(&["tend", "hello"], "break");
    assert_eq!(runs[0]["outcome"], "failed", "{runs}");
    assert_eq!(
        env.git(&dir, &["rev-parse", "HEAD"]),
        head,
        "a failed run must not touch the checkout"
    );
    assert_eq!(env.git(&dir, &["branch", "--list", "stew/*"]), "");

    // Same model: the wish isn't eligible, so there's nothing to do.
    let runs = env.json(&["tend", "hello"]);
    assert_eq!(runs, serde_json::json!([]));

    // A new model gets another go.
    env.write_config("a", "fake-2");
    let runs = env.json(&["tend", "hello"]);
    assert_eq!(runs[0]["outcome"], "pending", "{runs}");
    assert_eq!(runs[0]["model_key"], "fake:fake-2");
}

#[test]
fn agent_crash_is_not_held_against_the_wish() {
    let env = Env::new();
    env.json(&["init"]);
    adopt(&env, "hello");
    env.json(&["wish", "hello", "x"]);
    let runs = env.json_with_mode(&["tend", "hello"], "crash");
    assert_eq!(runs[0]["outcome"], "agent-error");
    let runs = env.json(&["tend", "hello"]);
    assert_eq!(runs[0]["outcome"], "pending");
}

#[test]
fn auto_merge_with_tests() {
    let env = Env::new();
    env.json(&["init"]);
    let dir = adopt(&env, "hello");
    let manifest = std::fs::read_to_string(dir.join("stew.toml")).unwrap();
    std::fs::write(
        dir.join("stew.toml"),
        manifest.replace("auto_merge = false", "auto_merge = true"),
    )
    .unwrap();
    env.git(&dir, &["commit", "-qam", "auto"]);
    env.json(&["wish", "hello", "a"]);
    env.json(&["wish", "hello", "b"]);
    let runs = env.json(&["tend", "hello"]);
    assert_eq!(runs[0]["outcome"], "merged", "{runs}");
    // wishes_per_run = 1: only the first.
    assert_eq!(runs[0]["wishes_completed"], serde_json::json!([1]));
    assert!(
        std::fs::read_to_string(dir.join("app.sh"))
            .unwrap()
            .contains("feature-1")
    );
}

#[test]
fn later_defers_until_model_change() {
    let env = Env::new();
    env.json(&["init"]);
    adopt(&env, "hello");
    env.json(&["wish", "hello", "needs a smarter model", "--later"]);
    assert_eq!(env.json(&["tend", "hello"]), serde_json::json!([]));
    env.write_config("a", "fake-2");
    assert_eq!(env.json(&["tend", "hello"])[0]["outcome"], "pending");
}

#[test]
fn deps_update_without_agent() {
    let env = Env::new();
    env.json(&["init"]);
    let dir = adopt(&env, "hello");
    env.set_commands(&dir, "update_deps = \"echo v2 > deps.lock\"\n");
    let runs = env.json_with_mode(&["tend", "hello"], "crash");
    // The agent would crash, but it's never needed: deps updated and tests
    // pass, so the update merges without review (auto_merge_deps).
    assert_eq!(runs[0]["outcome"], "merged", "{runs}");
    assert_eq!(
        std::fs::read_to_string(dir.join("deps.lock")).unwrap(),
        "v2\n"
    );
    assert_eq!(runs[0]["deps_updated"], true);
    assert!(runs[0].get("agent").is_none());
}

#[test]
fn broken_deps_are_fixed_by_the_agent() {
    let env = Env::new();
    env.json(&["init"]);
    let dir = adopt(&env, "hello");
    env.set_commands(
        &dir,
        "update_deps = \"echo v2 > deps.lock && echo BROKEN >> app.sh\"\n",
    );
    let runs = env.json_with_mode(&["tend", "hello"], "fix");
    assert_eq!(runs[0]["outcome"], "pending", "{runs}");
    let review = env.json(&["review", "hello"]);
    let diff = review["diff"].as_str().unwrap();
    assert!(diff.contains("+v2") && !diff.contains("BROKEN"), "{diff}");
}

#[test]
fn tags_and_categories() {
    let env = Env::new();
    env.json(&["init"]);
    adopt(&env, "hello");
    let cats = env.json(&["tag", "hello", "+desktop", "-fun"]);
    assert_eq!(cats, serde_json::json!(["cli", "desktop"]));
    assert_eq!(
        env.json(&["list", "--category", "desktop"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        env.json(&["list", "--category", "fun"])
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn hooks_install_and_remove_cleanly() {
    let env = Env::new();
    let hh = env.root().join("hookhome");
    std::fs::create_dir_all(hh.join(".claude")).unwrap();
    std::fs::create_dir_all(hh.join(".codex")).unwrap();
    std::fs::write(hh.join(".codex/AGENTS.md"), "# mine\n").unwrap();
    let installed = env.json(&["hook", "install"]);
    assert_eq!(installed.as_array().unwrap().len(), 2);
    assert!(hh.join(".claude/skills/perpetual-stew/SKILL.md").exists());
    assert!(
        std::fs::read_to_string(hh.join(".codex/AGENTS.md"))
            .unwrap()
            .contains("stew adopt")
    );
    env.json(&["hook", "remove"]);
    assert_eq!(
        std::fs::read_to_string(hh.join(".codex/AGENTS.md")).unwrap(),
        "# mine\n"
    );
    assert!(!hh.join(".claude/skills/perpetual-stew").exists());
}

#[test]
fn two_devices_sync_through_git() {
    let env = Env::new();
    let reg_remote = env.root().join("registry.git");
    let pkg_remote = env.root().join("hello.git");
    env.git(
        env.root(),
        &["init", "-q", "--bare", reg_remote.to_str().unwrap()],
    );
    env.git(
        env.root(),
        &["init", "-q", "--bare", pkg_remote.to_str().unwrap()],
    );

    // Device A: set up, adopt a package that has a remote.
    env.json(&["init", "--remote", reg_remote.to_str().unwrap()]);
    let dir = env.make_app("hello");
    env.git(
        &dir,
        &["remote", "add", "origin", pkg_remote.to_str().unwrap()],
    );
    env.git(&dir, &["push", "-q", "-u", "origin", "HEAD"]);
    env.json(&["adopt", dir.to_str().unwrap()]);
    env.json(&["wish", "hello", "sync me"]);
    env.json(&["sync"]);

    // Device B joins the same registry and gets the package.
    let b = Env {
        home: env.root().join("home-b"),
        tmp: tempfile::tempdir().unwrap(),
    };
    let b_cmd = |args: &[&str]| -> Value {
        let out = env
            .stew()
            .env("STEW_HOME", &b.home)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    std::fs::create_dir_all(&b.home).unwrap();
    std::fs::write(
        b.home.join("config.toml"),
        format!(
            "device = \"b\"\npackages_dir = \"{}\"\n",
            env.root().join("pkgs-b").display()
        ),
    )
    .unwrap();
    b_cmd(&["init", "--remote", reg_remote.to_str().unwrap()]);
    b_cmd(&["sync"]);
    let list = b_cmd(&["list"]);
    assert_eq!(list[0]["name"], "hello");
    let cloned = env.root().join("pkgs-b/hello");
    assert!(
        cloned.join("stew.toml").exists(),
        "package should be cloned on device b"
    );
    assert_eq!(list[0]["open_wishes"], 1);
    // Each device keeps its own state file.
    assert!(env.home.join("data/registry/devices/a.toml").exists());
    let reg_b = b.home.join("data/registry/devices");
    assert!(reg_b.join("a.toml").exists() && reg_b.join("b.toml").exists());
}

impl Env {
    fn json_with_mode(&self, args: &[&str], mode: &str) -> Value {
        let out = self
            .stew()
            .env("FAKE_MODE", mode)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "bad json from {args:?}: {e}\n{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        })
    }
}

#[test]
fn agent_editing_policy_is_never_auto_merged() {
    let env = Env::new();
    env.json(&["init"]);
    let dir = adopt(&env, "hello");
    let manifest = std::fs::read_to_string(dir.join("stew.toml")).unwrap();
    std::fs::write(
        dir.join("stew.toml"),
        manifest.replace("auto_merge = false", "auto_merge = true"),
    )
    .unwrap();
    env.git(&dir, &["commit", "-qam", "auto"]);
    env.json(&["wish", "hello", "a"]);
    let runs = env.json_with_mode(&["tend", "hello"], "cheat");
    assert_eq!(runs[0]["outcome"], "pending", "{runs}");
    assert!(runs[0]["notes"].as_str().unwrap().contains("[commands]"));
}

#[test]
fn agent_writing_outside_its_worktree_is_flagged() {
    let env = Env::new();
    env.json(&["init"]);
    let dir = adopt(&env, "hello");
    let manifest = std::fs::read_to_string(dir.join("stew.toml")).unwrap();
    std::fs::write(
        dir.join("stew.toml"),
        manifest.replace("auto_merge = false", "auto_merge = true"),
    )
    .unwrap();
    env.git(&dir, &["commit", "-qam", "auto"]);
    env.json(&["wish", "hello", "a"]);
    let runs = env.json_with_mode(&["tend", "hello"], "escape");
    assert!(dir.join("escaped.txt").exists());
    assert_eq!(
        runs[0]["outcome"], "pending",
        "escaped runs are never auto-merged: {runs}"
    );
    assert!(
        runs[0]["notes"]
            .as_str()
            .unwrap()
            .contains("outside its worktree")
    );
}

#[test]
fn adopt_refuses_subdirectories_files_and_huge_dirs() {
    let env = Env::new();
    env.json(&["init"]);
    let mono = env.make_app("mono");
    std::fs::create_dir_all(mono.join("tools/thing")).unwrap();
    std::fs::write(mono.join("tools/thing/x.sh"), "echo").unwrap();
    let out = env
        .stew()
        .args(["adopt"])
        .arg(mono.join("tools/thing"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("inside the git repository"), "{err}");
    // Nothing was committed into the parent repo.
    assert_eq!(env.git(&mono, &["rev-list", "--count", "HEAD"]), "1");

    let out = env
        .stew()
        .args(["adopt"])
        .arg(mono.join("app.sh"))
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("is a file"));

    let big = env.root().join("big");
    std::fs::create_dir_all(&big).unwrap();
    for i in 0..1600 {
        std::fs::write(big.join(format!("f{i}")), "x").unwrap();
    }
    let out = env.stew().args(["adopt"]).arg(&big).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("--force"));
    assert!(
        !big.join(".git").exists() && !big.join(".gitignore").exists(),
        "rolled back"
    );
}

#[test]
fn adopt_new_repo_ignores_build_output_and_secrets() {
    let env = Env::new();
    env.json(&["init"]);
    let dir = env.root().join("fresh");
    std::fs::create_dir_all(dir.join("target/debug")).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "[package]\nname=\"fresh\"\n").unwrap();
    std::fs::write(dir.join("target/debug/blob"), "bin").unwrap();
    std::fs::write(dir.join(".env"), "TOKEN=secret").unwrap();
    env.json(&["adopt", dir.to_str().unwrap()]);
    let files = env.git(&dir, &["ls-files"]);
    assert!(
        files.contains("Cargo.toml") && files.contains(".gitignore"),
        "{files}"
    );
    assert!(
        !files.contains("target/") && !files.contains(".env\n") && !files.ends_with(".env"),
        "{files}"
    );
}

#[test]
fn feedback_goes_to_configured_command_or_file() {
    let env = Env::new();
    env.json(&["feedback", "adopt", "was", "confusing"]);
    let file = std::fs::read_to_string(env.home.join("data/feedback.md")).unwrap();
    assert!(file.contains("adopt was confusing"), "{file}");

    let sink = env.root().join("sink.txt");
    let script = env.root().join("sink.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\necho \"$@\" >> {}\n", sink.display()),
    )
    .unwrap();
    make_executable(&script);
    let cfg = std::fs::read_to_string(env.home.join("config.toml")).unwrap();
    std::fs::write(
        env.home.join("config.toml"),
        format!(
            "feedback_command = [\"{}\", \"--tag\", \"stew\"]\n{cfg}",
            script.display()
        ),
    )
    .unwrap();
    env.json(&["feedback", "second"]);
    let got = std::fs::read_to_string(sink).unwrap();
    assert!(
        got.starts_with("--tag stew stew ") && got.contains("second"),
        "{got}"
    );
}

#[test]
fn concurrent_adopts_all_land() {
    let env = Env::new();
    env.json(&["init"]);
    let dirs: Vec<PathBuf> = (0..8).map(|i| env.make_app(&format!("app{i}"))).collect();
    let children: Vec<_> = dirs
        .iter()
        .map(|d| {
            std::process::Command::new(assert_cmd::cargo::cargo_bin("stew"))
                .env("STEW_HOME", &env.home)
                .env("GIT_CONFIG_GLOBAL", env.root().join("gitconfig"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args(["--json", "adopt"])
                .arg(d)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut c in children {
        assert!(c.wait().unwrap().success());
    }
    let list = env.json(&["list"]);
    assert_eq!(list.as_array().unwrap().len(), 8, "{list}");
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .all(|p| !p["path"].is_null())
    );
}

#[test]
fn unreachable_checkouts_still_show_wishes() {
    let env = Env::new();
    // No device in config: the name is decided once and remembered.
    let cfg = std::fs::read_to_string(env.home.join("config.toml")).unwrap();
    std::fs::write(
        env.home.join("config.toml"),
        cfg.replace("device = \"a\"\n", ""),
    )
    .unwrap();
    env.json(&["init"]);
    let device = std::fs::read_to_string(env.home.join("data/device")).unwrap();
    assert!(!device.trim().is_empty());

    let dir = adopt(&env, "hello");
    env.json(&["wish", "hello", "first"]);
    env.json(&["wish", "hello", "for a future model", "--later"]);

    let all = env.json(&["wishes"]);
    assert_eq!(all.as_array().unwrap().len(), 2, "{all}");
    assert_eq!(all[0]["package"], "hello");
    assert_eq!(all[0]["state"], "open");
    assert_eq!(all[1]["state"], "waiting");
    assert_eq!(all[1]["tried_by"][0], "fake:fake-1");

    let show = env.json(&["show", "hello"]);
    assert_eq!(
        show["runs"],
        serde_json::json!([]),
        "deferral markers aren't runs"
    );
    assert_eq!(show["wishes"][1]["state"], "waiting");

    // The checkout disappears (moved, or hidden by a sandbox).
    std::fs::rename(&dir, env.root().join("moved")).unwrap();
    let list = env.json(&["list"]);
    assert_eq!(list[0]["status"], "missing");
    assert_eq!(list[0]["open_wishes"], 2);
    assert_eq!(env.json(&["wishes", "hello"]).as_array().unwrap().len(), 2);
    let out = env.stew().args(["path", "hello"]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("stew adopt <new path>") && !err.contains("stew sync"),
        "{err}"
    );

    // Re-adopting at the new location reconnects it.
    env.json(&["adopt", env.root().join("moved").to_str().unwrap()]);
    assert_eq!(env.json(&["list"])[0]["status"], "due");
}

#[test]
fn read_only_registry_changes_nothing_and_wishes_are_idempotent() {
    let env = Env::new();
    env.json(&["init"]);
    let dir = adopt(&env, "hello");
    let first = env.json(&["wish", "hello", "Export to HTML"]);
    let again = env.json(&["wish", "hello", "export to html "]);
    assert_eq!(again["id"], first["id"]);
    assert_eq!(again["already_existed"], true);

    // Simulate a sandbox: the registry lock can't be opened for writing.
    let lock = env.home.join("data/registry/registry.lock");
    let _ = std::fs::remove_file(&lock);
    std::fs::create_dir(&lock).unwrap();
    let before = std::fs::read_to_string(dir.join("stew.toml")).unwrap();
    let out = env
        .stew()
        .args(["wish", "hello", "a new idea"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("Nothing was changed") && err.contains("stew wish hello 'a new idea'"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("stew.toml")).unwrap(),
        before
    );
    // Reading still works.
    assert_eq!(env.json(&["wishes", "hello"]).as_array().unwrap().len(), 1);
}

#[test]
fn misplaced_config_keys_are_errors() {
    let env = Env::new();
    let cfg = std::fs::read_to_string(env.home.join("config.toml")).unwrap();
    std::fs::write(
        env.home.join("config.toml"),
        format!("{cfg}\n[sync]\nfeedback_command = [\"x\"]\n"),
    )
    .unwrap();
    let out = env.stew().args(["agents"]).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown field `feedback_command`"));
}

#[test]
fn nonzero_agent_exit_with_edits_requires_review() {
    let env = Env::new();
    env.json(&["init"]);
    let dir = adopt(&env, "hello");
    // Default policy has auto_merge_deps = true, auto_merge = false.
    // Even with a passing dependency update in the same pass, edits made by an
    // agent that exits non-zero must never be misclassified as dep-only.
    env.set_commands(&dir, "update_deps = \"echo v2 > deps.lock\"\n");
    env.json(&["wish", "hello", "partial feature"]);

    let runs = env.json_with_mode(&["tend", "hello"], "dirty_exit");
    assert_eq!(runs[0]["outcome"], "pending", "{runs}");
    assert!(
        runs[0].get("wishes_completed").is_none(),
        "nonzero exit must not mark wishes completed: {runs}"
    );
    assert!(
        runs[0]["notes"]
            .as_str()
            .unwrap_or_default()
            .contains("exited with an error"),
        "{runs}"
    );
    assert!(
        !std::fs::read_to_string(dir.join("app.sh"))
            .unwrap()
            .contains("partial-edit"),
        "owner checkout must stay untouched until accepted"
    );
    env.json(&["reject", "hello"]);

    // Even with auto_merge = true, uncertain edits from a non-zero exit wait for review.
    let manifest = std::fs::read_to_string(dir.join("stew.toml")).unwrap();
    std::fs::write(
        dir.join("stew.toml"),
        manifest.replace("auto_merge = false", "auto_merge = true"),
    )
    .unwrap();
    env.git(&dir, &["commit", "-qam", "enable auto_merge"]);
    env.write_config("a", "fake-2");
    let runs = env.json_with_mode(&["tend", "hello"], "dirty_exit");
    assert_eq!(runs[0]["outcome"], "pending", "{runs}");
    assert!(
        !std::fs::read_to_string(dir.join("app.sh"))
            .unwrap()
            .contains("partial-edit")
    );
}

#[test]
fn missing_report_does_not_mark_wishes_completed() {
    let env = Env::new();
    env.json(&["init"]);
    let dir = adopt(&env, "hello");
    let manifest = std::fs::read_to_string(dir.join("stew.toml")).unwrap();
    std::fs::write(
        dir.join("stew.toml"),
        manifest.replace("auto_merge = false", "auto_merge = true"),
    )
    .unwrap();
    env.git(&dir, &["commit", "-qam", "enable auto_merge"]);
    env.json(&["wish", "hello", "do something without reporting"]);

    let runs = env.json_with_mode(&["tend", "hello"], "no_report");
    assert_eq!(runs[0]["outcome"], "pending", "{runs}");
    assert!(
        runs[0].get("wishes_completed").is_none(),
        "missing report must not infer wish completion: {runs}"
    );
    assert!(
        runs[0]["notes"]
            .as_str()
            .unwrap_or_default()
            .contains(".stew-report.json"),
        "{runs}"
    );

    env.json(&["accept", "hello"]);
    assert!(
        std::fs::read_to_string(dir.join("app.sh"))
            .unwrap()
            .contains("unreported")
    );
    let wishes = env.json(&["wishes", "hello", "--all"]);
    assert_eq!(wishes[0]["status"], "open");
}

#[test]
fn readme_manifest_example_adopts_cleanly() {
    let readme = include_str!("../README.md");
    let start = readme
        .find("```toml\n[package]\nname = \"emoji-pick\"")
        .expect("README.md should contain the emoji-pick stew.toml example");
    let rest = &readme[start + "```toml\n".len()..];
    let end = rest
        .find("\n```")
        .expect("README.md manifest code block should be closed");
    let manifest_toml = &rest[..end];

    let env = Env::new();
    env.json(&["init"]);
    let dir = env.root().join("emoji-pick");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("stew.toml"), manifest_toml).unwrap();
    env.git(&dir, &["init", "-q"]);
    env.git(&dir, &["add", "-A"]);
    env.git(&dir, &["commit", "-qm", "init"]);

    env.json(&["adopt", dir.to_str().unwrap()]);
    let show = env.json(&["show", "emoji-pick"]);
    assert_eq!(show["manifest"]["package"]["name"], "emoji-pick");
    assert_eq!(show["manifest"]["wish"][0]["added"], "2026-12-09");
}
