#!/usr/bin/env bash
set -euo pipefail

# Build Windows MSVC revolite.exe directly inside WSL via cargo-xwin.
# Usage:
#   ./scripts/build-win.sh [--release] [--copy-to /mnt/d/Dev/revolite]

PROFILE="debug"
CARGO_FLAGS=()
COPY_DIR=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --release)
      PROFILE="release"
      CARGO_FLAGS+=(--release)
      shift
      ;;
    --copy-to)
      COPY_DIR="$2"
      shift 2
      ;;
    *)
      echo "Unknown arg: $1" >&2
      exit 2
      ;;
  esac
done

export XWIN_ARCH=x86_64
cargo xwin build --target x86_64-pc-windows-msvc -p revolite-cli "${CARGO_FLAGS[@]}"

BIN="target/x86_64-pc-windows-msvc/${PROFILE}/revolite-cli.exe"
echo "Built: ${BIN}"

if [[ -n "${COPY_DIR}" ]]; then
  mkdir -p "${COPY_DIR}"
  cp "${BIN}" "${COPY_DIR}/revolite-cli.exe"
  echo "Copied to: ${COPY_DIR}/revolite-cli.exe"
fi
