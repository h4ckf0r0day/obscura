# Obscura Plugin

Obscura is a lightweight, stealth-capable Rust headless browser for automation.
It embeds V8, owns the DOM and rendering pipeline, and exposes Chrome DevTools
Protocol workflows without launching Chromium.

## What this plugin provides

This plugin wraps [Obscura](https://github.com/h4ckf0r0day/obscura) so its
headless-browser capabilities can be used from Claude Code sessions. It covers:

- **Fetch / extract** — `obscura fetch <url> --dump text|html|links|markdown|assets`
- **Evaluate JS** — `obscura fetch <url> --eval "document.title"`
- **Screenshot / PDF** — `obscura fetch <url> --screenshot page.png`
- **CDP server** — `obscura serve --port 9222` (Puppeteer / Playwright over CDP)
- **MCP server** — `obscura mcp` (stdio) or `obscura mcp --http --port 8080`
- **Stealth mode** — `--stealth` for anti-fingerprinting + tracker blocking
- **Parallel scrape** — `obscura scrape url1 url2 ... --concurrency 25`

## Build (required before first use)

Obscura compiles V8 from source, so the first build takes several minutes:

```bash
# Rendering build (recommended)
cargo build --release -p obscura-cli --bins --features render

# Rendering + stealth (for bot-protected / CDP-driven job boards)
cargo build --release -p obscura-cli --bins --features render,stealth
```

Then use `./target/release/obscura` from the Obscura checkout.

## Usage examples

```bash
# Extract readable text from a job board page
./target/release/obscura fetch https://example.com --dump text

# Evaluate a JS expression on the page
./target/release/obscura fetch https://example.com --eval "document.title"

# Capture a full-page screenshot
./target/release/obscura fetch https://example.com --screenshot page.png

# Start a CDP server for Puppeteer/Playwright
./target/release/obscura serve --port 9222 --stealth

# Scrape multiple pages in parallel
./target/release/obscura scrape url1 url2 --concurrency 25 --format json
```

## Stealth

Build with `--features render,stealth`, then pass `--stealth` at runtime.
This randomizes fingerprints, masks `navigator.webdriver`, and blocks tracker
domains — useful for job boards behind bot protection.

```bash
./target/release/obscura --stealth fetch https://example.com --dump text
```

## Notes

- The obscura binary is **not bundled** in this plugin. Build it from the
  Obscura source checkout (`/Users/mshaneeb/obscura`) and point the plugin at
  `./target/release/obscura`.
- Local `http://127.0.0.1:N` fetches need `--allow-private-network`.
- Render builds use rustls; stealth builds additionally need cmake/clang for
  the wreq/BoringSSL transport.
