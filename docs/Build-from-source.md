## Requirements

- Current stable Rust ([rustup.rs](https://rustup.rs))
- C compiler (gcc or clang)
- ~5 GB free disk space

On supported targets, the `v8` crate downloads a prebuilt static library from
[rusty_v8 releases](https://github.com/denoland/rusty_v8/releases) unless it
is already cached. If the download fails, look for `static lib URL` in the
build output. You can download that exact archive on another machine, copy
it to the build machine, and set `RUSTY_V8_ARCHIVE` to its local path.
To compile V8 from source, set `V8_FROM_SOURCE=1`.

Build time depends on the machine and cache state. Cargo reuses unchanged
dependencies, but a release source edit can still require substantial compilation
and linking. For the scoped incremental runtime workflow, see
[Fast edit/test loop](Testing-and-debugging.md#fast-edittest-loop).

## Build

```bash
git clone https://github.com/h4ckf0r0day/obscura.git
cd obscura
cargo build --release -p obscura-cli --bins --features render
```

Binary is at `./target/release/obscura`.

This produces the release binary with geometry, screenshots, screencasting,
and PDF export.

## Rendering and stealth

```bash
cargo build --release -p obscura-cli --bins --features render,stealth
```

This is the complete rendering build with the stealth wreq/BoringSSL transport,
a consistent browser TLS fingerprint, browser-identity protections, and tracker
blocklist. See [Configure stealth and proxies](Configure-stealth-and-proxies.md).

## WebGL 1 preview (Linux x86-64)

WebGL is not part of the standard build. Build the CLI and the sandboxed
helper separately with `native-webgl`, then supply the matching graphics
runtime from the preview archive. See [WebGL preview](WebGL-preview.md) for
the commands, environment variables, and limits.

## Without rendering

```bash
cargo build --release -p obscura-cli --bins --no-default-features
cargo build --release -p obscura-cli --bins --no-default-features --features stealth
```

The second command keeps stealth while excluding layout, screenshots,
screencasting, and PDF export.

The stealth feature builds BoringSSL and generates Rust bindings. In addition
to the default requirements, install CMake, Clang, and the libclang/LLVM
development libraries. On Ubuntu/Debian:

```bash
sudo apt-get install build-essential cmake clang libclang-dev llvm-dev
```

On macOS, install the Xcode Command Line Tools and CMake. On Windows, install
the Visual Studio C++ Build Tools, CMake, and LLVM/Clang. Ensure the directory
containing `libclang` is available through `LIBCLANG_PATH` if bindgen cannot
locate it automatically.

On macOS 26 with the standalone Command Line Tools, Apple Clang may not find
libc++ while compiling BoringSSL. Use the active SDK for that build:

```bash
SDK_PATH="$(xcrun --show-sdk-path)"
SDKROOT="$SDK_PATH" CXXFLAGS="-isystem $SDK_PATH/usr/include/c++/v1" \
  cargo build --release -p obscura-cli --bins --features render,stealth
```

## OpenSSL on older systems

If the build fails on the vendored OpenSSL with an AVX-512 assembler error (common on older VPS hosts):

```bash
OPENSSL_NO_VENDOR=1 cargo build --release -p obscura-cli --bins --features render
```

Uses the system OpenSSL instead.

## Run from the build

```bash
./target/release/obscura --version
./target/release/obscura fetch https://example.com --eval "document.title"
```

Install system-wide:

```bash
cargo install --path crates/obscura-cli --features render
```

## Tests

```bash
cargo nextest run --release --features render --no-fail-fast
```

CDP integration tests are registered in `crates/obscura-cdp/tests/integration.rs`.
Run them with:

```bash
cargo nextest run --release --features render -p obscura-cdp --test integration
```

Use `cargo nextest`, not `cargo test`: runtime tests require process isolation
to keep V8 runtime state isolated.
