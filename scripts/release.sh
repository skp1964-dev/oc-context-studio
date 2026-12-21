#!/usr/bin/env bash
# Version / tag / release lifecycle for oc-context-studio.
#
# One source of truth for the Makefile and mise tasks. See docs/PACKAGING.md.
# Nothing here pushes or triggers CI unless the subcommand says so, and every
# mutating subcommand supports --dry-run.
#
# Versioned files (CI checks the first three; the others are kept in sync):
#   Cargo.toml                       [workspace.package] version
#   debian/changelog                 top entry (native package: no revision)
#   plugins/ocstudio/package.json    npm plugin package
#   plugins/ocstudio/gui/plugin.toml Desktop GUI part (tracks the package)
#   Cargo.lock                       ocstudio-{cli,core,gui} entries
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

REMOTE="${RELEASE_REMOTE:-origin}"
BRANCH="${RELEASE_BRANCH:-main}"
DRY=0
YES=0
FORCE=0
MSGS=()
TIMEOUT=600
INTERVAL=15

die() { printf 'release: %s\n' "$*" >&2; exit 1; }
say() { printf '%s\n' "$*"; }
run() { if [ "$DRY" = 1 ]; then printf '[dry-run] %s\n' "$*"; else "$@"; fi; }

usage() {
  cat <<'EOF'
usage: scripts/release.sh <command> [options]

Versions
  show                       versions in every file, latest tag, remote state
  check [vX.Y.Z]             all version files agree (and match the tag, if given)
  next <kind>                print the next version (major|minor|patch|revision)
  bump <kind|X.Y.Z> [-m MSG] update every version file + changelog entry
                             (revision = patch; native package has no -N revision)

Tags
  tags                       local tags with remote presence
  tag [-m MSG]               annotated vX.Y.Z tag for the current version at HEAD
  tag-name NAME [-m MSG] [REF]  arbitrary annotated tag (not v*)
  untag NAME [--remote]      delete a tag locally (and on the remote)
  retag --force              move the current version tag to HEAD (local)

Release / CI
  release <kind|X.Y.Z> -m MSG [--no-push] [--yes]
                             preflight, bump, commit, tag and (unless --no-push) push
  push                       push the branch and the current version tag
  dispatch [vX.Y.Z]          run Release workflow for an existing remote tag
  watch [workflow]           follow the latest run (default release.yml)
  status                     recent CI/Release runs and the GitHub release
  verify [vX.Y.Z]            post-release check: tag pushed, GitHub release + all assets,
                             npm version visible (polls; --timeout SEC, default 600),
                             npm latest tag and provenance. Read-only; exit 1 on failure
  ci [ref]                   dispatch the CI workflow
  npm                        dispatch the manual npm publish workflow

Options: --dry-run  -m/--message MSG (repeatable)  --yes  --force  --no-push
         --timeout SEC  --interval SEC  (verify polling)
Env: RELEASE_REMOTE (origin)  RELEASE_BRANCH (main)
EOF
}

# --- version readers --------------------------------------------------------
v_cargo() { sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1; }
v_deb() { dpkg-parsechangelog -S Version; }
v_npm() { sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' plugins/ocstudio/package.json | head -1; }
v_gui() { sed -n 's/^version = "\(.*\)"/\1/p' plugins/ocstudio/gui/plugin.toml | head -1; }
v_lock() {
  awk -v n="$1" '$0 == "name = \"" n "\"" { getline; gsub(/version = |"/, ""); print; exit }' Cargo.lock
}

current() { v_cargo; }

valid_version() { [[ "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; }

next_version() {
  local cur="$1" kind="$2" major minor patch
  IFS=. read -r major minor patch <<<"$cur"
  case "$kind" in
    major) echo "$((major + 1)).0.0" ;;
    minor) echo "$major.$((minor + 1)).0" ;;
    patch | revision) echo "$major.$minor.$((patch + 1))" ;;
    *) valid_version "$kind" || die "not a kind or X.Y.Z version: $kind"; echo "$kind" ;;
  esac
}

