#!/usr/bin/env bash
set -euo pipefail

# Android ARM64 engine build entrypoint.
# Requires host-runnable V8 mksnapshot configured for Android ARM64.
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TARGET="aarch64-linux-android"
: "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME to the installed Android NDK path}"
: "${CARGO_NDK:?Install cargo-ndk and set CARGO_NDK to its executable path}"

if [[ ! -d "${ANDROID_NDK_HOME}" ]]; then
  echo "ERROR: ANDROID_NDK_HOME is not a directory: ${ANDROID_NDK_HOME}" >&2
  exit 2
fi
if [[ ! -x "${CARGO_NDK}" ]]; then
  echo "ERROR: CARGO_NDK must point to an executable cargo-ndk: ${CARGO_NDK}" >&2
  exit 2
fi

if ! command -v rustup >/dev/null 2>&1; then
  echo "ERROR: rustup is required." >&2
  exit 2
fi
if ! command -v cargo >/dev/null 2>&1; then
  echo "ERROR: cargo is required." >&2
  exit 2
fi

rustup target add "${TARGET}"

# Prefer an explicit mksnapshot path. Auto-discovery is a convenience only.
CROSS_MKSNAPSHOT="${OBSCURA_CROSS_MKSNAPSHOT:-}"
if [[ -z "${CROSS_MKSNAPSHOT}" ]]; then
  CROSS_MKSNAPSHOT="$(find "${ROOT}/target" "${ROOT}/gn_out" "${ROOT}" -type f -name 'mksnapshot' -print -quit 2>/dev/null || true)"
fi
if [[ -z "${CROSS_MKSNAPSHOT}" || ! -f "${CROSS_MKSNAPSHOT}" || ! -x "${CROSS_MKSNAPSHOT}" ]]; then
  echo "ERROR: executable host mksnapshot targeting Android ARM64 is required." >&2
  echo "Set OBSCURA_CROSS_MKSNAPSHOT=/absolute/path/to/mksnapshot." >&2
  exit 3
fi
export OBSCURA_CROSS_MKSNAPSHOT="${CROSS_MKSNAPSHOT}"

cd "${ROOT}"
"${CARGO_NDK}" -t arm64-v8a build --release -p obscura --features api
