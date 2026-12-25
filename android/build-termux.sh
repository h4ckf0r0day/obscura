#!/data/data/com.termux/files/usr/bin/bash
set -euo pipefail

# Native aarch64 Termux build. Run from the repository root or from anywhere.
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

[ "$(rustc -vV | sed -n 's/^host: //p')" = "aarch64-linux-android" ] || {
  echo "Requires native aarch64 Termux Rust (host aarch64-linux-android)" >&2
  exit 1
}

FEATURES="${OBSCURA_ANDROID_FEATURES-render}"
PREFIX="${PREFIX:-/data/data/com.termux/files/usr}"

V8_VERSION="$(python3 - <<'PY'
import re
text = open("Cargo.lock", encoding="utf-8").read()
match = re.search(r'name = "v8"\nversion = "([^"]+)"', text)
print(match.group(1) if match else "")
PY
)"
if [ "$V8_VERSION" != "150.4.0" ]; then
  echo "This port pins V8 150.4.0; Cargo.lock has '$V8_VERSION'. Update android/build-termux.sh first." >&2
  exit 1
fi

V8_DIR="$ROOT/target/android-v8/v$V8_VERSION"
mkdir -p "$V8_DIR"
BASE="https://github.com/aidant/rusty_v8/releases/download/v$V8_VERSION"
ARCHIVE="librusty_v8_simdutf_release_aarch64-linux-android.a.gz"
BINDING="src_binding_simdutf_release_aarch64-linux-android.rs"
if [ ! -f "$V8_DIR/$ARCHIVE" ]; then
  curl -fL --retry 3 "$BASE/$ARCHIVE" -o "$V8_DIR/$ARCHIVE"
fi
if [ ! -f "$V8_DIR/$BINDING" ]; then
  curl -fL --retry 3 "$BASE/$BINDING" -o "$V8_DIR/$BINDING"
fi
printf '%s  %s\n' 0e2d1d8c4101cc6ff7242dd7252835e63884d2bba7e9c8c6463443ee6625fee8 "$V8_DIR/$ARCHIVE" | sha256sum -c -
printf '%s  %s\n' 7727826ae479bdb645e807239fb12d1f8e2e23de7a6cf16f5ee592690d1d8506 "$V8_DIR/$BINDING" | sha256sum -c -

export RUSTY_V8_ARCHIVE="$V8_DIR/$ARCHIVE"
export RUSTY_V8_SRC_BINDING_PATH="$V8_DIR/$BINDING"

# V8 calls Android compiler-rt's instruction-cache flush routine. Link it into
# every artifact, including build scripts that generate the startup snapshot.
BUILTINS="$(find "$PREFIX/lib/clang" -name 'libclang_rt.builtins-aarch64-android.a' -type f 2>/dev/null | sort -V | tail -n 1)"
if [ -z "$BUILTINS" ]; then
  echo "Android compiler-rt builtins archive not found under $PREFIX/lib/clang" >&2
  exit 1
fi

TLS_OBJECT="$V8_DIR/android-tls-align.o"
clang -c "$ROOT/android/android-tls-align.S" -o "$TLS_OBJECT"
export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=$TLS_OBJECT -C link-arg=-Wl,-u,__obscura_android_tls_align -C link-arg=$BUILTINS -C link-arg=-Wl,-z,max-page-size=16384"
export CARGO_INCREMENTAL=0
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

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

cargo build --profile release-dist -p obscura-cli --bins "${FEATURE_ARGS[@]}" \
  --config "patch.crates-io.deno_core.path=\"$VENDORED\""
