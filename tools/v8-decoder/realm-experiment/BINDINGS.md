# Static DOM bindings for the experimental browser

This optional Linux x86-64 build targets repeated navigation on controlled local fixtures. It uses the [realm replacement gates](README.md) and the same eight-document limit. The installer works on the pinned source tree. Regular Obscura builds and the original preparation command are unchanged.

## Build

Use a private checkout of rusty_v8 150.4.0 with the native retirement patch from this folder. Select `dispatch` with [variant.py](../variant.py) and build the matching native archive as described in the [decoder instructions](../README.md). For the profile-guided variant, regenerate profiles after a code change. The benchmark used an additional training run for the decoder object. Set `RUSTY_V8_ARCHIVE` to the absolute path of this archive before both Cargo passes.

From the root of the Obscura repository, use a fresh work directory and keep both builds on the same compiler, features and V8 archive. The second pass executes the first executable as a build tool. Use only a trusted binary from this source tree.

```sh
set -eu
kit="$PWD/tools/v8-decoder/realm-experiment"
work=$(mktemp -d)
python3 "$kit/prepare.py" "$work/experiment" --repo "$PWD" --bindings
cd "$work/experiment/project"
export CARGO_TARGET_DIR="$work/target"
export CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2
unset OBSCURA_SNAPSHOT_BUILDER OBSCURA_PRIVATE_BAKE
cargo build --release -p obscura-cli --bins --features render
cp "$CARGO_TARGET_DIR/release/obscura" "$work/builder"
export OBSCURA_SNAPSHOT_BUILDER="$work/builder"
cargo build --release -p obscura-cli --bins --features render
export OBSCURA_PRIVATE_BAKE=1
export OBSCURA_REALM_LIMIT=8 OBSCURA_PAIRED_REALMS=3
export OBSCURA_ISOLATE_STARTUP_CONCURRENCY=8
export OBSCURA_PARALLEL_RUNTIME=1 OBSCURA_EARLY_PREPARE=1
candidate="$CARGO_TARGET_DIR/release/obscura"
"$candidate" --v8-flags='--no-optimize-for-size --min-semi-space-size=4 --no-short-builtin-calls --invocation-count-for-feedback-allocation=64 --no-memory-reducer' serve
```

The measured launcher also preloaded the local gperftools tcmalloc minimal library. For comparison, leave the other flags unchanged and unset `OBSCURA_PRIVATE_BAKE` in a new process. This keeps the CDP changes but uses the original op registration path. Rerun both build passes after changes to dependencies or features. Keep the helper outside Cargo's output directory so Cargo cannot replace it during the second build.

## What is being tested

* The build helper uses the real 213-op declaration order. It temporarily removes the 114 page-specific entries during bootstrap, before a live document state exists, and then restores the exact descriptors. Only the isolated build helper enables V8 compiler intrinsics.
* The second build embeds the frame as static bytes. Startup validates frame bounds and a digest. Deno checks the op layout, callback aliases and reference slots before handing the snapshot to V8. These checks catch mismatches but cannot authenticate an untrusted compiler or guarantee ABI compatibility. The browser reads no snapshot file supplied at runtime.
* Each active document still owns fresh queues and native state. Baked callbacks use the pinned first table, routing through the active context's microtask queue. The baked path uses slow callbacks for 50 DOM ops with fast overloads. Measure sustained script performance separately.
* Common event accessors use literal property names generated from the pinned bootstrap. Every interface gets its own functions. The history poll reuses one compiled script per realm and reads live globals on each invocation.
* The CDP server reuses small parsed commands, avoids allocations on idle polls and groups bounded runs of already-produced events. The writer still sends individual WebSocket frames. Commands, interrupts and navigation commit replies remain immediate.

## Validation and limits

Run the [lifecycle checks](README.md) and `cargo nextest run --release --features render --no-fail-fast`. Include navigation rollback, asynchronous main and child frame requests, interception, heavy DOM writes, forced compaction and stale CDP handles. Compare both the original and the embedded paths. Before using this design on uncontrolled content, complete the lifetime and sanitizer work listed in the [retirement audit](retire/readme.md).

The developer flag `--trace-deserialization` caused a segmentation fault in both the reference and modified native release builds during a separate diagnostic. The cause is unresolved. Ordinary runs, compaction and fresh-engine probes are separate tests. A release without V8 allocation-timeout instrumentation cannot force a collection at one specific dispatch-allocation retry.

For the optional Linux x86-64 predecoded context experiment, keep a copy of the exact embedded frame. The [compact reader instructions](compact/README.md) explain how to verify its operations and build a matching native archive.
