# Contributing to Obscura

Thanks for your interest in Obscura. This guide covers how to build, test, and
submit changes. For the deeper, non-obvious engine details (architecture,
gotchas, robustness invariants), read [AGENTS.md](AGENTS.md) first; this file
does not repeat it.

## Code of conduct

Be respectful and constructive. We want Obscura to be a welcoming project, so
keep discussion focused on the work and assume good faith. Harassment or abuse
is not tolerated.

## Before you start

For anything beyond a minor documentation fix, **please open an issue first** (or
comment on an existing one) and say you intend to work on it. This lets us give
early feedback and avoids two people building the same thing or a PR that does
not fit the project's direction.

A few notes to keep the project maintainable:

- **Link an issue.** PRs without a linked issue or prior discussion may be
  closed, except for small doc fixes.
- **Human oversight required.** AI-assisted contributions are fine, but
  low-quality or unreviewed agent output will be closed. Understand and test
  what you submit.
- New to the codebase? Look for issues labeled `good first issue`.

## Building

Obscura supports four release configurations. Keep all four building when you
change feature gates or shared code:

| Configuration | Command |
| --- | --- |
| Rendering | `cargo build --release -p obscura-cli --bins --features render` |
| Rendering and stealth | `cargo build --release -p obscura-cli --bins --features render,stealth` |
| No rendering | `cargo build --release -p obscura-cli --bins --no-default-features` |
| No rendering, with stealth | `cargo build --release -p obscura-cli --bins --no-default-features --features stealth` |

The standard release archives and Docker image include rendering. The
`-no-render` release variants keep the smaller DOM, JavaScript, networking,
CDP, and automation runtime but intentionally omit screenshots, screencast,
and PDF output.

```bash
cargo build --release -p obscura-cli --bins --features render
# binary at ./target/release/obscura
```

- The first build compiles V8 from source: roughly 5 minutes and a few GB of
  disk. Incremental builds are seconds.
- Iterating on one crate? Scope it: `cargo build -p obscura-cli`.
- **Stealth** (`--features render,stealth`) retains rendering and adds the
  wreq/BoringSSL transport, browser-identity protections, and tracker blocklist.
  BoringSSL builds through CMake, so `cmake` must be installed. The rendering
  build uses rustls and needs neither CMake nor OpenSSL.
- If the vendored OpenSSL build hits an AVX-512 assembler error on your host,
  build with `OPENSSL_NO_VENDOR=1`.

## Testing

Run tests with **`cargo nextest`, not `cargo test`**:

```bash
cargo nextest run --release --features render -p <crate>
cargo nextest run --release --features render --no-fail-fast
```

The optional CLI `video` feature enables silent playback of direct WebM/VP9
sources in `<video>` and paints the current frame in screenshots. From the
libvpx 1.17.0 source tree, build the static decoder with a frame size limit.
For example, on Linux:

```bash
./configure --target=generic-gnu --size-limit=4096x4096 --disable-vp8 \
  --disable-vp9-encoder --disable-examples --disable-tools --disable-docs \
  --disable-unit-tests --disable-webm-io
make -j2
```

From the Obscura checkout, point `VPX_LIB_DIR` at the directory containing
`libvpx.a`:

```bash
VPX_LIB_DIR=/path/to/lib VPX_VERSION=1.17.0 VPX_STATIC=1 \
  cargo nextest run --release -p obscura-render --features video,paint --test video
VPX_LIB_DIR=/path/to/lib VPX_VERSION=1.17.0 VPX_STATIC=1 \
  cargo nextest run --release -p obscura-cli --features video --test video
```

The `audio` feature adds mono and stereo Opus decoding to direct WebM
video. The bundled libopus build requires CMake. The `audio-output`
feature adds CPAL, which requires the ALSA development files on Linux.
Set `OBSCURA_AUDIO_OUTPUT=1` to use the default output device. The
default is silent, including in builds with `audio-output`.

```bash
VPX_LIB_DIR=/path/to/lib VPX_VERSION=1.17.0 VPX_STATIC=1 \
  cargo nextest run --release -p obscura-render --features audio,paint --test video
VPX_LIB_DIR=/path/to/lib VPX_VERSION=1.17.0 VPX_STATIC=1 \
  cargo nextest run --release -p obscura-cli --features audio-output --test video
```