# --- git helpers ------------------------------------------------------------
clean_tree() { [ -z "$(git status --porcelain --untracked-files=no)" ]; }
need_clean() { clean_tree || die "working tree has uncommitted changes (commit or stash first)"; }
on_branch() { [ "$(git branch --show-current)" = "$BRANCH" ] || die "not on $BRANCH (on '$(git branch --show-current)'); set RELEASE_BRANCH to override"; }
tag_local() { git rev-parse -q --verify "refs/tags/$1" >/dev/null; }
tag_remote() { git ls-remote --exit-code --tags "$REMOTE" "refs/tags/$1" >/dev/null 2>&1; }

confirm() {
  [ "$YES" = 1 ] && return 0
  [ -t 0 ] || die "confirmation needed but stdin is not a terminal; pass --yes"
  read -r -p "$1 [y/N] " answer
  [[ "$answer" =~ ^[Yy]$ ]] || die "aborted"
}

# --- commands ---------------------------------------------------------------
cmd_show() {
  printf '%-34s %s\n' "Cargo.toml" "$(v_cargo)" \
    "debian/changelog" "$(v_deb)" \
    "plugins/ocstudio/package.json" "$(v_npm)" \
    "plugins/ocstudio/gui/plugin.toml" "$(v_gui)" \
    "Cargo.lock (ocstudio-core)" "$(v_lock ocstudio-core)"
  local tag latest
  tag="v$(current)"
  latest="$(git describe --tags --abbrev=0 --match 'v[0-9]*' 2>/dev/null || echo none)"
  printf '%-34s %s\n' "latest version tag" "$latest"
  if tag_local "$tag"; then
    printf '%-34s %s\n' "tag $tag" "local ($(git rev-parse --short "$tag^{commit}"))"
  else
    printf '%-34s %s\n' "tag $tag" "not created"
  fi
  if tag_remote "$tag"; then
    printf '%-34s %s\n' "tag $tag on $REMOTE" "pushed"
  else
    printf '%-34s %s\n' "tag $tag on $REMOTE" "not pushed"
  fi
  printf '%-34s %s\n' "HEAD" "$(git rev-parse --short HEAD) on $(git branch --show-current)"
}

cmd_check() {
  local want="${1:-}" ok=1 base
  base="$(v_cargo)"
  [ -n "$base" ] || die "could not read Cargo.toml version"
  local pair name val
  for pair in "debian/changelog:$(v_deb)" "package.json:$(v_npm)" "plugin.toml:$(v_gui)" \
    "Cargo.lock(cli):$(v_lock ocstudio-cli)" "Cargo.lock(core):$(v_lock ocstudio-core)" \
    "Cargo.lock(gui):$(v_lock ocstudio-gui)"; do
    name="${pair%%:*}"
    val="${pair#*:}"
    if [ "$val" != "$base" ]; then
      printf 'MISMATCH %s = %s (Cargo.toml = %s)\n' "$name" "${val:-<missing>}" "$base" >&2
      ok=0
    fi
  done
  if [ -n "$want" ]; then
    [ "v$base" = "$want" ] || { printf 'MISMATCH tag %s != v%s\n' "$want" "$base" >&2; ok=0; }
  fi
  [ "$ok" = 1 ] || die "version files disagree"
  say "versions consistent: $base${want:+ (matches $want)}"
}

