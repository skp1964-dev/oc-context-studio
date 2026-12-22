#!/usr/bin/env bash
# Contract test for the consolidated ocstudio plugin package.
#
# Loads plugins/ocstudio in an isolated OpenCode server (temp XDG roots, never
# the user's config or sessions), asserts the native plugin inventory exposes
# server+rpc+gui, and calls one typed RPC method through the HTTP API.
#
# Usage: scripts/plugin-contract.sh /path/to/opencode [expected-version]
#   e.g. scripts/plugin-contract.sh /usr/share/opencode-dev/opencode-cli dev-1500
#        scripts/plugin-contract.sh /tmp/opencode-2.6.4/opencode 2.6.4
set -euo pipefail

OPENCODE="${1:?usage: plugin-contract.sh /path/to/opencode [expected-version]}"
EXPECT_VERSION="${2:-}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# PLUGIN_CONTRACT_PKG lets the test run against an installed copy of the
# package (e.g. an npm-installed node_modules/ocstudio-plugin) instead of the
# source tree, to verify what users actually get from the registry.
PKG="${PLUGIN_CONTRACT_PKG:-$ROOT/plugins/ocstudio}"
TMP="$(mktemp -d)"
PORT="${PLUGIN_CONTRACT_PORT:-4397}"
PID=""

cleanup() {
  if [ -n "$PID" ]; then
    kill "$PID" 2>/dev/null || true
    sleep 0.5
    kill -9 "$PID" 2>/dev/null || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

mkdir -p "$TMP/config/opencode" "$TMP/data" "$TMP/state" "$TMP/cache" "$TMP/bin"

# Keep the isolated XDG roots scoped to OpenCode. Exporting them globally would
# change how other tools on this machine (mise shims, for example) resolve their
# own configuration.
run_oc() {
  # exec makes the backgrounded function's PID the OpenCode process itself,
  # so the cleanup trap kills the server instead of an intermediate shell.
  exec env -u APPIMAGE -u APPDIR -u ARGV0 -u OWD \
    XDG_CONFIG_HOME="$TMP/config" \
    XDG_DATA_HOME="$TMP/data" \
    XDG_STATE_HOME="$TMP/state" \
    XDG_CACHE_HOME="$TMP/cache" \
    "$@"
}

cat > "$TMP/bin/ocstudio-cli" <<'STUB'
#!/bin/sh
if [ "$1" = "profile" ] && [ "$2" = "list" ]; then
  printf '[]\n'
  exit 0
fi
if [ "$1" = "agent" ] && [ "$2" = "render" ]; then
  printf '{"name":"ocstudio-contract","description":"contract agent","mode":"primary","permissions":[{"action":"skill","resource":"*","effect":"deny"}]}\n'
  exit 0
fi
printf 'stub\n'
STUB
chmod +x "$TMP/bin/ocstudio-cli"

cat > "$TMP/config/opencode/opencode.jsonc" <<JSONC
{ "plugins": [ { "package": "$PKG", "options": { "ocsBin": "$TMP/bin/ocstudio-cli" } } ] }
JSONC

version="$(run_oc "$OPENCODE" --version 2>/dev/null | head -1)"
echo "opencode: $version"
if [ -n "$EXPECT_VERSION" ] && ! printf '%s' "$version" | grep -q "$EXPECT_VERSION"; then
  echo "FAIL: expected version containing $EXPECT_VERSION" >&2
  exit 1
fi

LOG="$TMP/server.log"
run_oc "$OPENCODE" serve \
  --hostname 127.0.0.1 --port "$PORT" --print-logs --log-level warn > "$LOG" 2>&1 &
PID=$!

PASS=""
for _ in $(seq 1 40); do
  sleep 0.5
  PASS="$(sed -n 's/^server password //p' "$LOG" | head -1 || true)"
  if [ -n "$PASS" ]; then
    break
  fi
done
if [ -z "$PASS" ]; then
  echo "FAIL: server did not print a password" >&2
  tail -5 "$LOG" >&2 || true
  exit 1
fi

BODY=""
FOUND=""
for _ in $(seq 1 30); do
  sleep 1
  BODY="$(curl -s -m 5 -u "opencode:$PASS" "http://127.0.0.1:$PORT/api/plugin" || true)"
  if printf '%s' "$BODY" | grep -q '"id":"ocstudio"'; then
    FOUND=1
    break
  fi
done
if [ -z "$FOUND" ]; then
  echo "FAIL: ocstudio plugin never appeared in /api/plugin" >&2
  printf '%s' "$BODY" | head -c 400 >&2 || true
  echo >&2
  exit 1
fi

printf '%s' "$BODY" > "$TMP/plugin.json"
python3 - "$TMP/plugin.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
entries = [x for x in d.get("data", []) if x.get("id") == "ocstudio"]
if not entries:
    raise SystemExit("FAIL: ocstudio plugin is not listed")
features = entries[0].get("features", {})
if not (features.get("server") and features.get("rpc") and features.get("gui")):
    raise SystemExit(f"FAIL: features are {features}")
if entries[0].get("state", {}).get("status") != "active":
    raise SystemExit(f"FAIL: state is {entries[0].get('state')}")
print("OK plugin features:", ",".join(sorted(features)))
PY

RPC="$(curl -s -m 10 -u "opencode:$PASS" -X POST \
  "http://127.0.0.1:$PORT/api/rpc/ocstudio/listProfiles" \
  -H 'content-type: application/json' --data '{"input":{}}')"
