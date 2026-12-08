#!/usr/bin/env bash
set -euo pipefail
[[ "$MSYSTEM" == UCRT64 ]]
temp=$(cygpath -u "${RUNNER_TEMP:?}")
prefix="$temp/native"
compiled="$temp/rr-compiled-media"
mkdir -p "$compiled/bin" "$compiled/share/source"
bash packaging/build-ffmpeg.sh "$prefix" "$temp/ffbuild"
cmake -S crates/media/native -B "$temp/helper" -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH=/ucrt64
cmake --build "$temp/helper" --parallel 4
install -m 755 "$prefix/bin/"{ffmpeg,ffprobe}.exe "$temp/helper/rr-ocio.exe" "$compiled/bin/"
cp "$prefix/share/source/"* "$compiled/share/source/"
