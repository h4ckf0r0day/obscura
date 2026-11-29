#!/usr/bin/env bash
set -euo pipefail

# Android ARM64 engine build entrypoint.
# Obscura's deno_core build.rs requires a V8 cross-mksnapshot binary for
# target-compatible startup snapshots. This script intentionally fails early if
# that prerequisite is missing rather than silently generating a host snapshot.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TARGET="aarch64-linux-android"
: "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME to the installed Android NDK path}"
: "${CARGO_NDK:?Install cargo-ndk and set CARGO_NDK to its executable path}"

if ! command -v rustup >/dev/null 2>&1; then
  echo "ERROR: rustup is required." >&2
  exit 2
fi
if ! command -v cargo >/dev/null 2>&1; then
  echo "ERROR: cargo is required." >&2
  exit 2
fi

rustup target add "${TARGET}"
if ! find "${ROOT}/target" "${ROOT}/gn_out" "${ROOT}" -type f -name 'cross-mksnapshot' -print -quit 2>/dev/null | grep -q .; then
  echo "ERROR: target ARM64 Android cross-mksnapshot not found." >&2
  echo "Obscura's deno_core build.rs requires it to create a target-compatible V8 startup snapshot." >&2
  echo "Build/provide the V8 cross-mksnapshot tool before compiling this engine." >&2
  exit 3
fi

cd "${ROOT}"
"${CARGO_NDK}" build --release --target "${TARGET}" -p obscura --features api
