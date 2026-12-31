# Experimental context replacement for Obscura

For the optional two-pass Linux build, see [static DOM bindings](BINDINGS.md).

This experiment is for controlled local fixtures. It changes the native embedder, the pinned deno_core crate and the Obscura host. A fresh V8 context and per-document queue replace the previous ones on eligible committed visits. An isolate keeps native callback tables and prior realms alive for at most eight documents. The experimental launch settings change memory behavior. See the lifetime assumptions below. No general isolation guarantee has been established.

## Reproduce the source

Use a checkout containing commit `303911fd36d9766069c1fb573c1c52c88e28155c`, a cached deno_core 0.412.0 crate, Python, GNU patch and tar. The script creates a separate directory and leaves the checkout and Cargo registry unchanged. The patch includes the CDP changes. Run from the Obscura repository.

```sh
kit="$PWD/tools/v8-decoder/realm-experiment"
work=$(mktemp -d)
python3 "$kit/prepare.py" "$work/experiment" --repo "$PWD"
```

Apply the extended decoder patches using the local tools/v8-decoder/README.md at that commit. In a private rusty_v8 150.4.0 source tree also apply the native retirement patch before building. Rebuild the native archive after updating the patch. The binding now deletes each queue returned by `MicrotaskQueue::New(...).release()` when its Rust owner drops. Earlier archives only ran the destructor and leaked the allocation.

The recorded candidate used the optional profile-guided build described in tools/v8-decoder/PGO.md. It recompiled the heap finalization task after training, and verified that only its object changed relative to that archive. A fresh training run can produce different machine code.

```sh
patch -d "$V8_SOURCE" -p1 -F 0 < "$kit/native.patch"
# Build rusty_v8 as in the local decoder instructions before continuing.
unset V8_FROM_SOURCE
export RUSTY_V8_ARCHIVE=/absolute/path/to/matching/librusty_v8.a
export CARGO_TARGET_DIR="$work/target"
cd "$work/experiment/project"
CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 cargo build --release -p obscura-cli --bins --features render
cmp "$RUSTY_V8_ARCHIVE" "$CARGO_TARGET_DIR/release/build/gn_out/obj/librusty_v8.a"
```

The CLI must link the native retirement bridge. Reusing an upstream prebuilt archive will not work with this experiment. Tests require separate nextest processes.

### Optional global handle ownership

Pass `--owned-liveness` to `prepare.py` to stage [reference-counted liveness markers](owned-liveness.patch) in a private copy of the pinned `v8` crate. The script checks the cached crate, the patched bindings, both Cargo files and the lifetime test. Keep the matching native archive and unset `V8_FROM_SOURCE` before building.

A marker lets a late global handle observe that its isolate has been disposed. Upstream keeps the marker allocated permanently. This variant releases it when both the isolate and the last global handle are gone. Transferring a handle to raw storage must release its reference without resetting the slot. Reconstruct the handle exactly once on its original live isolate.

From the staged project, run `cargo nextest run --release --locked -p obscura-js --features render --test owned_marker` and repeat with a memory checker. The test exercises 64 raw transfers and drops handles after disposal, including while another isolate is active. Check CPU time as well, since cloning and dropping a global now update a reference count.

## Run

The local measurement used Linux x86-64, tcmalloc_minimal 2.17.2 and the flags below. The pair count is a limit on how many connections get a second preparation thread. It is independent of crawler concurrency.

```sh
export OBSCURA_PARALLEL_RUNTIME=1 OBSCURA_EARLY_PREPARE=1
export OBSCURA_ISOLATE_STARTUP_CONCURRENCY=8
export OBSCURA_REALM_LIMIT=8 OBSCURA_PAIRED_REALMS=3
export LD_PRELOAD=/absolute/path/to/libtcmalloc_minimal.so
"$CARGO_TARGET_DIR/release/obscura" '--v8-flags=--no-optimize-for-size --min-semi-space-size=4 --no-short-builtin-calls --invocation-count-for-feedback-allocation=64 --no-memory-reducer' serve
```

Use a wrapper which forwards the caller's arguments in place of `serve` as the candidate for the checks below. Supply a separate baseline executable using the original fresh-isolate runtime. The local tests use Node and the ws module (tested with 8.23.4). Install it in a separate copy of the kit with `npm install --no-save --prefix "$kit" ws@8.23.4`. The probes set their own tracing and scheduling variables. Run them separately from timing.

```sh
node "$kit/tests/isolation.mjs" --probe --require-all "$candidate" "$baseline" > probe.json
node "$kit/tests/isolation.mjs" "$candidate" "$baseline" > isolation.json
node "$kit/tests/verify.mjs" isolation.json --guarded
node "$kit/tests/smoke.mjs" "$candidate" "$baseline" > smoke.json
node "$kit/tests/paired.mjs" "$candidate" "$baseline" > paired.json
node "$kit/tests/verify-paired.mjs" paired.json
node "$kit/tests/paired.mjs" --check-rollback "$candidate" "$baseline" > rollback.json
node "$kit/tests/verify-paired.mjs" rollback.json --check-rollback
node "$kit/tests/frames.mjs" "$candidate" "$baseline" > frames.json
```

Use the unmodified deno_core and the standard release for ordinary browsing. Turning off the realm-limit variable disables replacement in the experiment, but leaves the custom V8 and Deno code linked.

## Lifetime assumptions

This is a pinned embedder experiment. Never reuse a context or carry a page object across owners. Rust state, callback tables and queue allocations for old realms must remain valid until isolate disposal. Commit must be irrevocable before consuming a parked document. Old-page work must never run against the next document. The retirement vetoes reject observed work, including outstanding delayed platform tasks, module operations, timers, frame work, Wasm, shared memory and debugger activity. These checks cannot prove that every possible callback is unreachable. A low heap limit or a large document also sends the page to the fresh-isolate path. The memory checks are heuristics, not process-wide limits.

Re-audit callback routing, queue liveness, pinned pointer layouts, heap limits and shutdown ordering after any engine or runtime upgrade. Run sanitizer and adversarial lifecycle testing before considering use beyond controlled fixtures. The newly created source tree is independent of later checkout edits. To test other changes, apply them in that tree explicitly.

## Check microtask queue ownership

Run the following in the staged project on Linux x86-64 with Valgrind installed. The test creates 64 explicit queues, checks each queue and removes them in a different order. The old binding passed the Rust assertions while leaking the queue allocations. Check the Memcheck log for allocations from `MicrotaskQueue::New`. The unmodified Rust bindings also retain a separate liveness marker per isolate.

```sh
cp "$kit/tests/microtask_queue.rs" crates/obscura-js/tests/
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="valgrind --tool=memcheck --smc-check=all-non-file --leak-check=full --log-file=$work/queue-%p.log" \
  cargo nextest run --release --locked -p obscura-js --features render --test microtask_queue
grep -E 'MicrotaskQueue::New|definitely lost:|indirectly lost:|ERROR SUMMARY' "$work"/queue-*.log
```
