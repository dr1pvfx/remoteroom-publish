#!/usr/bin/env bash
# Reuse only media payloads produced by this repository from the same native inputs.
set -euo pipefail
platform=${1:?}
run=${SOURCE_RUN:?}
[[ "$run" =~ ^[0-9]+$ ]]
api="repos/$GITHUB_REPOSITORY/actions/runs/$run"
metadata=$(gh api "$api")
sha=$(jq -er --arg repo "$GITHUB_REPOSITORY" '
  select(.head_repository.full_name == $repo and .path == ".github/workflows/portable.yml")
  | select(.event == "push" or .event == "workflow_dispatch")
  | select(.head_branch == "canary-build" or .head_branch == "main")
  | .head_sha' <<<"$metadata")
if ! gh api --paginate "$api/jobs?per_page=100" --jq '.jobs[] | select(.conclusion=="success") | .name' | grep -Fxq "$platform"; then
  echo "Source run has no verified $platform job. Building native tools from source."
  exit 0
fi
git cat-file -e "$sha^{commit}" 2>/dev/null || git fetch --no-tags --depth=1 origin "$sha"
if ! git diff --quiet "$sha" HEAD -- crates/media/native packaging/build-ffmpeg.sh packaging/build-ocio-linux.sh; then
  echo "Native inputs changed. Building native tools from source."
  exit 0
fi
echo "Reusing verified $platform runtime from $sha (run $run)"
echo "usable=yes" >> "$GITHUB_OUTPUT"
