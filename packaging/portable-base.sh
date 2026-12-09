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
  | .head_sha' <<<"$metadata" | tr -d '\r')
job=$(gh api "$api/jobs?per_page=100" | jq -cer --arg platform "$platform" '.jobs[] | select(.name==$platform)')
verified=$(jq -r '.conclusion=="success"' <<<"$job" | tr -d '\r')
if [[ "$verified" != true && "${VERIFY_APP:-}" == yes ]]; then
  echo "Missing verified $platform artifact" >&2
  exit 1
fi
git cat-file -e "$sha^{commit}" 2>/dev/null || git fetch --no-tags --depth=1 origin "$sha"
media_sources=(packaging/build-ffmpeg.sh)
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
artifact="remoteroom-publish-$platform-x64"
candidate=false
if [[ "$verified" != true && "$platform" == windows ]] && jq -e '
     def passed($name): any(.steps[]; .name==$name and .conclusion=="success");
     passed("Collect Windows runtime DLLs and corresponding source") and
     passed("Retain packaged Windows candidate for diagnosis when the installed test fails")
   ' <<<"$job" >/dev/null; then
  # This is only a source for the completed, signed native dependency stage.
  # The current Rust application and its full installed smoke run are required.
  artifact=windows-diagnostic-candidate
  candidate=true
fi
if [[ "$verified" != true && "$candidate" != true ]]; then
  # A later UI failure may leave a trusted FFmpeg compilation checkpoint.
  # Never take Rust binaries, the old helper or installers from this path.
  if [[ "$platform" == windows ]] && jq -e 'any(.steps[];
       .name=="Save reusable native compilation before packaging" and .conclusion=="success")' <<<"$job" >/dev/null; then
    [[ "$sha" =~ ^[0-9a-f]{40}$ ]]
    echo "checkpoint_sha=$sha" >> "$GITHUB_OUTPUT"
    echo "Found Windows FFmpeg checkpoint from the same codec recipe. The runner must match its exact package set."
  fi
  exit 0
fi
# A changed C++ helper can reuse the codec suite and the original OCIO
# library. Both platform jobs link the new executable against that exact SDK.
if ! git diff --quiet "$sha" HEAD -- crates/media/native; then
  echo "The OCIO helper changed and must be rebuilt from this commit."
  echo "helper_changed=yes" >> "$GITHUB_OUTPUT"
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
  git diff --exit-code "$sha" HEAD -- "${final_sources[@]}" ':(exclude,glob)crates/*/README.md'
fi
echo "Reusing native runtime from $artifact at $sha (run $run)"
echo "artifact_name=$artifact" >> "$GITHUB_OUTPUT"
echo "usable=yes" >> "$GITHUB_OUTPUT"