The experimental `media-source` feature accepts WebM VP9 and, in `audio`
builds, Opus in the same `SourceBuffer` or a separate `audio/webm` buffer.
Playback can decode segments while the source is open. Seeking replays
the retained data to reconstruct decoder state. Buffered ranges come from
appended WebM blocks and intersect across active audio and video tracks.
The seekable ranges are limited to retained media. Integration tests verify
segmented input and capture output through the normal CLI entry point.

```bash
VPX_LIB_DIR=/path/to/lib VPX_VERSION=1.17.0 VPX_STATIC=1 \
  cargo nextest run --release -p obscura-cli --features audio,media-source --test video
```

The experimental `mp4` feature enables H.264 video and mono or stereo
AAC-LC in MP4 files. With `media-source`, it also decodes fragmented MP4
with separate audio and video buffers. Buffered ranges are updated when
fragment sample data is present. The local hls.js VOD smoke test uses an
H.264/AAC fMP4 playlist. With both features, `<video src>` also accepts
finite, unencrypted fMP4 HLS playlists within the existing media buffer
limit. Master playlists select one compatible variant with in-band audio.
The native path rejects live playlists, encryption, MPEG-TS, byte ranges,
and discontinuities.

```bash
VPX_LIB_DIR=/path/to/lib VPX_VERSION=1.17.0 VPX_STATIC=1 \
  cargo nextest run --release -p obscura-cli --features mp4,media-source,audio-output --test video
```

If you changed shared DOM, JavaScript, CDP, CLI, or feature-gated code, also
run the affected tests without rendering and build the no-render variant. A
render-only request made through a no-render binary must return a clear
unsupported error rather than panic or silently produce an invalid result.

`cargo test` runs the whole test binary in one process, but the engine holds a
single V8 isolate per process, so the runtime tests fail under it. `nextest`
runs each test in its own process, which is the only supported way.

### Obstacle course

After building the render release, run the obstacle course from the Obscura
repository root. Clone the companion repository alongside Obscura once:

```bash
git clone https://github.com/h4ckf0r0day/obscura-benchmark.git ../obscura-benchmark
```

To use the same fixtures as CI, run `git -C ../obscura-benchmark checkout <ref>`
with the `ref` from the “Checkout pinned obstacle course” step in the
[CI workflow](.github/workflows/ci.yml). From the Obscura root, run:

```bash
OBSCURA_BIN="$PWD/target/release/obscura" \
  python3 ../obscura-benchmark/obstacle-course/run.py --runs 1 --warmup 0
```

The runner serves local fixtures. All 33 stages must pass.

## Rendering changes

The native renderer is shared by every capture surface:

- CLI `fetch --screenshot` (`-s`), including viewport and full-page captures.
- CDP `Page.captureScreenshot`, `Page.startScreencast`,
  `Page.stopScreencast`, and `Page.printToPDF`.
- Puppeteer and Playwright screenshot and PDF calls made through CDP.
- MCP `browser_screenshot` and `browser_pdf`.

It currently covers block, inline, flex, grid, table, float, positioned,
overflow, and transformed layout, plus text, images, SVG, canvas, backgrounds,
borders, animation, fixed and sticky elements, and screen and print output.
This is an independent engine, not Chromium, so long-tail CSS, media,
compositor behavior, and platform font rasterization can still differ. Fix the
underlying layout or paint rule instead of adding site-specific behavior.

For layout, style, paint, image, animation, viewport, scrolling, or pagination
changes:

1. Add or update a small deterministic fixture in `render-repros/` that
   isolates the behavior.
2. Build the render binary, then run `render-repros/run.sh`. This captures each
   fixture in Obscura and Chromium and runs the structural checks.
3. Run `render-repros/representative-suite/run.sh <new-output-dir>` at the top
   of the configured pages, then run it again with `bottom` as the second
   argument. The output directory must not already exist.
4. Exercise the affected public surface, not just the renderer internally. In
   particular, cover clipped and full-page screenshots, viewport size and
   device-pixel ratio, and a scrolled page when geometry is involved.
5. If lifecycle or animation scheduling changed, verify screencast frame
   delivery and acknowledgment. If print layout changed, verify PDF page size,
   margins, backgrounds, page ranges, and stream output where relevant.