bump_files() {
  local new="$1" cur
  cur="$(current)"
  run sed -i "0,/^version = \".*\"/s//version = \"$new\"/" Cargo.toml
  run sed -i "0,/\"version\": *\"[^\"]*\"/s//\"version\": \"$new\"/" plugins/ocstudio/package.json
  run sed -i "0,/^version = \".*\"/s//version = \"$new\"/" plugins/ocstudio/gui/plugin.toml
  # Cargo.lock without the network: rewrite the three workspace entries.
  if [ "$DRY" = 1 ]; then
    say "[dry-run] update ocstudio-{cli,core,gui} in Cargo.lock"
  else
    awk -v v="$new" '
      { print }
      /^name = "ocstudio-(cli|core|gui)"$/ { getline; print "version = \"" v "\"" }
    ' Cargo.lock >Cargo.lock.new && mv Cargo.lock.new Cargo.lock
  fi
  if [ "$DRY" = 1 ]; then say "would bump $cur -> $new"; else say "bumped $cur -> $new"; fi
}

changelog_entry() {
  local new="$1" trailer who bullets="" m
  trailer="$(sed -n 's/^ -- \(.*\)  [A-Z][a-z][a-z], .*/\1/p' debian/changelog | head -1)"
  who="${trailer:-$(git config user.name) <$(git config user.email)>}"
  if [ "${#MSGS[@]}" -eq 0 ]; then MSGS=("Release $new."); fi
  for m in "${MSGS[@]}"; do bullets+="  * $m"$'\n'; done
  printf 'oc-context-studio (%s) unstable; urgency=medium\n\n%s\n -- %s  %s\n\n' \
    "$new" "$bullets" "$who" "$(date -R)"
}

cmd_bump() {
  local spec="${1:-}" cur new
  [ -n "$spec" ] || die "bump needs a kind (major|minor|patch|revision) or X.Y.Z"
  cur="$(current)"
  new="$(next_version "$cur" "$spec")"
  [ "$new" != "$cur" ] || die "version is already $cur"
  [ "$(printf '%s\n%s\n' "$cur" "$new" | sort -V | tail -1)" = "$new" ] || die "$new is not newer than $cur"
  tag_local "v$new" && die "tag v$new already exists locally"
  cmd_check >/dev/null || die "fix the existing version mismatch before bumping"
  bump_files "$new"
  if [ "$DRY" = 1 ]; then
    say "[dry-run] changelog entry:"
    changelog_entry "$new"
  else
    { changelog_entry "$new"; cat debian/changelog; } >debian/changelog.new
    mv debian/changelog.new debian/changelog
    cargo metadata --locked --offline --format-version 1 >/dev/null || die "Cargo.lock is inconsistent after bump"
    cmd_check
  fi
}

cmd_tag() {
  local ver tag msg
  ver="$(current)"
  tag="v$ver"
  cmd_check >/dev/null
  need_clean
  tag_local "$tag" && die "$tag already exists (use retag --force to move it)"
  [ "${#MSGS[@]}" -gt 0 ] && msg="${MSGS[*]}" || msg="release $tag"
  run git tag -a "$tag" -m "$msg"
  say "tagged $tag at $(git rev-parse --short HEAD)"
}

cmd_tag_name() {
  local name="${1:-}" ref="${2:-HEAD}" msg
  [ -n "$name" ] || die "tag-name needs a name"
  case "$name" in v[0-9]*) die "version tags are created with 'tag' so they stay consistent" ;; esac
  tag_local "$name" && die "$name already exists"
  [ "${#MSGS[@]}" -gt 0 ] && msg="${MSGS[*]}" || msg="$name"
  run git tag -a "$name" -m "$msg" "$ref"
  say "tagged $name at $(git rev-parse --short "$ref")"
}

cmd_tags() {
  local t state
  git tag --sort=-creatordate | while read -r t; do
    if tag_remote "$t"; then state="pushed"; else state="local only"; fi
    printf '%-34s %-11s %s\n' "$t" "$state" "$(git rev-parse --short "$t^{commit}")"
  done
}

cmd_untag() {
  local name="${1:-}" remote="${2:-}"
  [ -n "$name" ] || die "untag needs a tag name"
  tag_local "$name" || die "no local tag $name"
  if [ "$remote" = "--remote" ]; then
    confirm "Delete $name from $REMOTE too? Published releases are not removed."
    run git push "$REMOTE" ":refs/tags/$name"
  fi
  run git tag -d "$name"
}

