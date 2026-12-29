# Obscura Android Port — Engineering Plan

## Goal
Ship a real Android ARM64 APK that embeds Obscura's Rust/V8 engine. A WebView-only shell is not considered a port.

## Repository audit (2026-11-29)
- Workspace is a Rust workspace with 10 members: DOM, SSRF, networking, browser, CDP, JS/V8, MCP, render, CLI, and API facade.
- The JS crate embeds `deno_core 0.412`; its `build.rs` creates a V8 startup snapshot. For cross-compilation it searches for a target `cross-mksnapshot`, and the current script hardcodes snapshot flags `target_arch=arm64` and `target_os=android`.
- CLI and worker are separate binaries; they are not the right Android entry point.
- No Android/JNI module or Android-specific source exists in the inspected tree.
- Android port must avoid compiling CLI/MCP and expose a stable engine API to a JNI bridge.

## Work stages

### A — Build/ABI investigation
1. Identify the exact V8/deno_core native build pipeline and Android NDK/Clang/GN prerequisites.
2. Pin compatible Rust, NDK, SDK, and build tooling versions.
3. Validate a minimal Android ARM64 Rust build of the JS runtime and its snapshot; fail the build if a host snapshot is accidentally used.
4. Audit dependencies for Android availability, system libraries, TLS, filesystem paths, threading, and unsupported APIs.

### B — Engine extraction and Android bridge
1. Create an Android-focused engine library that reuses the browser/runtime crates without CLI or MCP.
2. Define JNI lifecycle operations: create session, navigate, evaluate script, retrieve text/HTML, stop, dispose.
3. Use safe handle ownership, serialized runtime access, structured errors, and Android logging.
4. Implement persistent profile/cache/cookies with Android app-private storage; no broad storage permissions.

### C — Android application
1. Native Kotlin app shell with URL entry, navigation controls, loading/progress, tabs/session list, output/log view, and settings.
2. Keep the app UI independent of engine JNI so UI tests can run before native integration.
3. Add ARM64-only packaging initially; expand ABI support only after native dependencies are verified.

### D — CI and validation
1. Add a GitHub Actions Android build workflow with pinned SDK/NDK and caching.
2. Build debug and release variants; publish APK as workflow artifact.
3. Unit tests for JNI contract and session lifecycle; integration tests for navigation, JS, DOM extraction, cookies, and cleanup.
4. Device validation on Android 16/ARM64: install, launch, navigate, JS evaluation, back/stop, repeat sessions, memory and crash checks.

## Explicit release gate
Do not call this a complete Android port or provide a final APK until the real Obscura engine is linked, APK builds reproducibly, installs, launches, and passes the core smoke tests on an Android ARM64 device. A WebView fallback must be clearly labeled and must not be substituted for the engine.

## Current status
This is an initial audit/plan only. No Android engine has been compiled, no APK has been built, and no device test has passed yet.
