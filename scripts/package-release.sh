#!/usr/bin/env bash
set -euo pipefail

# Build Windows x64 Release binaries (GUI RevoLite.exe + CLI revolite-cli.exe)
# and assemble the portable GitHub Release archive + SHA256SUMS.txt.
#
# Usage:
#   ./scripts/package-release.sh [v0.6.0]

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"

VERSION="${1:-}"
if [[ -z "${VERSION}" ]]; then
  RAW_VER="$(grep -m1 '^version = "' Cargo.toml | sed 's/version = "\(.*\)"/\1/')"
  VERSION="v${RAW_VER}"
fi

OUT_DIR="${ROOT_DIR}/dist/release"
STAGE_DIR="${OUT_DIR}/RevoLite-${VERSION}-win64-portable"
ZIP_NAME="RevoLite-${VERSION}-win64-portable.zip"

echo "== 1. Build Windows MSVC Desktop GUI (RevoLite.exe) =="
./scripts/build-desktop.sh --release

echo "== 2. Build Windows MSVC CLI (revolite-cli.exe) =="
./scripts/build-win.sh --release

echo "== 3. Stage portable archive (${ZIP_NAME}) =="
rm -rf "${STAGE_DIR}" "${OUT_DIR}/${ZIP_NAME}" "${OUT_DIR}/SHA256SUMS.txt"
mkdir -p "${STAGE_DIR}"

cp "target/x86_64-pc-windows-msvc/release/RevoLite.exe" "${STAGE_DIR}/RevoLite.exe"
cp "target/x86_64-pc-windows-msvc/release/revolite-cli.exe" "${STAGE_DIR}/revolite-cli.exe"
cp "LICENSE" "${STAGE_DIR}/LICENSE"
cp "README.md" "${STAGE_DIR}/README.md"
cp "CHANGELOG.md" "${STAGE_DIR}/CHANGELOG.md"

(
  cd "${OUT_DIR}"
  zip -9 -r "${ZIP_NAME}" "RevoLite-${VERSION}-win64-portable" >/dev/null
  sha256sum "${ZIP_NAME}" > SHA256SUMS.txt
)

rm -rf "${STAGE_DIR}"

echo "== Done =="
ls -lh "${OUT_DIR}/${ZIP_NAME}" "${OUT_DIR}/SHA256SUMS.txt"
cat "${OUT_DIR}/SHA256SUMS.txt"
