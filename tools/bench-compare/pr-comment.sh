#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Creates or updates the benchmark comment of one runner on a pull request (WP-2J.04), found by a
# hidden marker, so a re-run edits the comment instead of adding another.
#
# Usage: bash tools/bench-compare/pr-comment.sh PR_NUMBER LABEL BODY_FILE
# Needs GH_TOKEN (pull-requests: write) and GITHUB_REPOSITORY in the environment.
set -euo pipefail

pr="${1:?usage: pr-comment.sh PR LABEL BODY_FILE}"
label="${2:?usage: pr-comment.sh PR LABEL BODY_FILE}"
body="${3:?usage: pr-comment.sh PR LABEL BODY_FILE}"
marker="<!-- bench-compare:${label} -->"
payload="$(mktemp)"
{ echo "$marker"; cat "$body"; } > "$payload"

id="$(gh api --paginate "repos/${GITHUB_REPOSITORY}/issues/${pr}/comments" \
  --jq ".[] | select(.body | startswith(\"${marker}\")) | .id" | awk 'NR==1')"
if [ -n "$id" ]; then
  gh api --method PATCH "repos/${GITHUB_REPOSITORY}/issues/comments/${id}" --field "body=@${payload}" > /dev/null
else
  gh api --method POST "repos/${GITHUB_REPOSITORY}/issues/${pr}/comments" --field "body=@${payload}" > /dev/null
fi
rm -f "$payload"
