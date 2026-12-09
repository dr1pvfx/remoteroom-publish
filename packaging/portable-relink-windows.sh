#!/usr/bin/env bash
set -euo pipefail
[[ "$MSYSTEM" == UCRT64 ]]
temp=$(cygpath -u "${RUNNER_TEMP:?}")
input="$temp/native-input"
(cd "$input" && tr -d '\r' < SHA256SUMS | sha256sum -c -)
archive="$input/remoteroom-publish-windows-x64.zip"
installed="/ucrt64"
# Verify the installed SDK's DLL is byte-identical to the DLL in the earlier
# application before using its headers and import library for the new helper.
package=mingw-w64-ucrt-x86_64-opencolorio
mapfile -t libs < <(pacman -Qlq "$package" | awk 'tolower($0) ~ /\/bin\/[^/]*opencolorio[^/]*\.dll$/')
(( ${#libs[@]} > 0 ))
python - "$archive" "${libs[@]}" <<'PY'
from pathlib import Path
import sys
import zipfile

with zipfile.ZipFile(sys.argv[1]) as archive:
    files = {path.replace("\\", "/").lower(): path for path in archive.namelist()}
    for lib in map(Path, sys.argv[2:]):
        member = f"remoteroom-publish-windows-x64/runtime/bin/{lib.name}".lower()
        if archive.read(files[member]) != lib.read_bytes():
            sys.exit("The OCIO SDK differs from the verified DLL. Build Windows without native_from_run.")
PY
cmake -S crates/media/native -B "$temp/relinked-helper" -G Ninja \
  -DCMAKE_BUILD_TYPE=Release "-DCMAKE_PREFIX_PATH=$installed"
cmake --build "$temp/relinked-helper" --parallel 4
