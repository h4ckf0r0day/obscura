# Optional Clang profile-guided optimization

This recipe targets Linux x86-64 and the uncompressed V8 150.4.0 release build. It recompiles 37 selected V8 translation units, including the decoder, property lookup, string tables, parser and bytecode generation. The exact object list is in [pgo.py](pgo.py). Cargo's default archive is unaffected.

## Prepare a private build

Start at the Obscura root with Python 3.11+, Ninja and a private GN checkout built in [extended mode](README.md). Finish the full `rusty_v8` build first so every dependent object already includes the header changes. Set `V8_SOURCE` to the absolute private crate directory. Put Clang's matching `llvm-ar`, `llvm-nm`, `llvm-profdata` and `ld.lld` on PATH. The tested compiler was Clang 23. Use the same compiler, flags and source tree throughout.

```sh
set -eu
tool=tools/v8-decoder/pgo.py
work=$(mktemp -d)
echo "$work"
python3 "$tool" plan "$V8_SOURCE" "$work" > "$work/plan.json"
python3 "$tool" instrument "$V8_SOURCE" "$work" -j 2
```

The read-only plan prints JSON containing the selected compile commands for both builds. Check that `extended` is true and `selected` is 37. For a different GN output directory pass `--out /absolute/path` in every phase. If Clang cannot locate compiler-rt, supply `--runtime /absolute/path/libclang_rt.profile-x86_64.a` to `instrument`. Use `--lld /absolute/path/ld.lld` to select a different linker. GN must emit direct Clang++ compile commands with separate dependency files and a regular GNU-format archive.

## Train and build

Use the same shell and a dedicated Cargo target directory. The instrumented archive includes the profiling runtime needed by both the snapshot builder and the CLI. Keep build-time profiles out of the training set.

```sh
unset LLVM_PROFILE_FILE
export CARGO_TARGET_DIR="$work/cargo"
export CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2
export RUSTY_V8_ARCHIVE="$work/instrument/librusty_v8.a"
cargo build --release -p obscura-cli --bins --features render
cmp "$RUSTY_V8_ARCHIVE" "$CARGO_TARGET_DIR/release/build/gn_out/obj/librusty_v8.a"
python3 "$tool" train "$V8_SOURCE" "$work" --cli "$CARGO_TARGET_DIR/release/obscura"
python3 "$tool" use "$V8_SOURCE" "$work" -j 2
export RUSTY_V8_ARCHIVE="$work/use/librusty_v8.a"
cargo build --release -p obscura-cli --bins --features render
cmp "$RUSTY_V8_ARCHIVE" "$CARGO_TARGET_DIR/release/build/gn_out/obj/librusty_v8.a"
```

Training runs four separate CLI processes against a temporary loopback HTTP server. It checks a blank document, a scripted DOM update, 5,000 connected rows, and an external script that fetches JSON. Each must produce a correct result and one nonempty profile. The inline table fixture is specific to this recipe. Training uses no external sites or crawl inputs.

The tool verifies the source pins, GN archive member order and contents, compile command fingerprint, and raw profile hashes. The use phase merges only the four training files, checks executed blocks for core functions and rejects stale instrumentation or leftover profiler symbols. Per-phase manifests identify inputs and successful outputs. Compare the linked archive after both Cargo builds to catch accidental reuse of a different archive. Keep the work directory until testing finishes. A failed phase leaves its logs in place. Restart with a fresh work directory if inputs change.

Run release tests with the final archive exported. Compare the final executable with a non-PGO extended build on independent workloads, including concurrent clients. Check wall time, peak memory and output equivalence. Profile-guided code layout can improve one workload and slow another.
