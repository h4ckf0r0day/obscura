---
name: obscura
description: Operate and validate Obscura for JavaScript page loading, stealth browsing, anti-fingerprinting, tracker blocking, screenshots and visual comparison, CDP automation with Puppeteer or Playwright, screencasting, PDF export, MCP browser interaction, and web extraction.
---

# Obscura Plugin

Use Obscura as a lightweight, stealth-capable Rust headless browser for
automation. It embeds V8, owns the DOM and rendering pipeline, and exposes
Chrome DevTools Protocol workflows without launching Chromium. Treat rendering
and stealth as first-class, complementary capabilities.

## Build variants

Official release archives and Docker images include rendering. For a source
checkout, build release mode with the render feature:

```bash
CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 cargo build --release -p obscura-cli --bins --features render
```

Build rendering and stealth together for the wreq/BoringSSL transport,
browser-identity protections, and tracker blocking:

```bash
CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 cargo build --release -p obscura-cli --bins --features render,stealth
```

Use `./target/release/obscura` in the commands below when working from source.

## Fetch, evaluate, and capture

```bash
obscura fetch https://example.com --dump text
obscura fetch https://example.com --eval "document.title"
obscura fetch https://example.com --screenshot page.png
obscura fetch https://example.com \
  --eval "window.scrollTo(0, document.documentElement.scrollHeight)" \
  --screenshot bottom.png
```

Use `--dump original` for a binary or raw HTTP response that should bypass DOM
and JavaScript processing. Use `scrape` for many URLs when the requested output
does not require one screenshot per URL.

A local `http://127.0.0.1:N` needs the global `--allow-private-network`, which
unblocks loopback, RFC1918 and link-local; without it the fetch fails with
`Access to private/internal IP address 127.0.0.1 is not allowed`.

## Drive CDP

Start the server:

```bash
obscura serve --port 9222
```

Connect Puppeteer with `puppeteer-core` or Playwright with
`chromium.connectOverCDP`. Standard `page.screenshot()` supports viewport and
full-page capture; `page.pdf()` produces raster-backed print output.

## Drive MCP

Run `obscura mcp` for stdio or `obscura mcp --http --port 3000` for HTTP.
Navigate first, then inspect or interact with the current page.

Render-enabled MCP builds expose `browser_screenshot` as an MCP PNG image and
`browser_pdf` as an embedded PDF resource.

## Stealth

Build with `--features render,stealth`, then enable stealth at runtime with the
global `--stealth` flag:

```bash
obscura --stealth fetch https://example.com --dump text
obscura serve --stealth --port 9222
```

Stealth adds browser-identity protections (fingerprint randomization,
`navigator.webdriver` masking, native-function masking) and tracker blocking.
