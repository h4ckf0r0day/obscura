# Experimental V8 snapshot decoding

These optional patches apply to the source in the v8 150.4.0 crate locked by Obscura. Standard Cargo builds continue to use the upstream archive. Use a dedicated, fully provisioned rusty_v8 checkout with its matching Chromium dependencies and a release GN output directory. The published Cargo package omits the common ICU data and Chromium vendored Rust sources, so a copy of the package alone is incomplete.

* `loop` puts the heap-slot dispatcher inside the object loop in release Clang builds. The object loop stays out of line at its two callers. Root and handle paths, snapshot tags, barriers and validation are unchanged.
* `load` uses the V8 unaligned little-endian read on little-endian host and target pairs. The existing four-byte padding requirement, cursor advancement, mask and other byte orders remain unchanged.
* `both` enables the two changes together.
* `extended` additionally routes four common map operands directly through V8's original readers on the main isolate. Tracing and all other operand tags retain the generic dispatcher. Slot copies use a local source cursor and commit it once after the copy. Every destination store remains a relaxed atomic operation. The serialized format is unchanged.
* `dispatch` adds three experimental changes to `extended`. An ordinary strong reference avoids clearing three already-clear flags. Two initialization checks share one instance-type read. During main-isolate context restoration the dispatch reader can use an existing GC root for a startup-cache code reference. The cache must already be populated and stable. The reader uses the original path during tracing, startup, user code deserialization and for other reference types. No pointer survives the synchronous call. This is specific to the pinned V8 layout.
* `stock` restores the original files. Each patch step checks the exact expected SHA-256 before updating either file.

From the Obscura root, with Python 3.11 or later, GNU patch, Clang and Ninja installed, set `V8_SOURCE` to the absolute path of that private checkout. Use the same GN options for every variant. Match the Linux x86-64 Cargo configuration with custom libc++, SIMDUTF and the shared-library TLS model enabled. This configuration uses the standard uncompressed V8 build.

```sh
set -eu
mode=extended
python3 tools/v8-decoder/variant.py "$V8_SOURCE" "$mode"
ninja -C "$V8_SOURCE/out" -j4 rusty_v8
python3 tools/v8-decoder/check.py "$V8_SOURCE/out" --compiler "$(command -v clang++)"
mkdir -p target/native-v8
cp "$V8_SOURCE/out/obj/librusty_v8.a" "target/native-v8/$mode.a"
export RUSTY_V8_ARCHIVE="$PWD/target/native-v8/$mode.a"
CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 cargo build --release -p obscura-cli --bins --features render
```

Keep the archive variable for tests and change its path when switching variants so Cargo relinks the engine. Use a separate source directory per concurrent experiment or run them sequentially. Never switch while Ninja is running. The native checks cover all four encoded lengths, varied alignment, cursor state, sentinel bytes and slot reads. In extended mode they also extract the actual map dispatch body and exercise all 256 opcode values with simulated helper calls. The routing check does not feed invalid data into V8. Use release nextest and the browser obstacle course to check snapshot restore and integrated behavior.


For an optional Linux x86-64 Clang build with profile-guided optimization, follow [the PGO procedure](PGO.md). This needs separate instrumentation and profile-use builds. Measure the resulting executable on representative workloads outside the training set. The two extra decoder changes and profiling were tested together. Timing differences cannot be attributed to either change alone.
