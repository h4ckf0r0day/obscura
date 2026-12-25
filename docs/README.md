# Obscura documentation

Official documentation for Obscura, maintained in this repository.

Obscura is an independent headless browser engine written in Rust. It runs
JavaScript through V8 and provides a Chrome DevTools Protocol endpoint for
Puppeteer and Playwright. These docs describe the code on `main`; installed
release versions may differ.

Rendering and stealth are both first-class capabilities. Release builds
support screenshots, scroll-aware layout, activity-driven CDP screencasting,
and raster PDF export; stealth builds retain all of those surfaces while adding
the wreq/BoringSSL transport and browser-identity protections.

## Quickstart

- [Installation](Installation.md)
- [Your first fetch](Your-first-fetch.md)
- [Extract data](Extract-data.md)
- [Connect Puppeteer or Playwright](Connect-Puppeteer-or-Playwright.md)

## Guides

- [Build from source](Build-from-source.md)
- [Android and Termux](Android-Termux.md)
- [WebGL 1 preview (Linux x86-64)](WebGL-preview.md)
- [Configure stealth and proxies](Configure-stealth-and-proxies.md)
- [Markdown extraction](Markdown-extraction.md)
- [Use with Puppeteer](Use-with-Puppeteer.md)
- [Use with Playwright](Use-with-Playwright.md)
- [Use the MCP server](Use-the-MCP-server.md)
- [Watch agent sessions live](Watch-agent-sessions-live.md)
- [Use as a Rust library](Use-as-a-Rust-library.md)
- [Persist cookies and storage](Persist-cookies-and-storage.md)
- [Manage identities](Manage-identities.md)
- [Intercept and modify requests](Intercept-and-modify-requests.md)
- [Run in production at scale](Run-in-production-at-scale.md)

## Reference

- [CLI reference](CLI-reference.md)
- [CDP media reference](CDP-media.md)
- [Environment variables](Environment-variables.md)

## Contributing

- [Architecture overview](Architecture-overview.md)
- [Adding a CDP method or Web API](Adding-a-CDP-method-or-Web-API.md)
- [Testing and debugging](Testing-and-debugging.md)

## Links

- Source: https://github.com/h4ckf0r0day/obscura
- Releases: https://github.com/h4ckf0r0day/obscura/releases
- Issues: https://github.com/h4ckf0r0day/obscura/issues

License: Apache-2.0.
