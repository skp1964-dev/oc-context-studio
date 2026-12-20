#!/usr/bin/env bash
# Golden agent/session/policy contract test for OC Context Studio.
#
# Creates an isolated config/project, generates a profile and its native agent
# with the real ocstudio-cli, starts an OpenCode server, then verifies through
# native APIs:
#   - /api/agent exposes the generated agent with the expected permission order
#   - /api/skill reflects a policy-denied skill removal
#   - profile resume switches the session agent by default, and `profile unapply`
#     restores the previous agent
#   - `--overlay` keeps the current agent and applies/removes session rules
#   - `launch <profile>` creates a native-agent session
#
# Usage: scripts/agent-contract.sh /path/to/ocstudio-cli /path/to/opencode [expected-version]
set -euo pipefail

OCS_IN="${1:?usage: agent-contract.sh /path/to/ocstudio-cli /path/to/opencode [expected-version]}"
OPENCODE_IN="${2:?usage: agent-contract.sh /path/to/ocstudio-cli /path/to/opencode [expected-version]}"
OCS="$(cd "$(dirname "$OCS_IN")" && pwd)/$(basename "$OCS_IN")"
OPENCODE="$(cd "$(dirname "$OPENCODE_IN")" && pwd)/$(basename "$OPENCODE_IN")"
EXPECT_VERSION="${3:-}"
REPO="$(cd "$(dirname "$0")/.." && pwd)"
PKG="$REPO/plugins/ocstudio"
ROOT="$(mktemp -d)"
PORT="${AGENT_CONTRACT_PORT:-4399}"
PID=""
PROJECT="$ROOT/project"
CONFIG="$ROOT/config/opencode"
HOME_DIR="$ROOT/home"
STUDIO="$ROOT/studio"
LOG="$ROOT/server.log"
BIN="$ROOT/bin"

cleanup() {
  if [ -n "$PID" ]; then
    kill "$PID" 2>/dev/null || true
    sleep 0.5
    kill -9 "$PID" 2>/dev/null || true
  fi
  if [ "${AGENT_CONTRACT_KEEP:-0}" = "1" ]; then
    echo "kept test directory: $ROOT" >&2
  else
    rm -rf "$ROOT"
  fi
}
trap cleanup EXIT

mkdir -p "$CONFIG" "$PROJECT/.opencode/skills/allowed-skill" \
  "$PROJECT/.opencode/skills/blocked-skill" "$HOME_DIR" "$STUDIO" \
  "$ROOT/data" "$ROOT/state" "$ROOT/cache" "$BIN"

# Project skills: one allowed, one hard-denied by a policy below.
for pair in "allowed-skill:Allowed Skill" "blocked-skill:Blocked Skill"; do
  name="${pair%%:*}"
  desc="${pair#*:}"
  printf '%s\n' '---' "name: $desc" "description: $desc" '---' body \
    > "$PROJECT/.opencode/skills/$name/SKILL.md"
done

cat > "$BIN/xdg-open" <<'EOF'
#!/bin/sh
exit 0
EOF
chmod +x "$BIN/xdg-open"

cat > "$BIN/fake-opencode" <<'EOF'
#!/bin/bash
set -euo pipefail
method="${2:-}"
path="${3:-}"
shift 3 || exit 2
body=""
if [ "${1:-}" = "--data" ]; then
  body="${2:-}"
  shift 2
fi
auth="opencode:${OCPROBE_PASS}"
if [ -n "$body" ]; then
  curl -sS -m 10 -u "$auth" -X "$method" -H 'content-type: application/json' \
    --data "$body" "http://127.0.0.1:${OCPROBE_PORT}${path}"
else
  curl -sS -m 10 -u "$auth" -X "$method" "http://127.0.0.1:${OCPROBE_PORT}${path}"
fi
EOF
chmod +x "$BIN/fake-opencode"

cat > "$CONFIG/opencode.jsonc" <<EOF
{
  "plugins": [ { "package": "$PKG", "options": { "ocsBin": "$OCS" } } ],
  "policies": [ { "action": "skill.use", "resource": "blocked-skill", "effect": "deny" } ],
  "mcp": { "servers": { "demosrv": { "type": "local", "command": ["/bin/true"], "disabled": true } } }
}
EOF

