#!/bin/bash
# Enhanced fork: upstream release synchronization. The same script is used in
# both forks (hub and agent), and custom-upstream-sync.yml runs it one job at
# a time:
#
#   detect     Is there a newer official stable release than custom/UPSTREAM?
#              Read-only; cheap when there is none.
#   integrate  Merge that release's exact commit into a new sync/ branch from
#              the current custom head and push the branch. Runs git only,
#              never upstream code. Stops, without pushing, on a conflict, an
#              upstream workflow change, or custom moving meanwhile.
#   await      Dispatch an existing test workflow on the sync branch and wait
#              for the run of exactly that commit.
#
# Results are written as key=value lines to $GITHUB_OUTPUT (or stdout).
# Configuration comes from the environment:
#   UPSTREAM_REPO        e.g. monitor-probe/monitor
#   UPSTREAM_URL         git URL to fetch from (default https://github.com/$UPSTREAM_REPO)
#   INCLUDE_PRERELEASES  1 to consider prereleases
#   SIMULATE_REF         (simulation only) a branch of this fork standing in for
#   SIMULATE_TAG           an upstream release; its branches are sync-sim/...
# Tests: scripts/custom-upstream-sync.test.sh (local fixtures only).
set -euo pipefail

BASELINE_FILE=custom/UPSTREAM
out() { echo "$1=$2" >>"${GITHUB_OUTPUT:-/dev/stdout}"; }
die() { echo "::error::$*" >&2; exit 1; }

# The numeric core of vX.Y.Z[-pre], as X.Y.Z.
core() { echo "${1#v}" | sed 's/-.*//'; }
# a > b, numerically, field by field (1.10.0 > 1.9.9). A prerelease of a
# version sorts before the version itself.
version_gt() {
  local a b
  a=$(core "$1"); b=$(core "$2")
  if [ "$a" = "$b" ]; then
    [[ "$1" != *-* && "$2" == *-* ]]
    return
  fi
  [ "$(printf '%s\n%s\n' "$a" "$b" | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)" = "$a" ]
}

baseline() { # key
  sed -n "s/^$1=//p" "$BASELINE_FILE"
}

# The newest release tag, from the releases API: no drafts, no prereleases
# unless asked, tags of the form vX.Y.Z. An API failure is an error, never
# "no update".
latest_release() {
  local json pattern
  json=$(gh api "repos/$UPSTREAM_REPO/releases?per_page=100") || die "the releases of $UPSTREAM_REPO could not be read"
  pattern='^v[0-9]+\.[0-9]+\.[0-9]+$'
  [ "${INCLUDE_PRERELEASES:-0}" = 1 ] && pattern='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'
  local best="" tag
  while read -r tag; do
    [ -z "$best" ] || version_gt "$tag" "$best" && best=$tag
  done < <(jq -r --arg p "$pattern" --argjson pre "${INCLUDE_PRERELEASES:-0}" \
    '.[] | select(.draft | not) | select(($pre == 1) or (.prerelease | not)) | .tag_name | select(test($p))' <<<"$json")
  [ -n "$best" ] || die "no stable release found in $UPSTREAM_REPO"
  echo "$best"
}

tag_commit() { # tag
  gh api "repos/$UPSTREAM_REPO/commits/$1" -q .sha || die "the commit of $UPSTREAM_REPO $1 could not be read"
}

cmd_detect() {
  [ -f "$BASELINE_FILE" ] || die "$BASELINE_FILE is missing"
  local base_tag base_commit tag commit custom prefix
  base_tag=$(baseline tag); base_commit=$(baseline commit)
  custom=$(git rev-parse HEAD)
  git merge-base --is-ancestor "$base_commit" "$custom" ||
    die "custom does not contain its recorded baseline $base_tag ($base_commit)"
  out baseline_tag "$base_tag"
  out custom_sha "$custom"

  if [ -n "${SIMULATE_REF:-}" ]; then
    [[ "${SIMULATE_TAG:-}" == *-simulation ]] || die "a simulated tag must end in -simulation"
    tag=$SIMULATE_TAG
    commit=$(git ls-remote origin "refs/heads/$SIMULATE_REF" | cut -f1)
    [ -n "$commit" ] || die "simulation branch $SIMULATE_REF not found"
    prefix=sync-sim
  else
    tag=$(latest_release)
    commit=$(tag_commit "$tag")
    prefix=sync
    # An official tag must not move. Integrated once, it must still name the
    # recorded commit.
    if [ "$tag" = "$base_tag" ] && [ "$commit" != "$base_commit" ]; then
      die "upstream $tag now points at $commit, not the integrated $base_commit: a moved tag is not accepted"
    fi
  fi
  out upstream_tag "$tag"
  out upstream_commit "$commit"
  echo "baseline $base_tag ($base_commit); upstream latest $tag ($commit); custom $custom"

  if [ -z "${SIMULATE_REF:-}" ] && ! version_gt "$tag" "$base_tag"; then
    out status none
    return
  fi
  local branch="$prefix/$tag-${custom:0:7}"
  out branch "$branch"
  if [ -n "$(git ls-remote origin "refs/heads/$branch")" ]; then
    # Already integrated against this very custom head: nothing new to do,
    # and nothing new to report.
    out status in-progress
    return
  fi
  local older
  older=$(git ls-remote origin "refs/heads/$prefix/$tag-*" | cut -f2 | sed 's#refs/heads/##' | tr '\n' ' ')
  out superseded "$older"
  out status new
}

