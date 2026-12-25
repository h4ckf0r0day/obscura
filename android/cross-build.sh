#!/usr/bin/env bash
set -euo pipefail

# Cross-build for aarch64 Android from a Linux host with the Android NDK.
# Without OBSCURA_ANDROID_SNAPSHOT the build uses the bundled snapshot when
# present, or falls back to runtime bootstrap.
: "${ANDROID_NDK_HOME:?Android NDK is required}"
export ANDROID_NDK_HOME
FEATURES="${OBSCURA_ANDROID_FEATURES-render,stealth}"

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
if [ -n "${OBSCURA_ANDROID_SNAPSHOT:-}" ]; then
  [ -f "$OBSCURA_ANDROID_SNAPSHOT" ] || {
    echo "OBSCURA_ANDROID_SNAPSHOT does not exist: $OBSCURA_ANDROID_SNAPSHOT" >&2
    exit 1
  }
  export OBSCURA_ANDROID_SNAPSHOT
  echo "Using supplied Android snapshot: $OBSCURA_ANDROID_SNAPSHOT"
else
  SNAPSHOT_ARCHIVE="$ROOT/android/snapshots/obscura-android-aarch64.bin.gz"
  if [ -f "$SNAPSHOT_ARCHIVE" ]; then
    mkdir -p "$ROOT/target/android-v8"
    OBSCURA_ANDROID_SNAPSHOT="$ROOT/target/android-v8/obscura-android-snapshot.bin"
    gzip -dc "$SNAPSHOT_ARCHIVE" > "$OBSCURA_ANDROID_SNAPSHOT"
    export OBSCURA_ANDROID_SNAPSHOT
    echo "Using bundled Android snapshot: $SNAPSHOT_ARCHIVE"
  else
    unset OBSCURA_ANDROID_SNAPSHOT
    echo "No Android snapshot supplied; building with runtime bootstrap"
  fi
fi

NDK="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64"
CC="$NDK/bin/aarch64-linux-android28-clang"
[ -x "$CC" ] || {
  echo "NDK cross compiler missing: $CC" >&2
  exit 1
}

V8_VERSION="$(python3 - <<'PY'
import re
text = open("Cargo.lock", encoding="utf-8").read()
match = re.search(r'name = "v8"\nversion = "([^"]+)"', text)
print(match.group(1) if match else "")
PY
)"
if [ "$V8_VERSION" != "150.4.0" ]; then
  echo "This port pins V8 150.4.0; Cargo.lock has '$V8_VERSION'." >&2
  exit 1
fi

V8_DIR="$ROOT/target/android-v8/v$V8_VERSION"
MIRROR="$ROOT/target/android-v8/mirror"
mkdir -p "$V8_DIR" "$MIRROR/v$V8_VERSION"
ANDROID_ARCHIVE="librusty_v8_simdutf_release_aarch64-linux-android.a.gz"
HOST_ARCHIVE="librusty_v8_simdutf_release_x86_64-unknown-linux-gnu.a.gz"
BINDING="src_binding_simdutf_release_aarch64-linux-android.rs"
for file in "$ANDROID_ARCHIVE" "$BINDING"; do
  if [ ! -f "$V8_DIR/$file" ]; then
    curl -fL --retry 3 "https://github.com/aidant/rusty_v8/releases/download/v$V8_VERSION/$file" -o "$V8_DIR/$file"
  fi
done
if [ ! -f "$V8_DIR/$HOST_ARCHIVE" ]; then
  curl -fL --retry 3 "https://github.com/denoland/rusty_v8/releases/download/v$V8_VERSION/$HOST_ARCHIVE" -o "$V8_DIR/$HOST_ARCHIVE"
fi
printf '%s  %s\n' 0e2d1d8c4101cc6ff7242dd7252835e63884d2bba7e9c8c6463443ee6625fee8 "$V8_DIR/$ANDROID_ARCHIVE" | sha256sum -c -
printf '%s  %s\n' f48762ca10d1f1fc605a441c5ae430ec8ce1e9e80f14d78fbc42cb878c30b476 "$V8_DIR/$HOST_ARCHIVE" | sha256sum -c -
printf '%s  %s\n' 7727826ae479bdb645e807239fb12d1f8e2e23de7a6cf16f5ee592690d1d8506 "$V8_DIR/$BINDING" | sha256sum -c -
cp "$V8_DIR/$ANDROID_ARCHIVE" "$V8_DIR/$HOST_ARCHIVE" "$V8_DIR/$BINDING" "$MIRROR/v$V8_VERSION/"
export RUSTY_V8_MIRROR="$MIRROR"
export RUSTY_V8_SRC_BINDING_PATH="$V8_DIR/$BINDING"
export OBSCURA_ANDROID_SNAPSHOT

"$CC" -c "$ROOT/android/android-tls-align.S" -o "$V8_DIR/android-tls-align.o"
BUILTINS="$(find "$NDK/lib/clang" -name 'libclang_rt.builtins-aarch64-android.a' -type f | sort -V | tail -n 1)"
[ -n "$BUILTINS" ] || {
  echo "Android compiler-rt builtins missing under $NDK/lib/clang" >&2
  exit 1
}
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC"
export CC_aarch64_linux_android="$CC"
export CXX_aarch64_linux_android="$NDK/bin/aarch64-linux-android28-clang++"
export AR_aarch64_linux_android="$NDK/bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=$V8_DIR/android-tls-align.o -C link-arg=-Wl,-u,__obscura_android_tls_align -C link-arg=$BUILTINS -C link-arg=-Wl,-z,max-page-size=16384 -C link-arg=-Wl,-rpath,\$ORIGIN"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export CARGO_INCREMENTAL=0

cargo fetch --locked
VENDORED="$(python3 "$ROOT/android/patch-deno-core.py")"

LOCK_BACKUP="$(mktemp)"
cp Cargo.lock "$LOCK_BACKUP"
restore_lock() {
  cp "$LOCK_BACKUP" Cargo.lock
  rm -f "$LOCK_BACKUP"
}
trap restore_lock EXIT

FEATURE_ARGS=()
if [ -n "$FEATURES" ]; then
  FEATURE_ARGS=(--features "$FEATURES")
fi

cargo build --profile release-dist --target aarch64-linux-android -p obscura-cli --bins "${FEATURE_ARGS[@]}" \
  --config "patch.crates-io.deno_core.path=\"$VENDORED\""

BIN_DIR="target/aarch64-linux-android/release-dist"
"$NDK/bin/llvm-readelf" -lW "$BIN_DIR/obscura" > "$V8_DIR/elf.txt"
grep -q '/system/bin/linker64' "$V8_DIR/elf.txt"
grep -Eq 'TLS +.*0x40$' "$V8_DIR/elf.txt"

DIST="$ROOT/target/android-dist"
mkdir -p "$DIST"
cp "$BIN_DIR/obscura" "$BIN_DIR/obscura-worker" "$DIST/"
CXX_RUNTIME="$NDK/sysroot/usr/lib/aarch64-linux-android/libc++_shared.so"
[ -f "$CXX_RUNTIME" ] || {
  echo "NDK C++ runtime missing: $CXX_RUNTIME" >&2
  exit 1
}
cp "$CXX_RUNTIME" "$DIST/"
tar -czf "$DIST/obscura-android-aarch64.tar.gz" -C "$DIST" obscura obscura-worker libc++_shared.so
(cd "$DIST" && sha256sum obscura-android-aarch64.tar.gz > SHA256SUMS)
echo "Android binaries packaged in $DIST"
