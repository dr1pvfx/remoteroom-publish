#!/usr/bin/env bash
# Package the Rust applications and the complete native media dependency closure.
set -euo pipefail
project=$(pwd)
temp=${RUNNER_TEMP:?}
prefix="$temp/native"
stage="$temp/deb"
app="$stage/opt/remoteroom-publish"
runtime="$app/runtime"
src="$temp/remoteroom-publish-linux-x64-sources"
mkdir -p "$stage/DEBIAN" "$stage/usr/bin" "$stage/usr/share/applications" \
  "$runtime/bin" "$runtime/lib" "$app/licenses/native" "$src" "$project/dist"
install -m 755 target/release/remoteroom-publish{,-desktop} "$app/"
if [[ "${RR_REUSE_NATIVE:-}" == yes ]]; then
  input="$temp/native-input"
  (cd "$input" && sha256sum -c SHA256SUMS)
  if ! test -d "$temp/earlier-canary/opt/remoteroom-publish/runtime"; then
    dpkg-deb -x "$input/remoteroom-publish-linux-x64.deb" "$temp/earlier-canary"
  fi
  earlier="$temp/earlier-canary/opt/remoteroom-publish"
  cp -a "$earlier/runtime/." "$runtime/"
  cp -a "$earlier/licenses/native/." "$app/licenses/native/"
  if [[ "${RR_REBUILD_HELPER:-}" == yes ]]; then
    install -m 755 "$temp/relinked-helper/rr-ocio" "$runtime/bin/rr-ocio"
    patchelf --set-rpath '$ORIGIN/../lib' "$runtime/bin/rr-ocio"
    linkage=$(ldd -r "$runtime/bin/rr-ocio")
    [[ "$linkage" != *'not found'* && "$linkage" != *'undefined symbol'* ]]
    [[ "$linkage" == *"$runtime/bin/../lib/libOpenColorIO."* || "$linkage" == *"$runtime/lib/libOpenColorIO."* ]]
    python3 packaging/portable-helper-sources.py "$input" "$project/dist" linux
  else
    cp "$input/remoteroom-publish-linux-x64-sources.tar.gz" "$project/dist/"
  fi
else
  install -m 755 "$prefix/bin/"{ffmpeg,ffprobe,rr-ocio} "$runtime/bin/"
  cp "$prefix/share/source/"* "$src/"
  cp "$prefix/share/source/"{COPYING.GPLv2,LICENSE.md} "$app/licenses/native/"
  cp "$temp/ociobuild/ocio.tar.gz" "$src/OpenColorIO-2.5.2.tar.gz"
  cp "$temp/ociobuild/src/LICENSE" "$app/licenses/native/OpenColorIO-LICENSE"
  cp packaging/{build-ffmpeg.sh,build-ocio-linux.sh,portable-linux.sh} "$src/"
  cp -R crates/media/native "$src/helper"

  # ldd gives the recursively resolved paths. Preserve dependency SONAMEs in the
  # bundle, including aliases. Keep glibc and the platform C++ runtime as OS deps.
  export LD_LIBRARY_PATH="$prefix/lib:$prefix/lib64${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  declare -A packages
  for binary in "$runtime/bin/"*; do
    libs=$(ldd "$binary")
    if [[ "$libs" == *'not found'* ]]; then echo "$libs" >&2; exit 1; fi
    while read -r name library; do
      case "$name" in libc.so.*|libm.so.*|libmvec.so.*|libdl.so.*|libpthread.so.*|librt.so.*|libgcc_s.so.*|libstdc++.so.*|libresolv.so.*|libutil.so.*) continue ;; esac
      install -m 755 "$library" "$runtime/lib/$name"
      actual=$(realpath "$library")
      if [[ "$actual" == "$prefix/"* ]]; then continue; fi
      # Debian records some files under /lib despite usrmerge.
      owner=$(dpkg-query -S "$actual" 2>/dev/null || dpkg-query -S "${actual#/usr}")
      owner=${owner%%: /*}
      packages["$owner"]=1
    done < <(awk '$2 == "=>" && $3 ~ /^\// {print $1, $3}' <<<"$libs")
  done
  for binary in "$runtime/bin/"*; do patchelf --set-rpath '$ORIGIN/../lib' "$binary"; done
  for lib in "$runtime/lib/"*; do patchelf --set-rpath '$ORIGIN' "$lib"; done
  unset LD_LIBRARY_PATH
  for binary in "$runtime/bin/"*; do
    libs=$(ldd "$binary")
    [[ "$libs" != *'not found'* ]] || { echo "$libs" >&2; exit 1; }
  done

  declare -A sources
  for owner in "${!packages[@]}"; do
    name=${owner%%:*}
    cp -L "/usr/share/doc/$name/copyright" "$app/licenses/native/$name-copyright"
    src_name=$(dpkg-query -W -f='${source:Package}' "$owner")
    src_version=$(dpkg-query -W -f='${source:Version}' "$owner")
    sources["$src_name=$src_version"]=1
  done
  # Source packages include the original source and the packager's patch series.
  mkdir -p "$src/ubuntu"
  for pkg in "${!sources[@]}"; do (cd "$src/ubuntu" && apt-get source --download-only "$pkg"); done
  # If OCIO fetched an external dependency, include the fetched source as well.
  if test -d "$temp/ociobuild/build/_deps"; then
    while IFS= read -r -d '' dep; do
      tar -C "$(dirname "$dep")" --exclude=.git -czf "$src/$(basename "$dep").tar.gz" "$(basename "$dep")"
    done < <(find "$temp/ociobuild/build/_deps" -maxdepth 1 -type d -name '*-src' -print0)
  fi
  tar -C "$temp" -czf "$project/dist/remoteroom-publish-linux-x64-sources.tar.gz" "$(basename "$src")"
fi
python3 packaging/gateway.py "$runtime/bin" "$app/licenses"
python3 packaging/portable-licenses.py "$app/licenses" x86_64-unknown-linux-gnu
ln -s /opt/remoteroom-publish/remoteroom-publish "$stage/usr/bin/remoteroom-publish"
ln -s /opt/remoteroom-publish/remoteroom-publish-desktop "$stage/usr/bin/remoteroom-publish-desktop"
cat > "$stage/usr/share/applications/io.remoteroom.publish.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=remoteroom publish
Exec=/opt/remoteroom-publish/remoteroom-publish-desktop %f
Terminal=false
Categories=AudioVideo;Video;
DESKTOP
version=$(cargo metadata --locked --format-version 1 --no-deps | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="remoteroom-publish"))')
cat > "$stage/DEBIAN/control" <<CONTROL
Package: remoteroom-publish
Version: $version
Architecture: amd64
Priority: optional
Section: video
Maintainer: remoteroom.io <support@remoteroom.io>
Depends: libc6 (>= 2.39), libstdc++6, libgcc-s1, libgtk-3-0t64, libwebkit2gtk-4.1-0, libx11-6, libxdo3, libdbus-1-3, libssl3t64, ca-certificates, gstreamer1.0-libav, gstreamer1.0-plugins-good
Description: Prepare and publish color-managed dailies to remoteroom.
 Includes the desktop app, CLI, local API, MCP and media runtime.
CONTROL
printf '%s\n' "Matching native source and build recipes accompany this package in remoteroom-publish-linux-x64-sources.tar.gz." > "$app/licenses/SOURCE.txt"
dpkg-deb --root-owner-group -Zxz --build "$stage" "$project/dist/remoteroom-publish-linux-x64.deb"
(cd dist && sha256sum ./*.deb ./*.tar.gz > SHA256SUMS)