cmd_integrate() {
  : "${UPSTREAM_TAG:?}" "${UPSTREAM_COMMIT:?}" "${CUSTOM_SHA:?}" "${BRANCH:?}"
  local url=${UPSTREAM_URL:-https://github.com/$UPSTREAM_REPO}
  [ -n "${SIMULATE_REF:-}" ] && url=origin
  [ "$(git rev-parse HEAD)" = "$CUSTOM_SHA" ] || die "checked out $(git rev-parse HEAD), not custom $CUSTOM_SHA"
  # The exact commit, without the upstream's tags.
  git fetch --no-tags --quiet "$url" "$UPSTREAM_COMMIT" || die "fetching $UPSTREAM_COMMIT from $url failed"
  [ "$(git rev-parse FETCH_HEAD)" = "$UPSTREAM_COMMIT" ] || die "fetched $(git rev-parse FETCH_HEAD), not $UPSTREAM_COMMIT"
  local base_commit
  base_commit=$(baseline commit)

  # Upstream changes to workflow files: GITHUB_TOKEN may not push them, and
  # they may touch publishing. Always a person's decision.
  local workflows
  workflows=$(git diff --name-only "$base_commit" "$UPSTREAM_COMMIT" -- .github/workflows | tr '\n' ' ')
  out workflow_changes "$workflows"

  git checkout --quiet -b "$BRANCH" "$CUSTOM_SHA"
  local before_version after_version
  before_version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
  if ! git merge --no-ff --no-edit -m "sync: merge upstream $UPSTREAM_TAG ($UPSTREAM_COMMIT)" "$UPSTREAM_COMMIT" >/dev/null 2>&1; then
    out conflicts "$(git diff --name-only --diff-filter=U | tr '\n' ' ')"
    git merge --abort
    out result conflict
    return
  fi
  out conflicts ""
  if [ -n "$workflows" ]; then
    out result workflow-change
    return
  fi

  # Record the new baseline; on a new upstream version, a Windows agent build
  # starts again at revision 1 (1.4.0.1 after 1.3.0.N).
  after_version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
  sed -i "s/^tag=.*/tag=$UPSTREAM_TAG/; s/^commit=.*/commit=$UPSTREAM_COMMIT/" "$BASELINE_FILE"
  local note="record upstream baseline $UPSTREAM_TAG"
  if [ -f src/windows/mod.rs ] && [ "$after_version" != "$before_version" ]; then
    sed -i 's/^pub const WINDOWS_REVISION: &str = ".*";/pub const WINDOWS_REVISION: \&str = "1";/;
            s/^\(pub const AGENT_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), ".", \)".*");/\1"1");/' src/windows/mod.rs
    note="$note; Windows build revision back to 1 for $after_version"
  fi
  # Enhanced fork (Phase 11): the custom Linux edition's revision likewise.
  if [ -f src/custom/mod.rs ] && [ "$after_version" != "$before_version" ]; then
    sed -i 's/^pub const LINUX_REVISION: &str = ".*";/pub const LINUX_REVISION: \&str = "1";/;
            s/^\(pub const AGENT_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), ".", \)".*");/\1"1");/' src/custom/mod.rs
    note="$note; custom Linux revision back to 1"
  fi
  out cargo_version "$after_version"
  git add -A
  git commit --quiet -m "sync: $note"

  # Revalidated just before pushing: a custom that moved during the run means
  # this candidate is already stale.
  local now
  now=$(git ls-remote origin refs/heads/custom | cut -f1)
  if [ "$now" != "$CUSTOM_SHA" ]; then
    out result custom-moved
    out custom_now "$now"
    return
  fi
  [ "${SYNC_NO_PUSH:-0}" = 1 ] || git push --quiet origin "$BRANCH" || die "pushing $BRANCH failed"
  out candidate_sha "$(git rev-parse HEAD)"
  out result integrated
}

# Dispatches <workflow> on <branch> and waits for the run of <sha>, matched by
# commit rather than by recency. Extra arguments go to `gh workflow run`.
cmd_await() {
  local workflow=$1 branch=$2 sha=$3; shift 3
  local since id="" conclusion
  since=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  gh workflow run "$workflow" --ref "$branch" "$@" || die "dispatching $workflow failed"
  for _ in $(seq 60); do
    sleep 10
    # The workflow's newest runs, unfiltered, matched here: GitHub's
    # filtered listings (branch, event, head_sha) lag minutes behind, and
    # missed every run in testing.
    id=$(gh api "repos/{owner}/{repo}/actions/workflows/$workflow/runs?per_page=50" \
      -q "[.workflow_runs[] | select(.head_sha == \"$sha\" and .head_branch == \"$branch\" and .event == \"workflow_dispatch\" and .created_at >= \"$since\")] | sort_by(.created_at) | .[0].id // empty")
    [ -n "$id" ] && break
  done
  [ -n "$id" ] || die "no $workflow run appeared for $sha"
  gh run watch "$id" --interval 30 >/dev/null 2>&1 || true
  conclusion=$(gh run view "$id" --json conclusion,headSha -q 'if .headSha == "'"$sha"'" then .conclusion else "wrong-commit" end')
  echo "$workflow $conclusion $(gh run view "$id" --json url -q .url)"
  [ "$conclusion" = success ]
}

case "${1:-}" in
  detect) cmd_detect ;;
  integrate) cmd_integrate ;;
  await) shift; cmd_await "$@" ;;
  version-gt) version_gt "$2" "$3" ;;
  *) die "usage: $0 detect | integrate | await <workflow> <branch> <sha> [args] | version-gt <a> <b>" ;;
esac
