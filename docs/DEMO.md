# 30-second local demo

Try `stew` in an isolated temporary registry: register a tiny sample app, add a
wish, and inspect the status table. You only need Bash, Git, and Rust; no coding
agent or remote repository is required.

From the repository root, build the debug binary first:

```sh
cargo build --locked --target-dir target
```

Then run the self-contained demo block below:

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
  sleep 1
  "$bin" "$@"
}
show init
show adopt emoji-pick -c desktop
show wish emoji-pick "Find 👍 when I type thmb"
show status
DEMO
```

In the final `stew status` table, `emoji-pick` appears with **1** under
**WISHES** and status `due` (meaning maintenance has not run yet).

The demo uses only the local checkout binary. Adoption warnings about the
temporary path, missing tests, and missing remote are expected for this minimal
example, and the script deletes both the sample app and its temporary
`STEW_HOME` on exit.
