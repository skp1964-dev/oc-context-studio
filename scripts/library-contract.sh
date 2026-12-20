#!/usr/bin/env bash
# Contract test for native-first skill/MCP onboarding and legacy migration.
#
# Runs entirely against isolated HOME/XDG/OCSTUDIO_HOME directories: skills are
# written to the native skills root, MCP servers to the native config, and the
# studio catalog supplies provenance. Legacy library entries are migrated via
# `library project` with conflict/backup checks.
#
# Usage: scripts/library-contract.sh /path/to/ocstudio-cli [expected-version]
set -euo pipefail

OCS_IN="${1:?usage: library-contract.sh /path/to/ocstudio-cli [expected-version]}"
OCS="$(cd "$(dirname "$OCS_IN")" && pwd)/$(basename "$OCS_IN")"
ROOT="$(mktemp -d)"
CONFIG="$ROOT/config/opencode"
HOME_DIR="$ROOT/home"
STUDIO="$ROOT/studio"
PROJECT="$ROOT/project"
CATALOG="$STUDIO/library/catalog.json"
NATIVE_CONFIG="$CONFIG/opencode.jsonc"
NATIVE_SKILLS="$CONFIG/skills"

cleanup() {
  if [ "${LIBRARY_CONTRACT_KEEP:-0}" = "1" ]; then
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

mkdir -p "$CONFIG" "$HOME_DIR" "$STUDIO" "$PROJECT" "$ROOT/data" "$ROOT/state" "$ROOT/cache" \
  "$ROOT/sources/local-skill" "$STUDIO/library/skills/legacy-skill" \
  "$STUDIO/library/skills/native-conflict"
printf '{}\n' > "$NATIVE_CONFIG"

# Allow the JSON assertions below to read OpenCode JSONC (comments/trailing commas).
cat > "$ROOT/sitecustomize.py" <<'PY'
import json, re
_orig_loads = json.loads

def _strip_jsonc(text):
    out = []
    i = 0
    in_string = False
    escaped = False
    while i < len(text):
        c = text[i]
        if in_string:
            out.append(c)
            if escaped:
                escaped = False
            elif c == "\\":
                escaped = True
            elif c == '"':
                in_string = False
            i += 1
            continue
        if c == '"':
            in_string = True
            out.append(c)
            i += 1
            continue
        if c == "/" and i + 1 < len(text) and text[i + 1] == "/":
            i += 2
            while i < len(text) and text[i] != "\n":
                i += 1
            continue
        if c == "/" and i + 1 < len(text) and text[i + 1] == "*":
            i += 2
            while i + 1 < len(text) and not (text[i] == "*" and text[i + 1] == "/"):
                i += 1
            i = min(len(text), i + 2)
            continue
        out.append(c)
        i += 1
    return re.sub(r",(\s*[}\]])", r"\1", "".join(out))

def _load(fp, *args, **kwargs):
    text = fp.read()
    try:
        return _orig_loads(text, *args, **kwargs)
    except Exception:
        return _orig_loads(_strip_jsonc(text), *args, **kwargs)

json.load = _load
PY
export PYTHONPATH="$ROOT${PYTHONPATH:+:$PYTHONPATH}"

cat > "$ROOT/sources/local-skill/SKILL.md" <<'EOF'
---
name: local-skill
description: A locally installed contract skill
---
body
EOF
cat > "$STUDIO/library/skills/legacy-skill/SKILL.md" <<'EOF'
---
name: legacy-skill
description: A legacy library skill
---
legacy
EOF
cat > "$STUDIO/library/skills/native-conflict/SKILL.md" <<'EOF'
---
name: native-conflict
description: Legacy version of the conflicting skill
---
legacy-native-conflict
EOF

run_ocs() {
  env -u APPIMAGE -u APPDIR -u ARGV0 -u OWD \
    HOME="$HOME_DIR" XDG_CONFIG_HOME="$ROOT/config" XDG_DATA_HOME="$ROOT/data" \
    XDG_STATE_HOME="$ROOT/state" XDG_CACHE_HOME="$ROOT/cache" \
    OCSTUDIO_HOME="$STUDIO" OPENCODE_CONFIG_DIR="$CONFIG" "$@"
}

cd "$PROJECT"

# --- Skill onboarding -------------------------------------------------------
run_ocs "$OCS" skill add "$ROOT/sources/local-skill" >"$ROOT/skill-add.out"
[ -f "$NATIVE_SKILLS/local-skill/SKILL.md" ] || fail "skill add did not write the native root"
run_ocs "$OCS" skill new made-skill --description "Made for the contract test" >"$ROOT/skill-new.out"
[ -f "$NATIVE_SKILLS/made-skill/SKILL.md" ] || fail "skill new did not write the native root"
run_ocs "$OCS" skill list >"$ROOT/skill-list.out"
grep -q "local-skill" "$ROOT/skill-list.out" || fail "skill list omits local-skill"
grep -q "made-skill" "$ROOT/skill-list.out" || fail "skill list omits made-skill"

python3 - "$CATALOG" <<'PY'
import json, sys
catalog = json.load(open(sys.argv[1]))
assert catalog["version"] == 1
for skill in ("local-skill", "made-skill"):
    assert skill in catalog["skills"], f"{skill} missing from catalog"
    assert catalog["skills"][skill]["source"]
print("OK native skill installs + catalog")
PY
[ "$(stat -c '%a' "$CATALOG")" = "600" ] || fail "catalog mode is not 0600"

run_ocs "$OCS" scan --json > "$ROOT/scan-skills.json"
python3 - "$ROOT/scan-skills.json" <<'PY'
import json, sys
inventory = json.load(open(sys.argv[1]))
ids = {skill["id"] for skill in inventory.get("skills", [])}
for skill in ("local-skill", "made-skill"):
    assert skill in ids, f"{skill} not in inventory: {sorted(ids)}"
print("OK inventory sees native skills")
PY

run_ocs "$OCS" skill remove local-skill > /dev/null
[ ! -e "$NATIVE_SKILLS/local-skill" ] || fail "skill remove left the native directory"
python3 - "$CATALOG" <<'PY'
import json, sys
catalog = json.load(open(sys.argv[1]))
assert "local-skill" not in catalog["skills"]
assert "made-skill" in catalog["skills"]
print("OK skill remove updates native root + catalog")
PY

mkdir -p "$NATIVE_SKILLS/user-skill"
printf '%s\n' '---' 'name: user-skill' 'description: A user-managed skill' '---' user > "$NATIVE_SKILLS/user-skill/SKILL.md"
if run_ocs "$OCS" skill remove user-skill >"$ROOT/untracked-skill.out" 2>&1; then
  fail "skill remove deleted an untracked native skill"
fi
[ -f "$NATIVE_SKILLS/user-skill/SKILL.md" ] || fail "untracked user skill was deleted"

# --- MCP onboarding ---------------------------------------------------------
run_ocs "$OCS" mcp add-local demosrv -- /bin/true >"$ROOT/mcp-add.out"
python3 - "$NATIVE_CONFIG" "$CATALOG" <<'PY'
import json, sys
config = json.load(open(sys.argv[1]))
server = config["mcp"]["servers"]["demosrv"]
assert server["disabled"] is True, server
catalog = json.load(open(sys.argv[2]))
assert "demosrv" in catalog["servers"]
print("OK mcp add-local writes native config disabled by default")
PY
run_ocs "$OCS" mcp list >"$ROOT/mcp-list-disabled.out"
grep -q "demosrv.*disabled" "$ROOT/mcp-list-disabled.out" || fail "mcp list does not show demosrv disabled"

run_ocs "$OCS" mcp enable demosrv > /dev/null
python3 - "$NATIVE_CONFIG" <<'PY'
import json, sys
config = json.load(open(sys.argv[1]))
assert config["mcp"]["servers"]["demosrv"]["disabled"] is False
print("OK mcp enable flips the native flag")
PY
run_ocs "$OCS" mcp list >"$ROOT/mcp-list-enabled.out"
grep -q "demosrv.*enabled" "$ROOT/mcp-list-enabled.out" || fail "mcp list does not show demosrv enabled"

run_ocs "$OCS" mcp add-remote remote-srv --url https://example.invalid/mcp --enable >"$ROOT/mcp-add-remote.out"
python3 - "$NATIVE_CONFIG" <<'PY'
import json, sys
config = json.load(open(sys.argv[1]))
assert config["mcp"]["servers"]["remote-srv"]["disabled"] is False
print("OK add-remote --enable writes enabled")
PY
run_ocs "$OCS" mcp remove remote-srv > /dev/null
run_ocs "$OCS" mcp remove demosrv > /dev/null
python3 - "$NATIVE_CONFIG" "$CATALOG" <<'PY'
import json, sys
config = json.load(open(sys.argv[1]))
assert "demosrv" not in config.get("mcp", {}).get("servers", {})
catalog = json.load(open(sys.argv[2]))
assert "demosrv" not in catalog["servers"]
assert "remote-srv" not in catalog["servers"]
print("OK mcp remove updates native config + catalog")
PY

# An untracked native server is never removed by the studio command.
python3 - "$NATIVE_CONFIG" <<'PY'
import json, sys
path = sys.argv[1]
config = json.load(open(path))
config.setdefault("mcp", {}).setdefault("servers", {})["untracked-srv"] = {
    "type": "local", "command": ["/bin/true"], "disabled": False
}
json.dump(config, open(path, "w"), indent=2)
PY
run_ocs "$OCS" mcp remove untracked-srv >"$ROOT/untracked-mcp.out"
grep -q "no installed server" "$ROOT/untracked-mcp.out" || fail "untracked server remove did not report"
python3 - "$NATIVE_CONFIG" <<'PY'
import json, sys
config = json.load(open(sys.argv[1]))
assert "untracked-srv" in config["mcp"]["servers"]
print("OK untracked native MCP server is preserved")
PY

run_ocs "$OCS" mcp remove untracked-srv --force >"$ROOT/untracked-force.out"
grep -q "removed untracked-srv" "$ROOT/untracked-force.out" \
  || fail "forced removal of an untracked server did not report"
python3 - "$NATIVE_CONFIG" <<'PY'
import json, sys
config = json.load(open(sys.argv[1]))
assert "untracked-srv" not in config["mcp"]["servers"]
print("OK --force removes an untracked native MCP server")
PY

# --- Legacy migration -------------------------------------------------------
# Native conflict entries that must not be overwritten without --force.
mkdir -p "$NATIVE_SKILLS/native-conflict"
cat > "$NATIVE_SKILLS/native-conflict/SKILL.md" <<'EOF'
---
name: native-conflict
description: Native version of the conflicting skill
---
native-native-conflict
EOF
python3 - "$NATIVE_CONFIG" <<'PY'
import json, sys
path = sys.argv[1]
config = json.load(open(path))
servers = config.setdefault("mcp", {}).setdefault("servers", {})
servers["conflict-srv"] = {"type": "local", "command": ["/bin/echo", "native-conflict"], "disabled": False}
json.dump(config, open(path, "w"), indent=2)
PY
python3 - "$STUDIO/library/mcp.json" <<'PY'
import json, sys
path = sys.argv[1]
servers = {
    "legacy-srv": {"type": "local", "command": ["/bin/echo", "legacy"], "disabled": False},
    "conflict-srv": {"type": "local", "command": ["/bin/echo", "legacy-conflict"], "disabled": False},
    "ocstudio": {"type": "local", "command": ["/bin/echo", "legacy-self"], "disabled": False},
}
json.dump({"servers": servers}, open(path, "w"), indent=2)
PY

run_ocs "$OCS" doctor >"$ROOT/doctor-legacy.out"
grep -q "Legacy studio library entries are not loaded" "$ROOT/doctor-legacy.out" \
  || fail "doctor did not warn about legacy library entries"

run_ocs "$OCS" library project --json >"$ROOT/project-first.json"
python3 - "$ROOT/project-first.json" "$ROOT" <<'PY'
import json, os, sys
report = json.load(open(sys.argv[1]))
root = sys.argv[2]
assert report["skills"] == ["legacy-skill"], report
assert report["servers"] == ["legacy-srv"], report
skipped = " ".join(report["skipped"])
for needle in ("native-conflict", "conflict-srv", "ocstudio"):
    assert needle in skipped, f"{needle} not skipped: {skipped}"
backup = report["backup"]
assert backup and os.path.isdir(backup), backup
assert os.path.isfile(os.path.join(backup, "mcp.json"))
assert os.path.isfile(os.path.join(backup, "skills", "legacy-skill", "SKILL.md"))
print("OK first migration projects non-conflicts, skips conflicts + deprecated self MCP")
PY

python3 - "$NATIVE_CONFIG" "$NATIVE_SKILLS" "$STUDIO" <<'PY'
import json, os, sys
config = json.load(open(sys.argv[1]))
servers = config["mcp"]["servers"]
assert servers["legacy-srv"]["disabled"] is True
assert servers["conflict-srv"]["command"] == ["/bin/echo", "native-conflict"]
assert "ocstudio" not in servers
native_skills = sys.argv[2]
assert "legacy-native" not in open(os.path.join(native_skills, "native-conflict", "SKILL.md")).read()
assert "native-native-conflict" in open(os.path.join(native_skills, "native-conflict", "SKILL.md")).read()
legacy_path = os.path.join(sys.argv[3], "library", "mcp.json")
legacy = json.load(open(legacy_path))["servers"]
assert set(legacy) == {"conflict-srv"}, legacy
assert not os.path.exists(os.path.join(sys.argv[3], "library", "skills", "legacy-skill"))
catalog = json.load(open(os.path.join(sys.argv[3], "library", "catalog.json")))
assert "legacy-skill" in catalog["skills"]
assert "legacy-srv" in catalog["servers"]
assert "ocstudio" not in catalog["servers"]
print("OK migration preserves conflicts, clears migrated legacy entries, records provenance")
PY

run_ocs "$OCS" library project --force --json >"$ROOT/project-force.json"
python3 - "$ROOT/project-force.json" "$ROOT" <<'PY'
import json, os, sys
report = json.load(open(sys.argv[1]))
assert report["skills"] == ["native-conflict"], report
assert report["servers"] == ["conflict-srv"], report
assert report["skipped"] == [], report
backup = report["backup"]
assert backup and os.path.isfile(os.path.join(backup, "native-skills", "native-conflict", "SKILL.md"))
print("OK force migration overwrites conflicts after backing up native destinations")
PY

python3 - "$NATIVE_CONFIG" "$NATIVE_SKILLS" "$STUDIO" <<'PY'
import json, os, sys
config = json.load(open(sys.argv[1]))
servers = config["mcp"]["servers"]
assert servers["conflict-srv"]["command"] == ["/bin/echo", "legacy-conflict"]
assert servers["conflict-srv"]["disabled"] is True
assert "legacy-native-conflict" in open(os.path.join(sys.argv[2], "native-conflict", "SKILL.md")).read()
legacy = json.load(open(os.path.join(sys.argv[3], "library", "mcp.json")))["servers"]
assert legacy == {}
assert not os.path.exists(os.path.join(sys.argv[3], "library", "skills", "native-conflict"))
print("OK force migration updates native targets and empties legacy entries")
PY

run_ocs "$OCS" library project --json >"$ROOT/project-again.json"
python3 - "$ROOT/project-again.json" <<'PY'
import json, sys
report = json.load(open(sys.argv[1]))
assert report == {"backup": None, "skills": [], "servers": [], "skipped": [], "warnings": []}, report
print("OK repeated migration is a no-op")
PY

echo "PASS: native library contract"