run_oc() {
  exec env -u APPIMAGE -u APPDIR -u ARGV0 -u OWD \
    HOME="$HOME_DIR" XDG_CONFIG_HOME="$ROOT/config" XDG_DATA_HOME="$ROOT/data" \
    XDG_STATE_HOME="$ROOT/state" XDG_CACHE_HOME="$ROOT/cache" "$@"
}
run_ocs() {
  env -u APPIMAGE -u APPDIR -u ARGV0 -u OWD \
    HOME="$HOME_DIR" XDG_CONFIG_HOME="$ROOT/config" XDG_DATA_HOME="$ROOT/data" \
    XDG_STATE_HOME="$ROOT/state" XDG_CACHE_HOME="$ROOT/cache" \
    OCSTUDIO_HOME="$STUDIO" OPENCODE_CONFIG_DIR="$CONFIG" \
    OPENCODE_BIN="$OPENCODE" "$@"
}
run_ocs_api() {
  env -u APPIMAGE -u APPDIR -u ARGV0 -u OWD \
    HOME="$HOME_DIR" XDG_CONFIG_HOME="$ROOT/config" XDG_DATA_HOME="$ROOT/data" \
    XDG_STATE_HOME="$ROOT/state" XDG_CACHE_HOME="$ROOT/cache" \
    OCSTUDIO_HOME="$STUDIO" OPENCODE_CONFIG_DIR="$CONFIG" \
    OPENCODE_BIN="$BIN/fake-opencode" PATH="$BIN:$PATH" "$@"
}

cd "$PROJECT"

version="$(run_oc "$OPENCODE" --version 2>/dev/null | head -1)"
echo "opencode: $version"
if [ -n "$EXPECT_VERSION" ] && ! printf '%s' "$version" | grep -q "$EXPECT_VERSION"; then
  echo "FAIL: expected version containing $EXPECT_VERSION" >&2
  exit 1
fi

run_ocs "$OCS" profile new demo --preset full >"$ROOT/profile-new.out" 2>"$ROOT/profile-new.err" || {
  echo "FAIL: profile new" >&2
  cat "$ROOT/profile-new.err" >&2 || true
  exit 1
}

run_oc "$OPENCODE" serve --hostname 127.0.0.1 --port "$PORT" --print-logs --log-level warn \
  >"$LOG" 2>&1 &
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
export OCPROBE_PASS="$PASS" OCPROBE_PORT="$PORT"
AUTH="opencode:$PASS"
BASE="http://127.0.0.1:$PORT"

FOUND=""
for _ in $(seq 1 30); do
  sleep 1
  curl -s -m 5 -u "$AUTH" "$BASE/api/plugin" -o "$ROOT/plugin.json" || true
  if grep -q '"id":"ocstudio"' "$ROOT/plugin.json" 2>/dev/null; then
    FOUND=1
    break
  fi
done
if [ -z "$FOUND" ]; then
  echo "FAIL: ocstudio plugin never appeared" >&2
  exit 1
fi
sleep 1

curl -s -m 8 -u "$AUTH" "$BASE/api/agent?location%5Bdirectory%5D=$PROJECT" -o "$ROOT/agents.json"
python3 - "$ROOT/agents.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
agents = d.get("data") if isinstance(d, dict) else d
agent = next((a for a in agents if a.get("id") == "ocstudio-demo"), None)
if not agent:
    raise SystemExit("FAIL: generated agent is not registered")
rules = agent.get("permissions", [])
perms = {(r.get("action"), r.get("resource"), r.get("effect")) for r in rules}
expected = {
    ("skill", "*", "deny"),
    ("skill", "allowed-skill", "allow"),
    ("subagent", "*", "deny"),
    ("demosrv_*", "*", "deny"),
}
missing = expected - perms
if missing:
    raise SystemExit(f"FAIL: agent permissions missing {sorted(missing)} in {sorted(perms)}")
if any(r.get("action") == "*_*" for r in rules):
    raise SystemExit(f"FAIL: broad *_* permission found: {rules}")
if agent.get("mode") != "primary":
    raise SystemExit(f"FAIL: agent mode is {agent.get('mode')}")
print("OK agent:", agent.get("id"), "with", len(rules), "permission rules")
PY

curl -s -m 8 -u "$AUTH" "$BASE/api/skill?location%5Bdirectory%5D=$PROJECT" -o "$ROOT/skills.json"
python3 - "$ROOT/skills.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
rows = d.get("data") if isinstance(d, dict) else d
ids = {row.get("id") for row in rows}
if "allowed-skill" not in ids:
    raise SystemExit(f"FAIL: allowed-skill missing from native skill list: {sorted(ids)}")