printf '%s' "$RPC" > "$TMP/rpc.json"
python3 - "$TMP/rpc.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
text = d.get("output", {}).get("text")
if text != "[]":
    raise SystemExit(f"FAIL: RPC listProfiles returned {d}")
print("OK RPC listProfiles")
PY

AGENT="$(curl -s -m 10 -u "opencode:$PASS" -X POST \
  "http://127.0.0.1:$PORT/api/rpc/ocstudio/registerProfileAgent" \
  -H 'content-type: application/json' --data '{"input":{"name":"contract"}}')"
printf '%s' "$AGENT" > "$TMP/agent.json"
python3 - "$TMP/agent.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
text = (d.get("output") or {}).get("text")
if text != "ocstudio-contract":
    raise SystemExit(f"FAIL: RPC registerProfileAgent returned {d}")
print("OK RPC registerProfileAgent")
PY

SKILLS="$(curl -s -m 10 -u "opencode:$PASS" -X POST \
  "http://127.0.0.1:$PORT/api/rpc/ocstudio/skills" \
  -H 'content-type: application/json' --data '{"input":{}}')"
printf '%s' "$SKILLS" > "$TMP/skills.json"
python3 - "$TMP/skills.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
text = d.get("output", {}).get("text")
skills = json.loads(text) if isinstance(text, str) else text
if not isinstance(skills, list):
    raise SystemExit(f"FAIL: RPC skills returned {d}")
print("OK RPC skills:", len(skills), "entries")
PY

SNAP="$(curl -s -m 10 -u "opencode:$PASS" -X POST \
  "http://127.0.0.1:$PORT/api/rpc/ocstudio/snapshot" \
  -H 'content-type: application/json' --data '{"input":{}}')"
printf '%s' "$SNAP" > "$TMP/snapshot.json"
python3 - "$TMP/snapshot.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
text = d.get("output", {}).get("text")
value = json.loads(text) if isinstance(text, str) else text
if (
    not isinstance(value, dict)
    or value.get("version") != 1
    or not isinstance(value.get("tools"), list)
    or not isinstance(value.get("skills"), list)
    or not isinstance(value.get("models"), list)
):
    raise SystemExit(f"FAIL: RPC snapshot returned {d}")
for model in value["models"]:
    if not isinstance(model, dict) or not model.get("provider") or not model.get("id"):
        raise SystemExit(f"FAIL: malformed model snapshot entry {model}")
print(
    "OK RPC snapshot:",
    len(value["tools"]),
    "tools,",
    len(value["skills"]),
    "skills,",
    len(value["models"]),
    "models",
)
PY

echo "PASS: plugin contract ($version)"
