# Record a 30-second Stew demo

Register a tiny emoji picker, ask for fuzzy search, then see the wish in the status table. You'll need Bash, Git and Rust. No coding agent or remote is required.

From the checkout root, run `cargo build --locked --target-dir target` before recording. Set your terminal to about 110 columns by 30 rows and increase the font size. Start a screen recording of just the terminal, then paste the whole block.

```bash
env -i PATH="$PATH" TERM="${TERM:-xterm}" bash -eu <<'DEMO'
bin="$PWD/target/debug/stew"
test -x "$bin"
demo=$(mktemp -d /tmp/stew.XXXXXX)
trap 'rm -rf "$demo"' EXIT
cd "$demo"
export HOME="$demo" STEW_HOME="$demo/registry" GIT_CONFIG_NOSYSTEM=1
mkdir "$STEW_HOME" emoji-pick
echo 'device = "demo"' > "$STEW_HOME/config.toml"
echo '<button>👍</button>' > emoji-pick/index.html
show() {
  printf '\n$ stew'
  for arg in "$@"; do
    if [[ $arg == *" "* ]]; then printf ' "%s"' "$arg"; else printf ' %s' "$arg"; fi
  done
  printf '\n'
  sleep 2
  "$bin" "$@"
}
clear
show init
sleep 4
show adopt emoji-pick -c desktop
sleep 7
clear
show wish emoji-pick "Find 👍 when I type thmb"
sleep 4
show status
sleep 7
DEMO
```

Trim from the first `$ stew init` prompt through the last table. Look for `emoji-pick` with **1** under **WISHES**. The `due` status means maintenance hasn't run yet.

The demo uses only the checkout binary. The temporary directory, missing tests and missing remote explain the adoption warnings. The shell deletes the sample app and its private `STEW_HOME` on exit.
