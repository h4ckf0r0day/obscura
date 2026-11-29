# Android Native Engine Integration (ARM64)

This document is the implementation contract for moving the Obscura Rust API into the Android app. It is not a claim that JNI or V8 is already built.

## Current state

- Android Gradle scaffold exists under `android/`.
- Kotlin `EngineBridge` is currently an unavailable-engine placeholder.
- Rust API facade is `obscura` (feature `api`), exposing `Browser` and `Page`.
- The JS engine uses `deno_core` / V8. Android cross-build needs a target-compatible V8 startup snapshot.
- Cross builds must fail closed if a cross-mksnapshot tool is missing; host snapshots are not acceptable.

## JNI design

The Android-facing native library should be a `cdylib` named `obscura_android`, compiled for `aarch64-linux-android`. Kotlin loads it with `System.loadLibrary("obscura_android")`.

Use a JNI-owned session registry. Kotlin receives an opaque numeric session ID only. Native calls must validate the ID before use and remove it on close. Do not expose Rust pointers to Kotlin.

Proposed Kotlin/native operations:
- `nativeCreate(storagePath: String): Long` — create browser session; return 0 on failure, report structured error separately.
- `nativeNavigate(sessionId: Long, url: String): String` — navigate on a dedicated native runtime thread and return final URL or error.
- `nativeEvaluate(sessionId: Long, expression: String): String` — evaluate JavaScript and return JSON-encoded result.
- `nativeGetContent(sessionId: Long): String` — current page HTML.
- `nativeStop(sessionId: Long)` — cancel active navigation/task where supported.
- `nativeClose(sessionId: Long)` — remove session and release resources, idempotently.
- `nativeLastError(sessionId: Long): String` — structured diagnostic.

## Threading and lifecycle

- Never run blocking navigation or JS evaluation on Android's main/UI thread.
- Each session owns a Tokio runtime (or a shared runtime with per-session isolation) and serializes operations to its page.
- Kotlin Activity lifecycle must not implicitly destroy a session on rotation; session ownership should be in a service or retained state object.
- Native callbacks must not call UI APIs directly. Dispatch results back to the main thread.
- Close and stop must be safe to call repeatedly.
- Keep error handling across JNI boundaries; no Rust panic may cross JNI.

## Build and snapshot prerequisites

1. Install Android NDK and Rust Android target.
2. Provide `cargo-ndk` executable.
3. Build or provide V8 GN cross-mksnapshot compatible with the V8 revision pulled by deno_core 0.412 and target Android ARM64.
4. Pass the host-runnable, Android ARM64-targeting V8 `mksnapshot` executable using `OBSCURA_CROSS_MKSNAPSHOT=/absolute/path/to/mksnapshot`. The build script prefers this explicit path and validates it exists. The helper script `scripts/android/build-engine.sh` supports this variable.
5. Run `scripts/android/build-engine.sh`; it validates that `ANDROID_NDK_HOME` is a directory and `CARGO_NDK` is executable before invoking Rust cross-build steps. The helper also requires `rustup` and `cargo` on `PATH`.
6. Verify the produced ELF architecture and dependencies.
7. Package `libobscura_android.so` into `android/app/src/main/jniLibs/arm64-v8a/`.
8. Build APK, install on Android 16 ARM64, then run navigation, JS, stop, close, lifecycle, and resource-cleanup smoke tests.

## Acceptance tests before calling the port functional

- APK installs and opens on a real ARM64 Android device.
- Native library loads successfully.
- Navigate to a simple HTTPS page and report the URL.
- Execute JS and return JSON results.
- Read document HTML.
- Stop navigation without freezing the UI.
- Repeated create/close cycles do not leak sessions or crash.
- Activity recreation preserves or safely reconnects to the session.
- Android logcat contains no fatal JNI/V8 errors.


## Alternative Android V8 route discovered (experimental)

A separate public experimental port, `bd-loser/obscura-termux`, documents an Android ARM64/Bionic build for upstream Obscura v0.2.6. Its approach is materially different from the current generic cross-mksnapshot prerequisite:

- Uses a pinned upstream revision and a third-party prebuilt Android ARM64 `rusty_v8` archive (version 150.4.0), with SHA-256 checks.
- Patches `deno_core` for Android Bionic `errno` compatibility and the snapshot build path.
- Applies a 64-byte ELF TLS alignment assembly shim. The report says 8-byte TLS alignment failed on a tested Android 14 device; the aligned diagnostic executable passed V8 and snapshot probes on that device.
- The report explicitly says full Obscura feature/device validation is not complete and the V8 archive provenance is not independently audited.

Reference repository: https://github.com/bd-loser/obscura-termux

This route may be a better starting point than building V8 from source, but it is not yet adopted into this project. Before adoption, verify upstream revision and locked V8 compatibility against this checkout, inspect the third-party binary provenance and patches, run CI build plus ELF checks, and only then integrate the produced library into the Android app. The external project's successful diagnostic probes are not evidence that this checkout's full engine or APK works.
