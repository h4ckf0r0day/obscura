# Android V8 snapshot

`obscura-android-aarch64.bin.gz` is the V8 startup snapshot used by the
Android cross-build. Regenerate it after changing
`crates/obscura-js/js/bootstrap.js` or the V8 version.

1. Build a runtime-bootstrap Android binary without this snapshot file.
2. On the Android device, run:

   ```sh
   obscura snapshot --output OBSCURA_SNAPSHOT.bin
   ```

3. Replace the bundled snapshot:

   ```sh
   gzip -c OBSCURA_SNAPSHOT.bin > android/snapshots/obscura-android-aarch64.bin.gz
   ```
