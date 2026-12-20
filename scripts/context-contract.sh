#!/usr/bin/env bash
# Contract test for native model metadata, window hints and the estimate-vs-
# native comparison using a cached native snapshot (no live OpenCode server).
#
# Usage: scripts/context-contract.sh /path/to/ocstudio-cli
set -euo pipefail

OCS_IN="${1:?usage: context-contract.sh /path/to/ocstudio-cli}"
OCS="$(cd "$(dirname "$OCS_IN")" && pwd)/$(basename "$OCS_IN")"
ROOT="$(mktemp -d)"
HOME_DIR="$ROOT/home"
CONFIG="$ROOT/config/opencode"
STUDIO="$ROOT/studio"
PROJECT="$ROOT/project"

cleanup() {
  if [ "${CONTEXT_CONTRACT_KEEP:-0}" = "1" ]; then
    echo "kept test directory: $ROOT" >&2
  else
    rm -rf "$ROOT"
  fi
}
trap cleanup EXIT

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

mkdir -p "$HOME_DIR" "$CONFIG" "$STUDIO" "$PROJECT" "$ROOT/data" "$ROOT/state" "$ROOT/cache"
printf '{}\n' > "$CONFIG/opencode.jsonc"

run_ocs() {
  env -u APPIMAGE -u APPDIR -u ARGV0 -u OWD \
    HOME="$HOME_DIR" XDG_CONFIG_HOME="$ROOT/config" XDG_DATA_HOME="$ROOT/data" \
    XDG_STATE_HOME="$ROOT/state" XDG_CACHE_HOME="$ROOT/cache" \
    OCSTUDIO_HOME="$STUDIO" OPENCODE_CONFIG_DIR="$CONFIG" "$@"
}

cd "$PROJECT"

# A fresh native snapshot carrying model metadata (the model list itself is
# supplied by the live plugin RPC in normal operation).
NOW="$(date +%s)"
cat > "$STUDIO/native-snapshot.json" <<EOF
{
  "version": 4,
  "captured_at": $NOW,
  "tools": [],
  "skills": [],
  "policies": [],
  "models": [
    {
      "provider": "test",
      "id": "demo",
      "name": "Test Demo",
      "context": 200000,
      "input": null,
      "output": 32000
    }
  ]
}
EOF

run_ocs "$OCS" profile new demo --preset empty > /dev/null
run_ocs "$OCS" profile set demo --model test/demo --window 128000 > /dev/null

run_ocs "$OCS" doctor demo > "$ROOT/doctor-before.out"
grep -q "Profile window differs from native model metadata" "$ROOT/doctor-before.out" \
  || fail "doctor did not warn about the configured/native window mismatch"
run_ocs "$OCS" budget demo > "$ROOT/budget.out"
grep -q "native window" "$ROOT/budget.out" || fail "budget does not show the native window"
grep -q "200000" "$ROOT/budget.out" || fail "budget does not show the native window size"
grep -q "window auto" "$ROOT/budget.out" || fail "budget has no window-auto hint"

run_ocs "$OCS" compare demo --json > "$ROOT/compare.json"
python3 - "$ROOT/compare.json" <<'PY'
import json, sys
comparison = json.load(open(sys.argv[1]))
assert comparison["model"] == "test/demo", comparison["model"]
assert comparison["configured_window"] == 128000
assert comparison["native_window"] == 200000
assert comparison["native_window_source"] == "model metadata"
assert comparison["native_model"]["provider"] == "test"
assert comparison["native_model"]["id"] == "demo"
assert comparison["native_model"]["context"] == 200000
assert comparison["estimate"]["total"] > 0
assert comparison["session"] is None
assert any("no session" in warning for warning in comparison["warnings"])
expected = comparison["estimate"]["total"] / 200000
assert abs(comparison["native_window_percent"] - expected) < 1e-6
print("OK compare uses native model metadata without a session")
PY

run_ocs "$OCS" profile set demo --window auto > /dev/null
python3 - "$STUDIO/profiles/demo.json" <<'PY'
import json, sys
profile = json.load(open(sys.argv[1]))
assert profile["model"] == "test/demo"
assert profile["model_context"] == 200000, profile["model_context"]
print("OK profile set --window auto adopts native model metadata")
PY

run_ocs "$OCS" doctor demo > "$ROOT/doctor-after.out"
if grep -q "Profile window differs from native model metadata" "$ROOT/doctor-after.out"; then
  fail "doctor still warns after adopting the native window"
fi

run_ocs "$OCS" compare demo --json > "$ROOT/compare-after.json"
python3 - "$ROOT/compare-after.json" <<'PY'
import json, sys
comparison = json.load(open(sys.argv[1]))
assert comparison["configured_window"] == 200000
assert comparison["native_window"] == 200000
assert comparison["native_window_source"] == "model metadata"
print("OK compare reflects the adopted window")
PY

if run_ocs "$OCS" profile set demo --window abc > "$ROOT/invalid-window.out" 2>&1; then
  fail "profile set accepted a non-numeric window"
fi
if run_ocs "$OCS" profile set demo --window 0 > "$ROOT/zero-window.out" 2>&1; then
  fail "profile set accepted a zero window"
fi

run_ocs "$OCS" profile new missing --preset empty > /dev/null
if run_ocs "$OCS" profile set missing --model missing/model --window auto \
  > "$ROOT/missing-model.out" 2>&1; then
  fail "window auto succeeded without native model metadata"
fi

echo "PASS: native context comparison contract"
