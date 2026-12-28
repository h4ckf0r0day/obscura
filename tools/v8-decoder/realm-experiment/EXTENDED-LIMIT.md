# Measuring a longer document lifetime

This optional patch raises the document cap for the [pinned local experiment](BINDINGS.md) to 16. It retains the one-document default. Use only on controlled fixtures with the matching private V8 build. Each navigation still needs a new context, its own microtask queue and the normal retirement checks. Longer lifetimes retain more native allocations and queues until the isolate is destroyed.

After preparing the experiment with `--bindings --document-commit`, apply the patch to the generated source before building. Keep the deno_core and Obscura changes together.

```sh
patch -d "$work/experiment" -p1 -F0 < "$kit/extended-limit.patch"
```

Follow the [compact build steps](compact/README.md) with the matching snapshot. To select the limit at runtime use `OBSCURA_REALM_LIMIT=12`. On the local 997-page fixture, the 12-document setting used roughly 46 MiB more peak browser RSS with ten workers than the eight-document control. The 16-document setting also increased memory and slowed the parallel screening runs.

## Verify rotation and rollback

Use the candidate binary or a launcher that preserves the selected limit and enables the private binding and document-commit paths. Set `control` to the independent reference binary and install the existing tests' Node dependency `ws`. Each report and its verifier must agree on the tested limit. The clean probe continues through retirement and the next successful replacement. The full isolation check also tests the cases where reuse must stop.

```sh
set -eu
for limit in 8 12 16; do
  export OBSCURA_TEST_REALM_LIMIT="$limit" OBSCURA_REALM_LIMIT="$limit"
  for mode in probe full; do
    file="$work/$mode-$limit.json"
    if [ "$mode" = probe ]; then
      node "$kit/tests/isolation.mjs" --probe --require-all "$candidate" "$control" > "$file"
      node "$kit/tests/verify.mjs" "$file"
    else
      node "$kit/tests/isolation.mjs" "$candidate" "$control" > "$file"
      node "$kit/tests/verify.mjs" "$file" --guarded
    fi
  done
  node "$kit/tests/paired.mjs" "$candidate" "$control" > "$work/pair-$limit.json"
  node "$kit/tests/verify-paired.mjs" "$work/pair-$limit.json"
done
```
