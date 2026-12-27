# Predecoded context experiment

This opt-in Linux x86-64 reader targets the private uncompressed V8 release build with indirect handles, no sandbox and the 213-op render profile. Use only on controlled test pages. The [binding and lifetime constraints](../BINDINGS.md) still apply. Neither tool changes the V8 checkout or enables the experiment in ordinary builds.

## Prerequisites

First complete the [two-pass binding build](../BINDINGS.md) using a private rusty_v8 150.4.0 tree in dispatch mode with the retirement patch. Keep its GN directory at `$source/out` and preserve the archive used by that build. Use Python 3.11 or later without optimization. The tools need a trusted local checkout, Ninja build graph and frame. File digests detect stale artifacts but cannot establish their provenance.

Use the same toolchain, target, features and Cargo target directory for every step. Set `kit` and `work` as in the binding instructions, `source` to the private rusty_v8 crate root, and `frame` to the absolute path of the exact OBSCURA_OPS.bin in the second build's obscura-js output. Multiple build directories may hold different frames.

```sh
set -eu
mkdir "$work/recorded"
cp "$frame" "$work/recorded/frame.bin"
frame="$work/recorded/frame.bin"
python3 -B "$kit/compact/compact.py" --check "$frame"
python3 -B "$kit/compact/compact.py" "$frame" --source "$source" --out "$work/compact-vfs"
python3 -B "$kit/compact/archive.py" --source "$source" --overlay "$work/compact-vfs" \
  --archive "$RUSTY_V8_ARCHIVE" --out "$work/native-compact"
```

Check mode uses the standard library and needs only the frame. It compares the generated C++ arrays with an independent interpretation of the context and tests deliberately corrupted operations in memory. The check includes the hot ring, object and map identities, slot destinations, weak references, dispatch entries, deferred references, raw bytes and postprocessing order. It does not execute V8.

The overlay command repeats the comparison and checks pinned source hashes. The generated overlay includes machine-local absolute paths. Keep the generated files in place. The archive command uses the original Clang command from Ninja, checks that plan.inc was a compiler dependency and replaces only deserializer.o in a new archive. It takes an optional `--ar` path to llvm-ar and `--profile` path to a matching Clang profile. Retrain after changing the reader. A normal profile from the generic decoder will not cover this path.

## Link the verified frame

Reuse the exact output of your trusted helper. A new snapshot compilation may change the bytes. The small build helper below returns that recorded output at compile time. It never runs as a browser.

```sh
cat >"$work/recorded/builder" <<'SH'
#!/bin/sh
set -eu
test "$#" = 1
test "$1" = --internal-obscura-bake-only
test "$OBSCURA_PRIVATE_CHILD" = 1
exec "${0%/*}/cat" "${0%/*}/frame.bin"
SH
ln -s "$(command -v cat)" "$work/recorded/cat"
chmod 700 "$work/recorded/builder"
export OBSCURA_SNAPSHOT_BUILDER="$work/recorded/builder"
export RUSTY_V8_ARCHIVE="$work/native-compact/compact.a"
cd "$work/experiment/project"
CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 cargo build --release -p obscura-cli --bins --features render
export OBSCURA_PRIVATE_BAKE=1
```

The helper runs with an empty environment except for the private child marker. The helper uses the local cat executable linked in the recorded directory. Keep the same [experimental runtime settings](../BINDINGS.md). Confirm the final executable contains the entire recorded frame and the intended decoder. Do not reuse this build helper after a source, feature, V8 or dependency change.

## Runtime guards and limits

Only a byte-for-byte matching context can use the generated plan. For bytes in a read-only load segment of the main executable, the first comparison publishes the immutable address. Subsequent matches at that address require the exact length. Other buffers still require a complete comparison. Serialization, user code, writable read-only space, unsupported configurations and tracing retain the ordinary reader.

The shared literal table contains raw words, immutable roots and references to sealed read-only pages. Each restore checks the two page bases and bounds and all referenced constant roots. Concurrent initialization or different identities use a local table. Movable references and attached objects are always resolved in the active isolate. Each object uses the V8 allocator, an indirect handle, regular initialization, write barriers for movable references, and normal postprocessing. No JS object or mutable page data is shared by the plan. The verified format excludes trailing embedder fields.

The reader assumes the exact pinned V8 ABI and trusted snapshots. The generated program uses compact indices without per-slot release bounds checks. Do not bypass generation or verification. Repeat normal and forced-moving-GC tests, old-context lifetime checks, rollback, delayed callbacks, CDP content verification, pressure and fallback tests after each change. The [tracing issue and missing forced allocation-retry coverage](../BINDINGS.md) remain open.
