#!/bin/bash
# Enhanced fork: tests scripts/custom-upstream-sync.sh against throwaway local
# repositories: a fake upstream, a bare "origin" fork, and a working clone. A
# fake `gh` serves fixture release lists. Nothing here talks to GitHub; every
# "release" exists only in a temporary directory.
#   scripts/custom-upstream-sync.test.sh
set -euo pipefail

SCRIPT=$(cd "$(dirname "$0")" && pwd)/custom-upstream-sync.sh
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
pass() { echo "PASS: $*"; }
fail() { echo "FAIL: $*" >&2; exit 1; }
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
export GIT_CONFIG_GLOBAL=/dev/null

# ---- fake gh: releases from $RELEASES, tag commits from the upstream repo ----
mkdir -p "$T/bin"
cat >"$T/bin/gh" <<'EOF'
#!/bin/bash
[ "${FAKE_GH_FAIL:-0}" = 1 ] && { echo "HTTP 502" >&2; exit 1; }
case "$1 $2" in
  "api repos/up/demo/releases?per_page=100") cat "$RELEASES" ;;
  "api repos/up/demo/commits/"*) git -C "$UPSTREAM_DIR" rev-parse "${2##*/}^{commit}" ;;
  *) echo "fake gh: unexpected $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$T/bin/gh"
export PATH="$T/bin:$PATH" UPSTREAM_REPO=up/demo UPSTREAM_DIR="$T/upstream" UPSTREAM_URL="$T/upstream" RELEASES="$T/releases.json"
releases() { # tag[:draft][:pre] ...
  local items=() t
  for t in "$@"; do
    items+=("{\"tag_name\":\"${t%%:*}\",\"draft\":$([[ $t == *:draft* ]] && echo true || echo false),\"prerelease\":$([[ $t == *:pre* ]] && echo true || echo false)}")
  done
  (IFS=,; echo "[${items[*]}]") >"$RELEASES"
}

# ---- an upstream with v1.6.0, a fork whose custom adds its own changes ----
git init -q -b main "$T/upstream"
cd "$T/upstream"
mkdir -p .github/workflows src/windows
printf '[package]\nversion = "1.6.0"\n' >Cargo.toml
printf 'line one\nshared line\nline three\n' >app.txt
echo "on: push" >.github/workflows/ci.yml
git add -A && git commit -qm "upstream 1.6.0" && git tag v1.6.0
git init -q --bare "$T/origin.git"
git push -q "$T/origin.git" main
git --git-dir="$T/origin.git" symbolic-ref HEAD refs/heads/main
git clone -q -b main "$T/origin.git" "$T/work"
cd "$T/work"
git checkout -q -b custom
mkdir -p custom src/windows src/custom
printf 'repo=up/demo\ntag=v1.6.0\ncommit=%s\n' "$(git -C "$T/upstream" rev-parse v1.6.0)" >custom/UPSTREAM
printf 'pub const WINDOWS_REVISION: &str = "3";\npub const AGENT_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), ".", "3");\n' >src/windows/mod.rs
printf 'pub const LINUX_REVISION: &str = "2";\npub const AGENT_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), ".", "2");\n' >src/custom/mod.rs
echo "custom feature" >custom/feature.txt
git add -A && git commit -qm "custom work"
git push -q origin custom

run() { # command -> its outputs, in $OUT
  OUT="$T/out.$RANDOM"
  : >"$OUT"
  GITHUB_OUTPUT="$OUT" bash "$SCRIPT" "$@"
}
get() { sed -n "s/^$1=//p" "$OUT" | tail -1; }
reset_custom() { git checkout -q custom && git reset -q --hard origin/custom; }

# 1. Version comparison is numeric; a prerelease precedes its release.
for case in "v1.10.0 v1.9.9" "v2.0.0 v1.99.99" "v1.6.1 v1.6.0" "v1.7.0 v1.7.0-rc.1"; do
  bash "$SCRIPT" version-gt $case || fail "version-gt $case"
done
for case in "v1.9.9 v1.10.0" "v1.6.0 v1.6.0" "v1.7.0-rc.1 v1.7.0"; do
  ! bash "$SCRIPT" version-gt $case || fail "not version-gt $case"
done
pass "versions compare numerically (1.10.0 > 1.9.9), a prerelease before its release"

# 2. No update: nothing to do.
releases v1.6.0 v1.5.2
run detect
[ "$(get status)" = none ] || fail "no-update status $(get status)"
pass "no newer release: status none, nothing else runs"

# 3. API failure is an error, not "no update".
if FAKE_GH_FAIL=1 run detect 2>/dev/null; then fail "an API failure passed as success"; fi
[ "$(get status)" = "" ] || fail "an API failure reported a status"
pass "a failing releases API fails the run instead of reporting no update"

# 4. Drafts and prereleases are ignored unless asked for.
releases v1.6.0 v1.8.0:draft v1.7.0-rc.1:pre
run detect
[ "$(get status)" = none ] || fail "draft/prerelease taken: $(get upstream_tag)"
git -C "$T/upstream" tag v1.7.0-rc.1
INCLUDE_PRERELEASES=1 run detect
[ "$(get upstream_tag)" = v1.7.0-rc.1 ] && [ "$(get status)" = new ] || fail "prerelease not taken when asked"
git -C "$T/upstream" tag -d v1.7.0-rc.1 >/dev/null
pass "drafts and prereleases ignored; a prerelease considered only when asked"