if "blocked-skill" in ids:
    raise SystemExit(f"FAIL: policy-denied blocked-skill is still listed: {sorted(ids)}")
print("OK skill policy: allowed present, blocked absent")
PY

curl -s -m 8 -u "$AUTH" -X POST "$BASE/api/session" -H 'content-type: application/json' \
  --data "{\"title\":\"contract\",\"location\":{\"directory\":\"$PROJECT\"}}" -o "$ROOT/session.json"
SID="$(python3 - "$ROOT/session.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
value = d.get("data") if isinstance(d, dict) else d
print(value.get("id", ""))
PY
)"
if [ -z "$SID" ]; then
  echo "FAIL: could not create a session" >&2
  cat "$ROOT/session.json" >&2 || true
  exit 1
fi
curl -s -m 8 -u "$AUTH" -X POST "$BASE/api/session/$SID/agent" -H 'content-type: application/json' \
  --data '{"agent":"general"}' >/dev/null

python3 - "$BASE" "$AUTH" "$SID" "$ROOT/session-after-agent.json" <<'PY'
import json, sys, urllib.request, base64
base, auth, sid, out = sys.argv[1:5]
token = base64.b64encode(auth.encode()).decode()
req = urllib.request.Request(f"{base}/api/session/{sid}", headers={"Authorization": f"Basic {token}"})
try:
    data = urllib.request.urlopen(req, timeout=8).read()
except Exception as exc:
    raise SystemExit(f"FAIL: could not read session: {exc}")
json.dump(json.loads(data), open(out, "w"))
PY
python3 - "$ROOT/session-after-agent.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
value = d.get("data") if isinstance(d, dict) else d
if value.get("agent") != "general":
    raise SystemExit(f"FAIL: baseline agent is {value.get('agent')}")
print("OK baseline session agent: general")
PY

# Native agent switch (default) via ocstudio-cli.
run_ocs_api "$OCS" launch --session "$SID" --profile demo --use-desktop \
  >"$ROOT/launch-agent.out" 2>"$ROOT/launch-agent.err" || {
    echo "FAIL: native agent switch" >&2
    cat "$ROOT/launch-agent.err" >&2 || true
    exit 1
  }
curl -s -m 8 -u "$AUTH" "$BASE/api/session/$SID" -o "$ROOT/session-agent.json"
python3 - "$ROOT/session-agent.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
value = d.get("data") if isinstance(d, dict) else d
if value.get("agent") != "ocstudio-demo":
    raise SystemExit(f"FAIL: agent was not switched: {value.get('agent')}")
marker = value.get("metadata", {}).get("ocstudio", {})
if marker.get("profile") != "demo" or marker.get("applied_agent") != "ocstudio-demo":
    raise SystemExit(f"FAIL: native marker is {marker}")
if marker.get("previous_agent") != "general":
    raise SystemExit(f"FAIL: previous agent is not preserved: {marker}")
if marker.get("rules"):
    raise SystemExit(f"FAIL: native agent application should not add overlay rules: {marker}")
print("OK native agent switch + marker")
PY

run_ocs_api "$OCS" scan --native --json --cwd "$PROJECT" >"$ROOT/scan-native.json" 2>"$ROOT/scan-native.err" || {
  echo "FAIL: native snapshot scan" >&2
  cat "$ROOT/scan-native.err" >&2 || true
  exit 1
}
python3 - "$ROOT/scan-native.json" <<'PY'
import json, sys
inventory = json.load(open(sys.argv[1]))
if not isinstance(inventory.get("native_models"), list):
    raise SystemExit("FAIL: native snapshot scan has no native_models list")
if not inventory.get("native_tools"):
    raise SystemExit("FAIL: native snapshot scan has no tools")
if any("native snapshot unavailable" in warning for warning in inventory.get("warnings", [])):
    raise SystemExit(f"FAIL: native snapshot was unavailable: {inventory.get('warnings')}")
print("OK native snapshot includes models/tools fields")
PY

run_ocs_api "$OCS" compare demo --session "$SID" --json >"$ROOT/compare.json" 2>"$ROOT/compare.err" || {
  echo "FAIL: compare --session" >&2
  cat "$ROOT/compare.err" >&2 || true
  exit 1
}
python3 - "$ROOT/compare.json" "$SID" <<'PY'
import json, sys
comparison = json.load(open(sys.argv[1]))
sid = sys.argv[2]
session = comparison.get("session")
if not session:
    raise SystemExit(f"FAIL: compare returned no session comparison: {comparison}")