cmd_retag() {
  [ "$FORCE" = 1 ] || die "retag moves a published reference; pass --force (see docs/PACKAGING.md before re-pushing)"
  local tag="v$(current)"
  cmd_check >/dev/null
  need_clean
  tag_local "$tag" || die "$tag does not exist; use tag"
  run git tag -f -a "$tag" -m "${MSGS[*]:-release $tag (re-pointed)}"
  say "moved $tag to $(git rev-parse --short HEAD) (local). To publish: git push $REMOTE $tag --force-with-lease"
}

preflight_push() {
  on_branch
  git fetch --quiet "$REMOTE" "$BRANCH" "--tags" || die "cannot fetch $REMOTE"
  local behind
  behind="$(git rev-list --count "HEAD..$REMOTE/$BRANCH")"
  [ "$behind" = 0 ] || die "$BRANCH is $behind commit(s) behind $REMOTE/$BRANCH; pull first"
}

cmd_push() {
  local tag="v$(current)"
  need_clean
  preflight_push
  tag_local "$tag" || die "$tag does not exist locally; run tag first"
  cmd_check "$tag" >/dev/null
  confirm "Push $BRANCH and $tag to $REMOTE (this triggers the Release workflow)?"
  run git push "$REMOTE" "$BRANCH"
  run git push "$REMOTE" "refs/tags/$tag"
}

# True when the only uncommitted tracked changes are the version files, i.e.
# `bump` was run but not committed.
only_version_files_dirty() {
  local f
  clean_tree && return 1
  while read -r f; do
    case "$f" in
      Cargo.toml | Cargo.lock | debian/changelog | plugins/ocstudio/package.json | plugins/ocstudio/gui/plugin.toml) ;;
      *) return 1 ;;
    esac
  done < <(git status --porcelain --untracked-files=no | cut -c4-)
  return 0
}

bumped_hint() {
  if only_version_files_dirty; then
    cat >&2 <<EOF
release: the version files are already bumped to $(current) but not committed
         (latest tag: $(git describe --tags --abbrev=0 --match 'v[0-9]*' 2>/dev/null || echo none)).
         'release' bumps AGAIN, so it would not release $(current).
         To release the bumped version:  review 'git diff', commit it as "release: v$(current)",
                                         then run 'tag' and 'push'.
         To undo the bump:               git checkout -- Cargo.toml Cargo.lock debian/changelog \\
                                           plugins/ocstudio/package.json plugins/ocstudio/gui/plugin.toml
EOF
    return 0
  fi
  return 1
}

cmd_release() {
  local spec="${1:-}" new cur
  if [ -z "$spec" ]; then
    cat >&2 <<EOF
release: missing version kind.
usage:   release <major|minor|patch|revision|X.Y.Z> -m "changelog message" [--no-push] [--dry-run] [--yes]
current: $(current)  (next patch $(next_version "$(current)" patch), minor $(next_version "$(current)" minor), major $(next_version "$(current)" major))
EOF
    bumped_hint || true
    exit 1
  fi
  [ "${#MSGS[@]}" -gt 0 ] || die "release needs a changelog message (-m \"what changed\")"
  if ! clean_tree; then bumped_hint || true; fi
  need_clean
  on_branch
  cmd_check >/dev/null
  cur="$(current)"
  new="$(next_version "$cur" "$spec")"
  say "release plan: $cur -> $new on $BRANCH${NO_PUSH:+ (local only, no push)}"
  [ "$DRY" = 1 ] || confirm "Create release commit and tag v$new?"
  cmd_bump "$spec"
  if [ "$DRY" = 1 ]; then
    say "[dry-run] git commit 'release: v$new'; git tag -a v$new${NO_PUSH:+; (no push)}"
    return
  fi
  git add Cargo.toml Cargo.lock debian/changelog plugins/ocstudio/package.json plugins/ocstudio/gui/plugin.toml
  git commit -q -m "release: v$new"
  git tag -a "v$new" -m "release v$new"
  say "committed and tagged v$new"
  if [ -z "${NO_PUSH:-}" ]; then
    YES=1 cmd_push
    say "pushed; follow the run with: scripts/release.sh watch, then check the result with: scripts/release.sh verify"
  else
    say "not pushed. Publish with: scripts/release.sh push"
  fi
}

