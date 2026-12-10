#!/usr/bin/env bash
set -euo pipefail

VERSION="${OPENTUI_VERSION:-0.9.17}"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${ROOT_DIR}/vendor/opentui-native"

OS="$(uname -s)"
ARCH="$(uname -m)"

case "${OS}" in
  Linux)
    case "${ARCH}" in
      x86_64|amd64) TARGET="linux-x64" ;;
      aarch64|arm64) TARGET="linux-arm64" ;;
      *) echo "Unsupported Linux architecture: ${ARCH}" >&2; exit 1 ;;
    esac
    ;;
  Darwin)
    case "${ARCH}" in
      arm64|aarch64) TARGET="darwin-arm64" ;;
      x86_64) TARGET="darwin-x64" ;;
      *) echo "Unsupported macOS architecture: ${ARCH}" >&2; exit 1 ;;
    esac
    ;;
  *)
    echo "Unsupported OS: ${OS}. Download opentui-native-v${VERSION}-<platform>.zip manually into vendor/opentui-native." >&2
    exit 1
    ;;
esac

ARCHIVE="opentui-native-v${VERSION}-${TARGET}.zip"
URL="https://github.com/anomalyco/opentui/releases/download/v${VERSION}/${ARCHIVE}"

if [[ -f "${OUT_DIR}/opentui.h" && -f "${OUT_DIR}/.version" ]] && [[ "$(cat "${OUT_DIR}/.version")" == "${VERSION}:${TARGET}" ]]; then
  echo "OpenTUI native library v${VERSION} (${TARGET}) is already installed in ${OUT_DIR}."
  exit 0
fi

TMP_ZIP="$(mktemp -t opentui-native.XXXXXX.zip)"
trap 'rm -f "${TMP_ZIP}"' EXIT

echo "Downloading ${URL}..."
curl -fL --retry 3 --retry-delay 1 -o "${TMP_ZIP}" "${URL}"

rm -rf "${OUT_DIR}"
mkdir -p "${OUT_DIR}"
unzip -q -o "${TMP_ZIP}" -d "${OUT_DIR}"
printf '%s:%s\n' "${VERSION}" "${TARGET}" > "${OUT_DIR}/.version"

echo "Extracted OpenTUI native library v${VERSION} (${TARGET}) to ${OUT_DIR}."
ls -la "${OUT_DIR}"
