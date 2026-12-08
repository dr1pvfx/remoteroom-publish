#!/usr/bin/env bash
set -euo pipefail
out=${1:?pass an output directory}
mkdir -p "$out"
curl -fLsS --retry 3 https://code.videolan.org/videolan/x264/-/archive/b35605ace3ddf7c1a5d67a2eb553f034aef41d55/x264-b35605ace3ddf7c1a5d67a2eb553f034aef41d55.tar.gz -o "$out/x264-b35605a.tar.gz"
curl -fLsS --retry 3 https://bitbucket.org/multicoreware/x265_git/downloads/x265_4.2.tar.gz -o "$out/x265_4.2.tar.gz"
curl -fLsS --retry 3 https://github.com/tukaani-project/xz/releases/download/v5.8.4/xz-5.8.4.tar.gz -o "$out/xz-5.8.4.tar.gz"
test "$(shasum -a 256 "$out/xz-5.8.4.tar.gz" | cut -d' ' -f1)" = 0014c7886930454fe8bd4228665b51af55eeae560ea135c9c4cd33f55b2591d9
tar -xf "$out/xz-5.8.4.tar.gz" -C "$out"
cmake -S "$out/xz-5.8.4" -B "$out/xz-build" -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-26.0}" -DBUILD_SHARED_LIBS=ON -DBUILD_TESTING=OFF
cmake --build "$out/xz-build" --target liblzma --parallel 4
