#!/usr/bin/env bash
# Use headers that match the pinned OCIO source, but link against the actual
# shared object extracted from the earlier verified application package.
set -euo pipefail
temp=${RUNNER_TEMP:?}
input="$temp/native-input"
(cd "$input" && sha256sum -c SHA256SUMS)
dpkg-deb -x "$input/remoteroom-publish-linux-x64.deb" "$temp/earlier-canary"
old="$temp/earlier-canary/opt/remoteroom-publish/runtime/lib"
sdk="$temp/relink-sdk"
bash packaging/build-ocio-linux.sh "$sdk" "$temp/ocio-headers-build"
sdk_library=$(find "$sdk" -type l -name 'libOpenColorIO.so' -print -quit)
test -n "$sdk_library"
soname=$(patchelf --print-soname "$sdk_library")
test -f "$old/$soname"
# Preserve CMake's import and include settings; replace the task-local SDK
# library with the exact previously shipped bytes before compiling the helper.
cp "$old/$soname" "$(realpath "$sdk_library")"
cmake -S crates/media/native -B "$temp/relinked-helper" -G Ninja \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH="$sdk" \
  "-DCMAKE_EXE_LINKER_FLAGS=-Wl,-rpath-link,$old"
cmake --build "$temp/relinked-helper" --parallel 4
