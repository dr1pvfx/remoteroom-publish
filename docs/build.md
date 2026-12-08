# Building and packaging

Use stable Rust with Cargo, CMake, a C++17 compiler and OpenColorIO 2.5 or later. The native helper uses OCIO’s built-in ACES 2.0 Studio configuration. A frozen Cargo lockfile covers the Rust workspace.

```sh
cargo build --workspace --locked --release
cmake -S crates/media/native -B build/ocio -DCMAKE_BUILD_TYPE=Release
cmake --build build/ocio --config Release
cmake --install build/ocio --config Release --prefix "$PWD/build/runtime"
```

Place FFmpeg and FFprobe in `build/runtime/bin`. Both binaries must come from the same build. The runtime needs zscale, EXR, libx264, libx265 and prores_ks. Set `RR_RUNTIME_DIR="$PWD/build/runtime"` for local runs. The installed layout puts `runtime/bin` next to the CLI executable.

```sh
export PATH="$PWD/build/runtime/bin:$PATH"
cargo test --workspace --locked -- --include-ignored --test-threads=1
```

## macOS canary

The packaging script copies and relocates native dependencies, adds license notices, signs the bundle and creates a ZIP. It derives the minimum supported macOS version from the binaries’ load commands.

The canary uses Homebrew OpenColorIO, zimg, x264, x265 and WebP. The FFmpeg build script downloads and checks FFmpeg 8.1.2. The corresponding source archives for the two GPL encoders must match the shipped Homebrew revisions. The package includes those archives, the FFmpeg source and the build recipes.

```sh
export MACOSX_DEPLOYMENT_TARGET=26.0
bash packaging/build-ffmpeg.sh "$PWD/build/ffmpeg" "$PWD/build/ffmpeg-src"
bash packaging/macos-sources.sh "$PWD/build/codec-source"
python3 packaging/macos.py --binaries target/release --ffmpeg build/ffmpeg \
  --ocio-helper build/runtime/bin/rr-ocio --codec-sources build/codec-source \
  --xz-library build/codec-source/xz-build/liblzma.5.dylib --output dist
```

Use a fresh output directory for each package. On systems with a shared Cargo target directory, pass its actual release directory. Pass `--sign-identity` for Developer ID distribution. The default signature supports local development.

## Linux and Windows

The portable workflow builds the native GUI, CLI and media runtime on each target platform. It runs the packaged binaries with development tools removed from PATH. The workflow uploads the package, checksums, license notices and source materials as build artifacts. [Platform instructions](../packaging/portable.md)

## Release checks

The media tests render generated EXRs through all output codecs. They compare reference color patches and verify timing, audio, alpha, HDR tags and source-path metadata. The remote tests exercise missing shots, explicit task selection, exact revision replacement and paginated rooms. A live acceptance test also requires a disposable room and a deployed server that supports the publisher client.

