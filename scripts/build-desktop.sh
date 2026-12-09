#!/usr/bin/env bash
set -euo pipefail

# Build Windows MSVC RevoLite.exe desktop tray app directly inside WSL
# via native pnpm (frontend) + cargo-xwin (Tauri v2 Windows MSVC binary).
#
# Usage:
#   ./scripts/build-desktop.sh [--release] [--copy-to /mnt/c/Temp/revolite-gui]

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

echo "== 1. Build frontend assets =="
(cd apps/desktop && pnpm build)

echo "== 2. Cross-compile Tauri v2 RevoLite.exe (x86_64-pc-windows-msvc) =="
export PATH="${HOME}/.local/bin:${PATH}"
export XWIN_ARCH=x86_64
cargo xwin build --manifest-path apps/desktop/src-tauri/Cargo.toml \
  --target x86_64-pc-windows-msvc "${CARGO_FLAGS[@]}"

BIN="target/x86_64-pc-windows-msvc/${PROFILE}/RevoLite.exe"
echo "Built: ${BIN}"

if [[ -n "${COPY_DIR}" ]]; then
  mkdir -p "${COPY_DIR}"
  cp "${BIN}" "${COPY_DIR}/RevoLite.exe"
  echo "Copied to: ${COPY_DIR}/RevoLite.exe"
fi
