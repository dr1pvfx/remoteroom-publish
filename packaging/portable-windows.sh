#!/usr/bin/env bash
# Run in MSYS2 UCRT64. Rust binaries come from the separate MSVC build.
set -euo pipefail
[[ "$MSYSTEM" == UCRT64 ]]
temp=$(cygpath -u "${RUNNER_TEMP:?}")
prefix="$temp/rr-compiled-media"
app="$temp/remoteroom-publish-windows-x64"
src="$temp/remoteroom-publish-windows-x64-sources"
runtime="$app/runtime/bin"
mkdir -p "$runtime" "$app/licenses/native" "$src/msys2"
install -m 755 "$prefix/bin/"{ffmpeg,ffprobe,rr-ocio}.exe "$runtime/"
install -m 755 target/x86_64-pc-windows-msvc/release/remoteroom-publish{,-desktop}.exe "$app/"
cp "$prefix/share/source/"* "$src/"
cp "$prefix/share/source/"{COPYING.GPLv2,LICENSE.md} "$app/licenses/native/"
cp packaging/{build-ffmpeg.sh,portable-windows-compile.sh,portable-windows.sh,portable-windows.ps1} "$src/"
cp -R crates/media/native "$src/helper"

declare -A sources done_dll
queue=("$runtime/"*.exe "$app/"*.exe)
system32=$(cygpath -u "$SYSTEMROOT")/System32
while (("${#queue[@]}")); do
  binary=${queue[0]}
  queue=("${queue[@]:1}")
  imports=$(objdump -p "$binary")
  while read -r dll; do
    key=${dll,,}
    case "$key" in api-ms-*.dll|ext-ms-*.dll) continue ;; esac
    [[ -z "${done_dll[$key]+x}" ]] || continue
    done_dll[$key]=1
    source="/ucrt64/bin/$dll"
    if ! test -f "$source"; then
      if test -f "$system32/$dll"; then continue; fi
      echo "Unresolved DLL $dll imported by $binary" >&2
      exit 1
    fi
    install -m 755 "$source" "$runtime/$dll"
    queue+=("$runtime/$dll")
    pkg=$(pacman -Qoq "$source")
    ver=$(pacman -Q "$pkg" | cut -d' ' -f2)
    manifest="/var/lib/pacman/local/$pkg-$ver/desc"
    base=$(awk '/^%BASE%$/ {getline; print; exit}' "$manifest")
    [[ -n "$base" ]] || base=$pkg
    sources["$base-${ver#*:}"]=1
    # Some packages keep license notices under the non-prefixed library name.
    while read -r item; do
      if [[ "$item" == */share/licenses/* && -f "$item" ]]; then
        mkdir -p "$app/licenses/native/$pkg"
        cp "$item" "$app/licenses/native/$pkg/"
      fi
    done < <(pacman -Qlq "$pkg")
  done < <(awk '/DLL Name:/ {print $3}' <<<"$imports" | tr -d '\r')
done
# The distribution ships an ASCII-armored keyring with a .gpg suffix.
# gpgv accepts a dearmored public ring and needs no administrator privileges.
keyring="$temp/msys2-source-verification.gpg"
gpg --no-options --batch --yes --dearmor --output "$keyring" /usr/share/pacman/keyrings/msys2.gpg
for name in "${!sources[@]}"; do
  archive="$name.src.tar.zst"
  base_url="https://repo.msys2.org/mingw/sources/$archive"
  curl -fsSL --retry 3 "$base_url" -o "$src/msys2/$archive"
  curl -fsSL --retry 3 "$base_url.sig" -o "$src/msys2/$archive.sig"
  gpgv --keyring "$keyring" "$src/msys2/$archive.sig" "$src/msys2/$archive"
done
cp packaging/portable-start.cmd "$app/Start remoteroom publish.cmd"
printf '%s\n' "Matching native sources, patch sets and recipes accompany this ZIP in remoteroom-publish-windows-x64-sources.tar.gz." > "$app/licenses/SOURCE.txt"
mkdir -p dist
tar -C "$temp" -czf dist/remoteroom-publish-windows-x64-sources.tar.gz "$(basename "$src")"
