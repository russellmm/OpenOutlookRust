#!/usr/bin/env bash
# Cross-compiles a self-contained Windows 11 x86_64 standalone build of OpenOutlookRust
# (`x86_64-pc-windows-gnu`) inside a reusable Ubuntu 26.04 + MinGW-w64 Docker builder image.
#
# Output: dist/windows-x64/OpenOutlook.exe (+ openoutlook-oauth.json if present in repo root).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
BASE_IMAGE="${OO_DOCKER_IMAGE:-openoutlook-rust-builder:ubuntu26.04}"
WIN_IMAGE="${OO_WIN_DOCKER_IMAGE:-openoutlook-rust-win-builder:ubuntu26.04}"
OUT_DIR="${1:-${REPO_ROOT}/dist/windows-x64}"

if ! docker image inspect "$WIN_IMAGE" >/dev/null 2>&1; then
  if ! docker image inspect "$BASE_IMAGE" >/dev/null 2>&1; then
    echo "Base Docker image '$BASE_IMAGE' not found." >&2
    exit 1
  fi
  echo "=== Building reusable Windows cross-compiler Docker image ($WIN_IMAGE) ==="
  docker build -t "$WIN_IMAGE" - <<EOF
FROM ${BASE_IMAGE}
RUN apt-get update && apt-get install -y --no-install-recommends \
      gcc-mingw-w64-x86-64 \
      g++-mingw-w64-x86-64 \
      binutils-mingw-w64-x86-64 \
      mingw-w64-tools \
    && rm -rf /var/lib/apt/lists/*
RUN rustup target add x86_64-pc-windows-gnu
EOF
fi

mkdir -p "$OUT_DIR"

docker run --rm \
  -v "${REPO_ROOT}:/src" \
  -v openoutlook-cargo-cache:/root/.cargo/registry \
  -v openoutlook-win-target-cache:/work/target \
  "$WIN_IMAGE" bash -lc '
    set -euo pipefail
    mkdir -p /work
    rm -rf /work/Cargo.toml /work/Cargo.lock /work/native /work/crates /work/apps /work/scripts /work/openoutlook-oauth.json
    cp -a /src/Cargo.toml /src/Cargo.lock /src/native /src/crates /src/apps /src/scripts /work/
    if [[ -f /src/openoutlook-oauth.json ]]; then
      cp -f /src/openoutlook-oauth.json /work/openoutlook-oauth.json
    fi
    cd /work

    echo "=== Toolchain ==="
    rustc --version
    cargo --version
    x86_64-w64-mingw32-gcc --version | head -n 1

    export TARGET_CC=x86_64-w64-mingw32-gcc
    export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
    export CXX_x86_64_pc_windows_gnu=x86_64-w64-mingw32-g++
    export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C link-arg=-static-libgcc -C link-arg=-Wl,-Bstatic,-lpthread,-Bdynamic"

    echo "=== cargo build --release --target x86_64-pc-windows-gnu -p openoutlook-desktop ==="
    cargo build --release --target x86_64-pc-windows-gnu -p openoutlook-desktop

    EXE="target/x86_64-pc-windows-gnu/release/openoutlook-desktop.exe"
    x86_64-w64-mingw32-strip "$EXE" || true

    echo "=== PE Format & Imported DLLs ==="
    x86_64-w64-mingw32-objdump -f "$EXE"
    x86_64-w64-mingw32-objdump -p "$EXE" | grep -E "Subsystem|DLL Name:" | sort -u

    echo "=== Checking for non-OS MinGW runtime DLL dependencies ==="
    if x86_64-w64-mingw32-objdump -p "$EXE" | grep -iE "DLL Name:.*(libgcc|libwinpthread|libstdc\+\+|libopenpst|libssl|libcrypto)"; then
      echo "ERROR: Unexpected non-OS runtime DLL dependency detected!" >&2
      exit 1
    fi
    echo "PASS: Zero non-OS DLL dependencies (100% self-contained Windows 11 executable)"

    mkdir -p /src/dist/windows-x64
    cp -f "$EXE" /src/dist/windows-x64/OpenOutlook.exe
    chmod 0664 /src/dist/windows-x64/OpenOutlook.exe || true

    WV2="target/x86_64-pc-windows-gnu/release/WebView2Loader.dll"
    if [[ -f "$WV2" ]]; then
      cp -f "$WV2" /src/dist/windows-x64/WebView2Loader.dll
      chmod 0664 /src/dist/windows-x64/WebView2Loader.dll || true
    else
      echo "ERROR: WebView2Loader.dll not found in release output!" >&2
      exit 1
    fi
    ls -lh /src/dist/windows-x64/
  '

if [[ "$OUT_DIR" != "${REPO_ROOT}/dist/windows-x64" ]]; then
  cp -f "${REPO_ROOT}/dist/windows-x64/OpenOutlook.exe" "${OUT_DIR}/OpenOutlook.exe"
  cp -f "${REPO_ROOT}/dist/windows-x64/WebView2Loader.dll" "${OUT_DIR}/WebView2Loader.dll"
fi

if [[ -f "${REPO_ROOT}/openoutlook-oauth.json" ]]; then
  cp -f "${REPO_ROOT}/openoutlook-oauth.json" "${OUT_DIR}/openoutlook-oauth.json"
fi

echo "Windows 11 standalone build staged in: ${OUT_DIR}"
ls -lh "${OUT_DIR}"
