#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Merges a staging directory into the `bench-data` branch and pushes it (WP-2J.04). The branch
# holds only data: history/{series}/{date}-{commit}.{suite}.json (every stored run),
# baseline/{series}/{suite}.json (main's latest, what a pull request is compared with) and
# site/index.html (the trend page). The staging directory has the same layout; its files are
# added or replaced and nothing else on the branch is touched.
#
# Usage: bash tools/bench-compare/publish.sh STAGING_DIR "commit message"
# Run inside a checkout with push rights to `origin` (the job's GITHUB_TOKEN, contents: write).
# Safe to run concurrently: a lost race is fetched and retried.
set -euo pipefail

staging="${1:?usage: publish.sh STAGING_DIR MESSAGE}"
message="${2:?usage: publish.sh STAGING_DIR MESSAGE}"
[ -d "$staging" ] || { echo "publish: $staging is not a directory" >&2; exit 1; }

work="$(mktemp -d)"
trap 'git worktree remove --force "$work/d" 2>/dev/null || true; rm -rf "$work"' EXIT

for attempt in 1 2 3 4 5; do
  git worktree remove --force "$work/d" 2>/dev/null || true
  if git ls-remote --exit-code --heads origin bench-data >/dev/null 2>&1; then
    git fetch --quiet --depth 1 origin bench-data
    git worktree add --quiet --detach "$work/d" FETCH_HEAD
  else
    # First publish: an orphan branch with no history from main.
    git worktree add --quiet --detach "$work/d" HEAD
    git -C "$work/d" checkout --quiet --orphan bench-data
    git -C "$work/d" rm -rf --quiet . >/dev/null 2>&1 || true
  fi
  cp -a "$staging"/. "$work/d"/
  git -C "$work/d" add -A
  if git -C "$work/d" diff --cached --quiet; then
    echo "publish: bench-data already has this data"
    exit 0
  fi
  git -C "$work/d" -c user.name="cutweave-bench" -c user.email="bench@users.noreply.github.com" \
    commit --quiet --signoff -m "$message"
  if git -C "$work/d" push --quiet origin HEAD:refs/heads/bench-data; then
    echo "publish: pushed to bench-data (attempt $attempt)"
    exit 0
  fi
  echo "publish: push lost a race, retrying ($attempt/5)" >&2
  sleep $((attempt * 3))
done
echo "publish: could not push to bench-data" >&2
exit 1
