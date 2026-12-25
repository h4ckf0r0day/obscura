# Android and Termux

Native aarch64 Android builds run against Android Bionic, without PRoot or
Chromium. This port is experimental and is not an upstream release target. CI
runs the Android build in `.github/workflows/ci.yml` when Android-related files
change, and `.github/workflows/release.yml` attaches the archive to tagged
releases.

## Requirements

- Android 9 / API 28 or newer on an aarch64 device.
- Termux for installation. The release is a Rust binary linked against Android
  Bionic and needs no Node.js or Chromium.
- For a native Termux build, Rust with host `aarch64-linux-android`, clang,
  lld, and the Android compiler-rt builtins archive. A stealth build also needs
  the Android NDK through `ANDROID_NDK_HOME`.

## What the port changes

- V8 150.4.0 is linked from the third-party `aidant/rusty_v8` Android archive
  `librusty_v8_simdutf_release_aarch64-linux-android.a.gz`. The build pins its
  SHA-256 and the matching Rust bindings. This is a prebuilt binary dependency
  whose provenance has not been independently audited.
- `deno_core` 0.412.0 is patched for Bionic: `uv_compat/tty.rs` reads errno
  through `__errno()` on Android instead of raising a compile error.
- An ELF TLS alignment object raises PT_TLS alignment to 0x40, which Bionic
  requires on ARM64. Android compiler-rt builtins are linked for V8's
  instruction-cache flush routine.
- Cross-builds use `android/snapshots/obscura-android-aarch64.bin.gz` when
  present and fall back to runtime bootstrap otherwise. A native Termux build
  generates the snapshot on the device, and `OBSCURA_ANDROID_SNAPSHOT` overrides
  the bundled file.
- The GitHub Actions build enables `render,stealth` with the `release-dist`
  profile. It compiles BoringSSL through the NDK toolchain, links
  `libc++_shared.so`, and bundles that runtime in the release archive.

## Build with GitHub Actions

The Android job in `ci.yml` cross-builds on Ubuntu with the Android NDK r27c
when a pull request changes `android/`, `crates/obscura-js/`,
`crates/obscura-net/`, Cargo manifests, vendored crates, or the CI and release
workflows. It installs CMake and Clang for the stealth BoringSSL build, checks
the ELF interpreter and TLS alignment, and uploads
`obscura-android-aarch64.tar.gz` with `SHA256SUMS`.

The `android` job in `release.yml` runs on `v*` tags and attaches
`obscura-android-aarch64.tar.gz` to the GitHub release. The release
`SHA256SUMS` covers that archive.

## Install on Termux

Download the workflow artifact or release archive, then install both binaries
and the bundled C++ runtime:

```sh
pkg install tar coreutils
mkdir -p "$HOME/obscura-android"
cd "$HOME/obscura-android"
# Put obscura-android-aarch64.tar.gz and SHA256SUMS here.
sha256sum -c SHA256SUMS
tar xzf obscura-android-aarch64.tar.gz
install -m 755 obscura obscura-worker "$PREFIX/bin/"
[ -f "$PREFIX/lib/libc++_shared.so" ] || install -m 644 libc++_shared.so "$PREFIX/lib/"
obscura --version
```

Keep `obscura` and `obscura-worker` in the same directory. The worker is used by
`obscura scrape`. The binary also finds `libc++_shared.so` next to itself through
its `$ORIGIN` runpath.

## Smoke test

```sh
obscura fetch 'data:text/html,<title>Termux test</title>' --eval '1+1'
obscura fetch https://example.com --eval 'document.title'
obscura fetch https://example.com --screenshot page.png
obscura scrape https://example.com https://example.org --format json
obscura --stealth --platform android fetch https://example.com \
  --eval '[innerWidth, innerHeight, navigator.maxTouchPoints, navigator.userAgent]'
```

The last command should report a 412 x 839 viewport, one touch point, and an
Android User-Agent. The repository also has `android/smoke.sh`, which checks
JavaScript evaluation, a PNG screenshot, and text extraction.

## Use

The CLI, CDP server, and MCP server are the same as on desktop:

```sh
obscura fetch https://example.com --dump markdown
obscura serve --port 9222
obscura mcp
```

Puppeteer connects to `ws://127.0.0.1:9222/devtools/browser` and Playwright
uses `chromium.connectOverCDP('http://127.0.0.1:9222')`. A local client such as
`agent-browser` can attach with `agent-browser --cdp 9222`.

A loopback or LAN target needs `--allow-private-network`, the same as on
desktop.

## Snapshot

The cross-build uses `android/snapshots/obscura-android-aarch64.bin.gz` when
present. A snapshot removes the runtime bootstrap from isolate creation and
improves page startup.

Generate a snapshot on an Android device with a runtime-bootstrap build:

```sh
obscura snapshot --output OBSCURA_SNAPSHOT.bin
gzip -c OBSCURA_SNAPSHOT.bin > android/snapshots/obscura-android-aarch64.bin.gz
```

`OBSCURA_ANDROID_SNAPSHOT=/path/to/OBSCURA_SNAPSHOT.bin` overrides the bundled
file. A native Termux build also writes a snapshot under
`target/release-dist/build/obscura-js-*/out/OBSCURA_SNAPSHOT.bin`.

The snapshot must come from the same source revision and V8 version. Regenerate
it after changing `crates/obscura-js/js/bootstrap.js` or the V8 version. Without
a snapshot, the cross-build falls back to runtime bootstrap.

## Build locally on Termux

This is optional and needs a device with enough RAM and disk. The GitHub
Actions workflow is the recommended path.

```sh
pkg install rust clang lld make cmake python curl tar
bash android/build-termux.sh
bash android/smoke.sh target/release-dist/obscura
```

## Limitations

- Stealth uses the bundled BoringSSL transport and tracker blocklist. It does
  not solve interactive challenges, CAPTCHAs, or passive TCP/IP fingerprinting.
- `OBSCURA_TIMEZONE` and identity timezone settings do not change the V8/ICU
  timezone on Android. `Date` and `Intl.DateTimeFormat` report the device zone.
- WebGL is not part of the Android build.
- Android support is aarch64 only. Android 9 to 13 have not been tested.
- The V8 archive is a third-party binary. Check its provenance before using it
  for sensitive work.
