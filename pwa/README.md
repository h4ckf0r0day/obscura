# Obscura Remote Browser PWA

This PWA is an installable Android/desktop control surface for an Obscura
`serve` CDP server. It does not run the native Obscura engine inside the
browser.

## Server setup

Start Obscura on a desktop or remote server:

```bash
OBSCURA_CDP_ALLOWED_ORIGINS=https://h4ckf0r0day.github.io \
  ./target/release/obscura serve --host 0.0.0.0 --port 9222
```

For a remote server, put a TLS reverse proxy in front of port 9222 and use a
`wss://` URL in the PWA. The reverse proxy must preserve the WebSocket Upgrade
headers and the browser `Origin` header. Obscura also requires the GitHub Pages
origin in `OBSCURA_CDP_ALLOWED_ORIGINS`.

The PWA connects to `/devtools/browser`, creates a target, attaches with
flattened sessions, starts `Page.startScreencast`, and displays the JPEG frames.
Mouse/touch clicks and desktop keyboard input are forwarded with CDP `Input`
commands.

## GitHub Pages

The `pages.yml` workflow publishes the `pwa/` directory. In repository Settings
under Pages, select GitHub Actions as the source. The PWA URL is:

`https://h4ckf0r0day.github.io/obscura/`
