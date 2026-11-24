#!/usr/bin/env bash
# Downloads the conformance guard's baseline (scripts/conformance-guard.py):
# the passing-case list that the latest run on main uploaded as the
# artifact <name>. Prefers the run for BASE_SHA (the pull request's base
# commit) when one exists, otherwise the newest. Writes <dir>/passing.txt
# and prints nothing else to stdout; prints a warning and exits 0 without
# writing when no baseline is left (artifacts expire after 30 days).
#
# Usage: scripts/conformance-baseline.sh <name> <dir>
# Needs GH_TOKEN with `actions: read`, GITHUB_REPOSITORY, and optionally
# BASE_SHA.
set -euo pipefail

name="$1"
dir="$2"

# Only artifacts from main of this repository, not from a fork's main.
artifacts=$(gh api -X GET "repos/$GITHUB_REPOSITORY/actions/artifacts" \
  -f name="$name" -f per_page=100 \
  --jq '[.artifacts[]
         | select(.expired | not)
         | select(.workflow_run.head_branch == "main")
         | select(.workflow_run.head_repository_id == .workflow_run.repository_id)
         | {id, sha: .workflow_run.head_sha}]')

id=$(jq -r --arg sha "${BASE_SHA:-}" \
  '(map(select(.sha == $sha)) + .) | first | .id // empty' <<< "$artifacts")
if [ -z "$id" ]; then
  echo "::warning::No $name artifact from main found (expired or never recorded); the conformance guard did not compare."
  exit 0
fi
sha=$(jq -r --arg id "$id" 'map(select((.id | tostring) == $id)) | first | .sha' <<< "$artifacts")

mkdir -p "$dir"
gh api "repos/$GITHUB_REPOSITORY/actions/artifacts/$id/zip" > "$dir/baseline.zip"
unzip -o -q "$dir/baseline.zip" -d "$dir"
rm "$dir/baseline.zip"
echo "Baseline: $name from main at $sha" >&2
