# WebGL preview (Linux x86-64)

The `obscura-x86_64-linux-webgl-preview.tar.gz` archive contains an opt-in
WebGL 1 subset. Standard archives do not include it. A WebGL canvas starts a
sandboxed software graphics helper when its context is created; pages that do
not request WebGL start no helper.

## Run the archive

Download the preview archive from a [release](https://github.com/h4ckf0r0day/obscura/releases)
that includes it and extract it.
Install `bubblewrap` and enable unprivileged user namespaces. From the
extracted directory:

```bash
OBSCURA_WEBGL_ENABLE=1 \
OBSCURA_WEBGL_HELPER="$PWD/obscura-webgl-helper" \
OBSCURA_WEBGL_RUNTIME_DIR="$PWD/runtime" \
./obscura fetch 'data:text/html,<canvas></canvas>' \
  --eval "document.querySelector('canvas').getContext('webgl') !== null"
```

The last output line is `true` when the context starts. Set these variables
before launching `serve`, `scrape`, or `mcp` too; CDP clients connect as usual.
The archive's CLI also supports `--stealth`, independently of WebGL.

If the probe returns `false`, check that `bwrap` is on `PATH`, unprivileged
user namespaces are allowed, and both paths above point to the extracted
helper and runtime. A missing helper, sandbox failure, or graphics startup
failure makes `getContext('webgl')` return `null`.

## Build from source

On Linux x86-64, build both executables:

```bash
cargo build --release -p obscura-cli --bins --features render,native-webgl
cargo build --release -p obscura-webgl --bin obscura-webgl-helper
```

Use the `runtime/` directory from the matching preview archive and point
`OBSCURA_WEBGL_HELPER` at `target/release/obscura-webgl-helper`. The source
build does not download the graphics libraries. Add `stealth` to the CLI
feature list only if you need its transport.

The source build also includes an experimental WebGL 2 subset. Build the
browser and helper from the same checkout. The helper must be able to create
an OpenGL ES 3 context for `getContext('webgl2')` to succeed. With the three
variables above exported, use a fresh canvas to check support.

```bash
target/release/obscura fetch 'data:text/html,<canvas></canvas>' \
  --eval "document.querySelector('canvas').getContext('webgl2') !== null"
```

The source build supports GLSL ES 3.00 shaders, instanced array and indexed
draws, vertex array objects, attribute divisors and unsigned 32-bit
indices. It supports uniform subranges, unsigned uniforms, rectangular
matrices, uniform block reflection, base and range bindings for uniform
buffers, buffer copies, readback, integer vertex attributes and transform
feedback with indexed base bindings. Framebuffer copies support level-zero
RGBA 2D textures.
Base-level cube face uploads accept RGBA8 and packed RGBA4 or RGB5_A1
inputs. Packed inputs expand to RGBA8 storage.

## Optional Linux hardware rendering

For a source build, keep the three runtime variables above and set
`OBSCURA_WEBGL_BACKEND` before launching the browser.

| Value | Context creation |
|---|---|
| `software` (default) | Uses the bundled SwiftShader runtime. No GPU device is mounted. |
| `auto` | Tries Mesa RADV on the first AMD render node, then retries with a fresh software helper if startup fails within the deadline. |
| `radv` | Requires a hardware context. Returns null if the hardware path fails. |

This experimental path requires the amdgpu kernel driver, permission to open
its DRM render node, and the system Mesa Radeon Vulkan driver. The helper
reads `radeon_icd.x86_64.json` or `radeon_icd.json` from
`/usr/share/vulkan/icd.d`. The driver and its dependencies must be available
in the standard system library paths visible to the helper. Nonstandard
installations such as Nix need a compatible filesystem layout. Only the
selected render node and the PCI identification files needed for discovery
are added to the sandbox. Hardware mode exposes the kernel graphics driver
to the isolated helper. Use a maintained kernel and Mesa installation.

To require hardware and read back a pixel, run this check with the source
build and matching runtime.

```bash
OBSCURA_WEBGL_BACKEND=radv target/release/obscura fetch \
  'data:text/html,<canvas width=4 height=4></canvas>' --eval '(() => {
    const gl = document.querySelector("canvas").getContext("webgl2",
      {failIfMajorPerformanceCaveat: true});
    if (!gl) return "no hardware context";
    gl.clearColor(1, 0, 0, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    const pixel = new Uint8Array(4);
    gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
    return [Array.from(pixel), gl.getError()];
  })()'
```

A successful result is `[[255,0,0,255],0]`. A context never changes devices
after creation. The standalone helper probe still checks the bundled software
runtime. Canvas 2D remains CPU rendered.

## Source build limits

Focused tests cover shader compilation, buffers, 2D textures, drawing,
readback, canvas presentation, and resizing. Missing features include 3D
textures, transform feedback range bindings, cube mipmaps
and framebuffer attachments to cube faces, video textures, WebGL on
`OffscreenCanvas`, and recovery after a helper crash.

To test recovery with `WEBGL_lose_context`, call `preventDefault()` on
`webglcontextlost` and request restoration with the extension. Wait for
`webglcontextrestored` before rebuilding resources. Restoration starts a
fresh helper and invalidates the previous session's resources.

The source build limits buffer data to 128 KiB per buffer and 8 MiB per
context. A uniform query accepts at most 4,096 entries. Reflection of
active indices supports up to 1,024 members per uniform block.

Use `deleteTexture` and `deleteFramebuffer` to release resources promptly.
The browser also reclaims collected wrappers on later allocations. A binding
or a live framebuffer attachment can keep texture storage in use.
The preview retains at most four contexts per
document, including contexts on detached canvases. Each helper has a
cumulative five-second CPU budget and bounded resources. Exceeding the
helper's CPU budget can still cause context loss.

The archive bundles ANGLE/SwiftShader libraries from Playwright 1.59.1's
Chromium headless shell 147.0.7727.15. Release packaging verifies their
SHA-256 hashes; `LICENSE.headless_shell` contains the license notices.
