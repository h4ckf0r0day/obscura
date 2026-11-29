# Experimental WebGL preview

This Linux x86-64 archive contains an opt-in WebGL 1 subset backed by a separate software graphics process. Ordinary pages do not start that process. The standard release archives do not enable WebGL.

Install `bubblewrap` and ensure unprivileged user namespaces are available. After extracting the archive, run Obscura from its directory with:

```bash
OBSCURA_WEBGL_ENABLE=1 \
OBSCURA_WEBGL_HELPER="$PWD/obscura-webgl-helper" \
OBSCURA_WEBGL_RUNTIME_DIR="$PWD/runtime" \
./obscura fetch 'data:text/html,<canvas></canvas>' \
  --eval "document.querySelector('canvas').getContext('webgl') !== null"
```

The final output line should be `true`. The same environment variables apply to `serve`, `scrape`, and `mcp`. Add `--stealth` only when you want the stealth transport.

This is not complete WebGL 1 conformance. WebGL 2, cube-map textures, and WebGL on `OffscreenCanvas` are unavailable; some core WebGL 1 methods and texture sources are missing, and context restoration is not implemented. At most four contexts can be created per document, even if their canvases are removed, because detached contexts are retained until the document is discarded. Each helper has a cumulative five-second CPU limit plus bounded resource budgets. Unsupported capabilities are not advertised as working. The helper is isolated with bubblewrap; if sandbox setup or graphics initialization fails, `getContext('webgl')` returns `null`.

The bundled ANGLE/SwiftShader libraries come from Playwright 1.59.1's Chromium headless shell 147.0.7727.15. Release packaging checks their SHA-256 hashes. `LICENSE.headless_shell` contains the license notices.