need_gh() { command -v gh >/dev/null || die "gh CLI not found"; gh auth status >/dev/null 2>&1 || die "gh is not authenticated (gh auth login)"; }

cmd_dispatch() {
  local tag="${1:-v$(current)}"
  need_gh
  tag_remote "$tag" || die "$tag is not on $REMOTE; the workflow never creates tags (run push first)"
  confirm "Dispatch Release workflow for $tag?"
  run gh workflow run release.yml -f "tag=$tag"
}

cmd_watch() {
  local wf="${1:-release.yml}" id
  need_gh
  id="$(gh run list --workflow "$wf" --limit 1 --json databaseId --jq '.[0].databaseId')"
  [ -n "$id" ] || die "no runs found for $wf"
  gh run watch "$id" --exit-status
}

cmd_status() {
  need_gh
  say "== CI"
  gh run list --workflow ci.yml --limit 3
  say "== Release workflow"
  gh run list --workflow release.yml --limit 3
  say "== GitHub release v$(current)"
  gh release view "v$(current)" --json tagName,isDraft,isPrerelease,publishedAt,assets \
    --jq '"\(.tagName) published=\(.publishedAt) assets=\(.assets|length)"' 2>/dev/null || say "not published"
}

expected_assets() {
  local v="$1"
  printf '%s\n' \
    "oc-context-studio_${v}_amd64.deb" \
    "oc-context-studio_${v}.dsc" \
    "oc-context-studio_${v}.tar.xz" \
    "oc-context-studio-${v}-linux-x86_64.tar.gz" \
    "oc-context-studio-${v}-source.tar.gz" \
    "SHA256SUMS.txt"
}