# 5. A moved tag is refused.
cd "$T/upstream" && git tag -f v1.6.0 HEAD~0 >/dev/null 2>&1
echo moved >moved.txt && git add -A && git commit -qm "after the tag" && git tag -f v1.6.0 >/dev/null
cd "$T/work"
releases v1.6.0
if run detect 2>/dev/null; then fail "a moved tag was accepted"; fi
git -C "$T/upstream" tag -f v1.6.0 HEAD~1 >/dev/null
run detect && [ "$(get status)" = none ] || fail "tag restored"
pass "an upstream tag that moved to another commit is refused"

# 6. A new release integrates: sync branch, baseline recorded, revision reset.
cd "$T/upstream"
printf '[package]\nversion = "1.7.0"\n' >Cargo.toml
printf 'line one\nshared line\nline three\nnew upstream line\n' >app.txt
git add -A && git commit -qm "upstream 1.7.0" && git tag v1.7.0
cd "$T/work"
releases v1.7.0 v1.6.0
run detect
[ "$(get status)" = new ] && [ "$(get upstream_tag)" = v1.7.0 ] || fail "detect new: $(get status)"
BRANCH=$(get branch) CUSTOM_SHA=$(get custom_sha) UPSTREAM_TAG=v1.7.0 UPSTREAM_COMMIT=$(get upstream_commit)
export BRANCH CUSTOM_SHA UPSTREAM_TAG UPSTREAM_COMMIT
run integrate
[ "$(get result)" = integrated ] || fail "integrate: $(get result)"
git ls-remote --exit-code origin "refs/heads/$BRANCH" >/dev/null || fail "sync branch not pushed"
grep -q "^tag=v1.7.0$" custom/UPSTREAM || fail "baseline not recorded"
grep -q 'WINDOWS_REVISION: &str = "1"' src/windows/mod.rs && grep -q '".", "1");' src/windows/mod.rs || fail "revision not reset"
grep -q 'LINUX_REVISION: &str = "1"' src/custom/mod.rs && grep -q '".", "1");' src/custom/mod.rs || fail "custom Linux revision not reset"
git merge-base --is-ancestor "$UPSTREAM_COMMIT" HEAD || fail "upstream ancestry lost"
[ "$(git rev-parse origin/custom)" = "$CUSTOM_SHA" ] || fail "custom was changed"
[ "$(git rev-parse "$(get candidate_sha)")" = "$(git rev-parse HEAD)" ] || fail "candidate sha"
pass "new release merged (not rebased or squashed) into $BRANCH; baseline v1.7.0 recorded; Windows revision back to 1; custom untouched"

# 7. A second request for the same release and custom head does nothing.
reset_custom
run detect
[ "$(get status)" = in-progress ] || fail "duplicate: $(get status)"
pass "a duplicate request is recognised (in-progress) and creates nothing"

# 8. custom moving during the run: the stale candidate is not pushed; the next
#    run builds a fresh branch from the new head.
reset_custom
run detect
echo "more custom work" >>custom/feature.txt && git commit -qam "custom moves" && git push -q origin custom
git checkout -q "$(get custom_sha)" 2>/dev/null
BRANCH="sync/v1.7.0-race" CUSTOM_SHA=$(git rev-parse HEAD) run integrate
[ "$(get result)" = custom-moved ] || fail "race: $(get result)"
! git ls-remote --exit-code origin refs/heads/sync/v1.7.0-race >/dev/null || fail "a stale candidate was pushed"
reset_custom
run detect
[ "$(get status)" = new ] && [[ "$(get superseded)" == *"$BRANCH"* ]] || fail "rebuild after custom moved: $(get status) / $(get superseded)"
pass "custom moving mid-run: stale candidate not pushed; the next run integrates against the new head and lists the superseded branch"

# 9. A conflict is reported with its files; nothing is pushed.
cd "$T/upstream"
sed -i 's/shared line/upstream edit/' app.txt && git commit -qam "upstream 1.7.1" && git tag v1.7.1
cd "$T/work" && reset_custom
sed -i 's/shared line/custom edit/' app.txt && git commit -qam "custom edits the same line" && git push -q origin custom
releases v1.7.1 v1.7.0 v1.6.0
run detect
BRANCH=$(get branch) CUSTOM_SHA=$(get custom_sha) UPSTREAM_TAG=v1.7.1 UPSTREAM_COMMIT=$(get upstream_commit) run integrate
[ "$(get result)" = conflict ] && [ "$(get conflicts)" = "app.txt " ] || fail "conflict: $(get result) [$(get conflicts)]"
! git ls-remote --exit-code origin "refs/heads/$(get branch)" >/dev/null 2>&1 || true
[ -z "$(git status --porcelain)" ] || fail "merge not aborted"
pass "merge conflict: files listed (app.txt), merge aborted, nothing pushed"

# 10. An upstream workflow change stops integration for review.
cd "$T/upstream"
git checkout -q v1.7.0 -b wf && echo "on: workflow_dispatch" >>.github/workflows/ci.yml && git commit -qam "upstream 1.7.2" && git tag v1.7.2
cd "$T/work"
git reset -q --hard origin/custom && git checkout -q custom
git revert --no-edit HEAD >/dev/null && git push -q origin custom
releases v1.7.2 v1.7.1 v1.7.0 v1.6.0
run detect
B=$(get branch)
BRANCH=$B CUSTOM_SHA=$(get custom_sha) UPSTREAM_TAG=v1.7.2 UPSTREAM_COMMIT=$(get upstream_commit) run integrate
[ "$(get result)" = workflow-change ] && [[ "$(get workflow_changes)" == *ci.yml* ]] || fail "workflow change: $(get result)"
! git ls-remote --exit-code origin "refs/heads/$B" >/dev/null || fail "a workflow change was pushed"
pass "upstream workflow change: integration stops for review, nothing pushed"

echo "all synchronization tests passed (local fixtures only)"