6. Compare old and new revisions with identical release builds, fixtures,
   viewport, device-pixel ratio, fonts, network state, settle time, scroll
   position, and capture options. Confirm resources loaded successfully before
   interpreting image differences.

Pixel deltas are useful tripwires, but they are not a fidelity score by
themselves. Include the focused repro, before and after images, structural
metrics, and any remaining expected difference in the PR. Rendering work must
also preserve non-render automation behavior and the no-render build.

## Before you open a PR

For any code change:

1. `cargo nextest run --release --features render` passes for the crates you touched.
2. The full render-feature nextest command above passes.
3. `CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 cargo build --release -p obscura-cli --bins --features render` compiles clean.
4. The obstacle course still reports **33/33**.
5. **Performance is a hard constraint.** Obscura is roughly 12x faster and uses
   about 6x less memory than headless Chrome on framework pages. Keep native
   Rust fast paths and add a JS fallback only for real spec edge cases. If your
   change could affect performance, benchmark old and new revisions interleaved
   with identical release builds, fixtures, networks, viewport, settle policy,
   and capture path. Report a distribution and memory use; the noise floor is
   about plus or minus 10%.
6. For rendering changes, complete the rendering checks above. For shared or
   feature-gated changes, also build and test without the `render` feature.
7. For stealth changes, re-test with `--stealth`. A non-stealth binary does not
   exercise the `wreq` path.

Keep ops panic-safe: a panic in an op must degrade to a null result, never
unwind into V8's FFI frame. Do not remove the robustness guards described in
AGENTS.md (the V8 watchdog, the `tree.rs` reparenting guards, the CLI deadline).

Do not bulk-run `cargo fmt`. The tree is not rustfmt-clean, so a blanket format
produces a large unrelated diff. Match the surrounding style in the files you
edit. Comments should explain non-obvious "why", not restate the code.

## Commit messages

Keep them short and factual: what changed and why. We use a lightweight
`type(scope): summary` style, matching the existing history:

```
fix(cdp): honor text selection on Backspace and typing

Backspace trimmed the last character and typing always appended, ignoring
any selection. Both now respect a non-collapsed selection.

Fixes #316.
```

- `type` is one of `fix`, `feat`, `docs`, `test`, `perf`, `chore`. The `scope`
  is optional and lowercase (for example `cdp`, `js`, `net`, `stealth`, `cli`).
- No em dashes. Use commas, periods, or restructure the sentence.
- No AI-generated filler ("This commit improves...", "As an AI...").
- Do not add `Co-Authored-By` lines or list yourself as a co-author.

## Pull requests

- All submissions are reviewed; a maintainer merges after approval.
- Keep the diff small and readable. One logical change per PR. Split large
  contributions into several PRs.
- Reference the issue the PR closes, and say how you verified it (the test or
  repro that now passes).

## Reporting bugs

Open an issue with enough detail to reproduce:

- The obscura version or commit, plus OS and architecture.
- The build configuration: render, render and stealth, no-render, or no-render
  and stealth.
- A repro: a URL, an `--eval` snippet, or a short CDP sequence.
- What you expected and what actually happened.
- If it is a rendering or compatibility issue, whether headless Chrome behaves
  the same. Include the viewport, device-pixel ratio, scroll position, capture
  mode, screenshot clip or full-page setting, and PDF options where applicable.
  Anti-bot, CAPTCHA, and login walls block headless Chrome too from a datacenter
  IP, so those are not engine bugs.

Multi-statement `--eval` that starts with `const` returns `null` (V8 gives
`const` an empty completion value). Wrap repro snippets in an IIFE:
`(function(){ ...; return result; })()`.

**Security issues:** do not open a public issue. See [SECURITY.md](SECURITY.md)
for private reporting.

## Scope and direction

Obscura targets web scraping and AI-agent automation, and is heading toward a
hosted cloud scraping service. The priorities are real-world render success and
robustness (no crashes or hangs). Conformance and new Web APIs are welcome when
they do not regress performance or stability.

The stealth features are privacy-first anti-fingerprinting: they present a
normal, consistent browser identity so ordinary automation is not singled out.
Contributions that add detection-evasion for abusive purposes are out of scope.

## License

By contributing, you agree that your contributions are licensed under the
[Apache License 2.0](LICENSE), the same license as the project.
