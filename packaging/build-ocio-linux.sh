#!/usr/bin/env bash
set -euo pipefail
prefix=${1:?pass an absolute installation directory}
work=${2:?pass a build directory}
mkdir -p "$work"
cd "$work"
curl --fail --location --retry 3 -o ocio.tar.gz https://github.com/AcademySoftwareFoundation/OpenColorIO/releases/download/v2.5.2/OpenColorIO-2.5.2.tar.gz
echo "cb8b0ae38fa523be8f899a0b2d6b8ca8cbcda7bc4322c91d1ac2b6b2a0082474  ocio.tar.gz" | sha256sum --check
mkdir -p src
tar -xf ocio.tar.gz --strip-components=1 -C src
cmake -S src -B build -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$prefix" -DOCIO_BUILD_APPS=OFF -DOCIO_BUILD_TESTS=OFF -DOCIO_BUILD_GPU_TESTS=OFF -DOCIO_BUILD_PYTHON=OFF -DOCIO_BUILD_DOCS=OFF -DOCIO_INSTALL_EXT_PACKAGES=MISSING
cmake --build build --parallel "${RR_BUILD_JOBS:-4}"
cmake --install build