cmd_verify() {
  local tag="${1:-v$(current)}" ver pkg fails=0 names missing a got deadline latest prov
  ver="${tag#v}"
  valid_version "$ver" || die "not a version tag: $tag"
  need_gh
  command -v npm >/dev/null || die "npm not found"
  pkg="$(sed -n 's/.*"name": *"\([^"]*\)".*/\1/p' plugins/ocstudio/package.json | head -1)"
  say "verifying $tag ($pkg@$ver)"

  if tag_remote "$tag"; then say "  ok    tag $tag is on $REMOTE"; else say "  FAIL  tag $tag is not on $REMOTE"; fails=$((fails + 1)); fi

  if names="$(gh release view "$tag" --json isDraft,assets --jq 'if .isDraft then "DRAFT" else (.assets[].name) end' 2>/dev/null)"; then
    if [ "$names" = "DRAFT" ]; then
      say "  FAIL  GitHub release $tag is still a draft"; fails=$((fails + 1))
    else
      missing=""
      while read -r a; do printf '%s\n' "$names" | grep -qxF "$a" || missing+=" $a"; done < <(expected_assets "$ver")
      if [ -z "$missing" ]; then
        say "  ok    GitHub release $tag has all expected assets ($(printf '%s\n' "$names" | wc -l) files)"
      else
        say "  FAIL  GitHub release $tag is missing:$missing"; fails=$((fails + 1))
      fi
    fi
  else
    say "  FAIL  no GitHub release for $tag"; fails=$((fails + 1))
  fi

  # npm accepts a publish before the version is visible (a few minutes): poll.
  deadline=$((SECONDS + TIMEOUT))
  while :; do
    got="$(npm view "$pkg@$ver" version --prefer-online 2>/dev/null || true)"
    [ "$got" = "$ver" ] && break
    if [ "$SECONDS" -ge "$deadline" ]; then break; fi
    say "  ...   $pkg@$ver not visible on npm yet; retrying in ${INTERVAL}s ($((deadline - SECONDS))s left)"
    sleep "$INTERVAL"
  done
  if [ "$got" = "$ver" ]; then
    say "  ok    $pkg@$ver is on npm"
    latest="$(npm view "$pkg" dist-tags.latest --prefer-online 2>/dev/null || true)"
    if [ "$latest" = "$ver" ]; then say "  ok    npm latest tag = $latest"; else say "  warn  npm latest tag is '${latest:-?}' (expected $ver; fine for an older version)"; fi
    prov="$(npm view "$pkg@$ver" dist.attestations.provenance.predicateType --prefer-online 2>/dev/null || true)"
    if [ -n "$prov" ]; then say "  ok    provenance attestation present ($prov)"; else say "  warn  no provenance attestation found (CI publishes with --provenance)"; fi
  else
    say "  FAIL  $pkg@$ver not visible on npm after ${TIMEOUT}s. Check the run log for '+ $pkg@$ver';"
    say "        if absent, re-run with: scripts/release.sh dispatch $tag"
    fails=$((fails + 1))
  fi

  if [ "$fails" -eq 0 ]; then say "verify: $tag OK"; else die "verify: $fails check(s) failed for $tag"; fi
}

cmd_ci() {
  need_gh
  run gh workflow run ci.yml --ref "${1:-$(git branch --show-current)}"
}

cmd_npm() {
  need_gh
  confirm "Dispatch npm publish workflow on $(git branch --show-current)?"
  run gh workflow run publish-npm.yml --ref "$(git branch --show-current)"
}

# --- argument parsing -------------------------------------------------------
[ $# -gt 0 ] || { usage; exit 2; }
CMD=""
ARGS=()
NO_PUSH=""
# Options may appear before or after the command (the Makefile puts them first).
while [ $# -gt 0 ]; do
  case "$1" in
    --dry-run) DRY=1 ;;
    --yes | -y) YES=1 ;;
    --force) FORCE=1 ;;
    --no-push) NO_PUSH=1 ;;
    --timeout) shift; [[ "${1:-}" =~ ^[0-9]+$ ]] || die "--timeout needs seconds"; TIMEOUT="$1" ;;
    --interval) shift; [[ "${1:-}" =~ ^[0-9]+$ ]] || die "--interval needs seconds"; INTERVAL="$1" ;;
    -m | --message) shift; [ $# -gt 0 ] || die "-m needs a message"; MSGS+=("$1") ;;
    -h | --help) usage; exit 0 ;;
    *) if [ -z "$CMD" ]; then CMD="$1"; else ARGS+=("$1"); fi ;;
  esac
  shift
done
[ -n "$CMD" ] || { usage; exit 2; }

case "$CMD" in
  show) cmd_show ;;
  check) cmd_check "${ARGS[0]:-}" ;;
  next) next_version "$(current)" "${ARGS[0]:?next needs a kind}" ;;
  bump) cmd_bump "${ARGS[0]:-}" ;;
  tag) cmd_tag ;;
  tag-name) cmd_tag_name "${ARGS[0]:-}" "${ARGS[1]:-}" ;;
  tags) cmd_tags ;;
  untag) cmd_untag "${ARGS[0]:-}" "${ARGS[1]:-}" ;;
  retag) cmd_retag ;;
  push) cmd_push ;;
  release) cmd_release "${ARGS[0]:-}" ;;
  dispatch) cmd_dispatch "${ARGS[0]:-}" ;;
  watch) cmd_watch "${ARGS[0]:-}" ;;
  status) cmd_status ;;
  verify) cmd_verify "${ARGS[0]:-}" ;;
  ci) cmd_ci "${ARGS[0]:-}" ;;
  npm) cmd_npm ;;
  help | -h | --help) usage ;;
  *) usage; die "unknown command: $CMD" ;;
esac