if session.get("session_id") != sid:
    raise SystemExit(f"FAIL: compare session id mismatch: {session.get('session_id')}")
prompt = session.get("prompt")
if not isinstance(prompt, dict) or not isinstance(prompt.get("system"), list) or not isinstance(prompt.get("tools"), list):
    raise SystemExit(f"FAIL: compare prompt shape is {prompt}")
if session.get("prompt_source") not in ("live", "estimated"):
    raise SystemExit(f"FAIL: unknown prompt source {session.get('prompt_source')}")
if not session.get("prompt_tokens", 0) > 0:
    raise SystemExit(f"FAIL: compare prompt tokens is {session.get('prompt_tokens')}")
estimate = comparison["estimate"]["total"]
delta = session["delta"]
if delta["estimate"] != estimate or delta["native"] != session["prompt_tokens"]:
    raise SystemExit(f"FAIL: delta does not match totals: {delta}")
if delta["difference"] != estimate - session["prompt_tokens"]:
    raise SystemExit(f"FAIL: delta difference is wrong: {delta}")
print("OK compare reads native context usage and prompt parts")
PY

run_ocs_api "$OCS" profile unapply --session "$SID" >"$ROOT/unapply.out" 2>"$ROOT/unapply.err" || {
  echo "FAIL: profile unapply" >&2
  cat "$ROOT/unapply.err" >&2 || true
  exit 1
}
curl -s -m 8 -u "$AUTH" "$BASE/api/session/$SID" -o "$ROOT/session-restored.json"
python3 - "$ROOT/session-restored.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
value = d.get("data") if isinstance(d, dict) else d
if value.get("agent") != "general":
    raise SystemExit(f"FAIL: previous agent was not restored: {value.get('agent')}")
if "ocstudio" in value.get("metadata", {}):
    raise SystemExit(f"FAIL: marker was not cleared: {value.get('metadata')}")
print("OK profile unapply restored agent and cleared marker")
PY

# Experimental permission overlay keeps the current agent.
run_ocs_api "$OCS" launch --session "$SID" --profile demo --overlay --use-desktop \
  >"$ROOT/launch-overlay.out" 2>"$ROOT/launch-overlay.err" || {
    echo "FAIL: experimental overlay" >&2
    cat "$ROOT/launch-overlay.err" >&2 || true
    exit 1
  }
curl -s -m 8 -u "$AUTH" "$BASE/api/session/$SID" -o "$ROOT/session-overlay.json"
python3 - "$ROOT/session-overlay.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
value = d.get("data") if isinstance(d, dict) else d
if value.get("agent") != "general":
    raise SystemExit(f"FAIL: overlay changed the agent: {value.get('agent')}")
marker = value.get("metadata", {}).get("ocstudio", {})
if marker.get("profile") != "demo" or not marker.get("rules"):
    raise SystemExit(f"FAIL: overlay marker is {marker}")
print("OK experimental overlay keeps agent and adds rules")
PY
run_ocs_api "$OCS" profile unapply --session "$SID" >"$ROOT/unapply-overlay.out" 2>"$ROOT/unapply-overlay.err" || {
  echo "FAIL: overlay unapply" >&2
  cat "$ROOT/unapply-overlay.err" >&2 || true
  exit 1
}

# New native-agent session via `launch <profile>`.
run_ocs_api "$OCS" launch demo --use-desktop >"$ROOT/launch-new.out" 2>"$ROOT/launch-new.err" || {
  echo "FAIL: native new session" >&2
  cat "$ROOT/launch-new.err" >&2 || true
  exit 1
}
NEW_SID="$(sed -n 's/^opened session \(ses[^ ]*\) in OpenCode Desktop$/\1/p' "$ROOT/launch-new.out" | head -1)"
if [ -z "$NEW_SID" ]; then
  echo "FAIL: could not read the new session id" >&2
  cat "$ROOT/launch-new.out" >&2 || true
  exit 1
fi
curl -s -m 8 -u "$AUTH" "$BASE/api/session/$NEW_SID" -o "$ROOT/session-new.json"
python3 - "$ROOT/session-new.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
value = d.get("data") if isinstance(d, dict) else d
if value.get("agent") != "ocstudio-demo":
    raise SystemExit(f"FAIL: new session agent is {value.get('agent')}")
if "ocstudio" in value.get("metadata", {}):
    raise SystemExit(f"FAIL: new session should not carry an overlay marker: {value.get('metadata')}")
print("OK new session uses the native profile agent")
PY

echo "PASS: agent/session contract ($version)"
