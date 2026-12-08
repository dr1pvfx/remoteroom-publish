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
  if [[ "${VERIFY_APP:-}" == yes ]]; then echo "Missing verified $platform artifact" >&2; exit 1; fi
  echo "Source run has no verified $platform job. Building native tools from source."
  exit 0
fi
git cat-file -e "$sha^{commit}" 2>/dev/null || git fetch --no-tags --depth=1 origin "$sha"
media_sources=(crates/media/native packaging/build-ffmpeg.sh)
if [[ "$platform" == windows ]]; then
  media_sources+=(packaging/portable-windows.sh packaging/portable-windows-compile.sh)
else
  media_sources+=(packaging/build-ocio-linux.sh)
fi
if ! git diff --quiet "$sha" HEAD -- "${media_sources[@]}"; then
  if [[ "${VERIFY_APP:-}" == yes ]]; then echo "Artifact native inputs differ" >&2; exit 1; fi
  echo "Native inputs changed. Building native tools from source."
  exit 0
fi
if [[ "${VERIFY_APP:-}" == yes ]]; then
  # Media reuse always gets a fresh gateway and OS installer stage. Final
  # verification must match all executable inputs, including the dev gateway.
  final_sources=(crates Cargo.toml Cargo.lock packaging/gateway.py)
  if [[ "$platform" == windows ]]; then
    final_sources+=(packaging/portable-windows.ps1 packaging/portable-start.cmd)
  else
    final_sources+=(packaging/portable-linux.sh)
  fi
  git diff --exit-code "$sha" HEAD -- "${final_sources[@]}"
fi
echo "Reusing verified $platform runtime from $sha (run $run)"
echo "usable=yes" >> "$GITHUB_OUTPUT"
