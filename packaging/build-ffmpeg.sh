#!/usr/bin/env bash
# Build the embedded runtime with a small, explicit set of external libraries.
set -euo pipefail
prefix=${1:?pass an absolute installation directory}
work=${2:?pass a build directory}
mkdir -p "$work"
cd "$work"
archive=ffmpeg-8.1.2.tar.xz
if ! test -f "$archive"; then curl --fail --location --retry 3 -o "$archive" "https://ffmpeg.org/releases/$archive"; fi
python3 - "$archive" <<'PY'
import hashlib, pathlib, sys
assert hashlib.sha256(pathlib.Path(sys.argv[1]).read_bytes()).hexdigest()=="464beb5e7bf0c311e68b45ae2f04e9cc2af88851abb4082231742a74d97b524c", "Unexpected FFmpeg archive"
PY
tar -xf "$archive"
cd ffmpeg-8.1.2
./configure --prefix="$prefix" --disable-autodetect --enable-gpl --enable-libx264 --enable-libx265 --enable-libzimg --enable-zlib --enable-libwebp --disable-debug --disable-doc --disable-ffplay --disable-network
make -j"${RR_BUILD_JOBS:-4}"
make install
mkdir -p "$prefix/share/source"
cp "../$archive" COPYING.GPLv2 LICENSE.md "$prefix/share/source/"

