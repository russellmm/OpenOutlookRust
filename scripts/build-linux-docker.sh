#!/usr/bin/env bash
# Builds, tests, clippy-checks, and packages OpenOutlookRust inside the reusable
# Ubuntu 26.04 Docker builder image (`openoutlook-rust-builder:ubuntu26.04`) with
# persistent Cargo registry & target volumes.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
IMAGE="${OO_DOCKER_IMAGE:-openoutlook-rust-builder:ubuntu26.04}"
MODE="${1:-all}" # test | clippy | release | all

if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
  echo "Docker image '$IMAGE' not found. Build it first or set OO_DOCKER_IMAGE." >&2
  exit 1
fi

docker run --rm \
  -v "${REPO_ROOT}:/src" \
  -v openoutlook-cargo-cache:/root/.cargo/registry \
  -v openoutlook-target-cache:/work/target \
  -e "OO_MODE=${MODE}" \
  "$IMAGE" bash -lc '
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

    if [[ "$OO_MODE" == "test" || "$OO_MODE" == "all" ]]; then
      echo "=== cargo test --workspace ==="
      cargo test --workspace
    fi

    if [[ "$OO_MODE" == "clippy" || "$OO_MODE" == "all" ]]; then
      if rustup component list --installed | grep -q clippy; then
        echo "=== cargo clippy --workspace --all-targets ==="
        cargo clippy --workspace --all-targets -- -D warnings
      else
        echo "=== installing clippy component ==="
        rustup component add clippy
        cargo clippy --workspace --all-targets -- -D warnings
      fi
    fi

    if [[ "$OO_MODE" == "release" || "$OO_MODE" == "all" ]]; then
      echo "=== cargo build --release -p openoutlook-desktop ==="
      cargo build --release -p openoutlook-desktop
      OO_BUILD_DIR=/work bash /src/scripts/build-linux-deb.sh
    fi

    cp -f /work/Cargo.lock /src/Cargo.lock
  '

if [[ ( "$MODE" == "release" || "$MODE" == "all" ) && "${OO_SKIP_INSTALL:-0}" != "1" ]]; then
  echo "=== Installing updated OpenOutlook Rust to ~/.local/bin & Apps menu ==="
  bash "${SCRIPT_DIR}/install-linux-user.sh"
fi
