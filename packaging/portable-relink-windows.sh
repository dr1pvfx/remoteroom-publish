#!/usr/bin/env bash
set -euo pipefail
[[ "$MSYSTEM" == UCRT64 ]]
temp=$(cygpath -u "${RUNNER_TEMP:?}")
input="$temp/native-input"
(cd "$input" && sha256sum -c SHA256SUMS)
archive="$input/remoteroom-publish-windows-x64.zip"
installed="/ucrt64"
# Verify the installed SDK's DLL is byte-identical to the DLL in the earlier
# application before using its headers and import library for the new helper.
package=mingw-w64-ucrt-x86_64-opencolorio
mapfile -t libs < <(pacman -Qlq "$package" | awk 'tolower($0) ~ /\/bin\/[^/]*opencolorio[^/]*\.dll$/')
(( ${#libs[@]} > 0 ))
mkdir -p "$temp/compare-dll"
bsdtar -xf "$archive" -C "$temp/compare-dll"
runtime="$temp/compare-dll/remoteroom-publish-windows-x64/runtime/bin"
for lib in "${libs[@]}"; do
  file=$(basename "$lib")
  if ! cmp -s "$lib" "$runtime/$file"; then
    echo "The available OCIO SDK differs from the verified DLL. Build Windows without native_from_run." >&2
    exit 1
  fi
done
cmake -S crates/media/native -B "$temp/relinked-helper" -G Ninja \
  -DCMAKE_BUILD_TYPE=Release "-DCMAKE_PREFIX_PATH=$installed"
cmake --build "$temp/relinked-helper" --parallel 4
