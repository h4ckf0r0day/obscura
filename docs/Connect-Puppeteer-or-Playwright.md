Examples use Node.js ES modules. Save scripts with a `.mjs` extension.

Obscura speaks the Chrome DevTools Protocol over WebSocket. Puppeteer and
Playwright can connect to its CDP endpoint for the supported workflows below.

## Start the server

```bash
obscura serve --port 9222
```

```
obscura listening on ws://127.0.0.1:9222
```

For pages that need WebGL 1, start `serve` with the separate Linux preview
archive and its environment variables. The client connection code below is
unchanged. See [WebGL preview](WebGL-preview.md) for setup and limits.

## Puppeteer

```bash
npm install puppeteer-core
```

```js
import puppeteer from 'puppeteer-core';

const browser = await puppeteer.connect({
  browserWSEndpoint: 'ws://127.0.0.1:9222',
});

const page = await browser.newPage();
await page.goto('https://example.com');
console.log(await page.title()); // "Example Domain"

await browser.disconnect();
```

Use `puppeteer-core`, not `puppeteer`. The `puppeteer` package bundles a Chrome download.

## Playwright

```bash
npm install playwright
```

```js
import { chromium } from 'playwright';

const browser = await chromium.connectOverCDP('ws://127.0.0.1:9222');
const context = browser.contexts()[0] || await browser.newContext();
const page = await context.newPage();

await page.goto('https://example.com');
console.log(await page.title());

await browser.close();
```

Use `connectOverCDP`, not `connect`. Playwright's `connect` speaks Playwright's own protocol, which obscura does not implement.

## Authentication

A non-loopback server bind requires `OBSCURA_CDP_TOKEN` of at least 32 bytes.
Pass the same token in the client connection headers:

```js
// Puppeteer
const browser = await puppeteer.connect({
  browserWSEndpoint: 'ws://127.0.0.1:9222',
  headers: { Authorization: `Bearer ${process.env.OBSCURA_CDP_TOKEN}` },
});
```

```js
// Playwright
const browser = await chromium.connectOverCDP(
  'ws://127.0.0.1:9222',
  { headers: { Authorization: `Bearer ${process.env.OBSCURA_CDP_TOKEN}` } },
);
```

## `waitUntil`

Puppeteer and Playwright default to `load`. Set it explicitly when needed:

```js
await page.goto('https://example.com', { waitUntil: 'load' });
```

| Value              | Returns when                            |
| ------------------ | --------------------------------------- |
| `domcontentloaded` | HTML parsed and blocking scripts ran; images may still load |
| `load`             | All subresources finished (default)     |
| `networkidle2`     | ≤2 network connections active for 500ms |
| `networkidle0`     | 0 network connections active for 500ms  |

The table uses Puppeteer names. Playwright uses `networkidle` for zero active
connections and also accepts `commit`. Raw CDP `Page.navigate` uses Obscura's
`domcontentloaded` default when its `waitUntil` parameter is omitted; client
libraries wait for lifecycle events according to their own options.

## Supported

- `page.goto`, `page.reload`, `page.goBack`, `page.goForward`
- `page.evaluate`, `page.evaluateHandle`
- `page.click`, `page.type`, `page.fill`, `page.focus`
- `page.waitForSelector`, `page.waitForFunction`, `page.waitForNavigation`
- `page.cookies`, `page.setCookie`, `context.cookies`
- `page.setRequestInterception`, block / modify
- `page.exposeFunction`
- `page.content`, `page.title`, `page.url`
- `page.screenshot` for viewport, clipped, and full-page capture
- `page.pdf` for raster-backed print output
- raw CDP `Page.startScreencast` with frame acknowledgements (`page.createCDPSession()`
  in Puppeteer; `context.newCDPSession(page)` in Playwright)

DOM-agent frameworks such as browser-use also connect: obscura implements `DOMSnapshot.captureSnapshot` and `Target.targetInfoChanged` for perception, and `DOM.focus` so a focused field receives `Input.dispatchKeyEvent` keystrokes.

`Runtime.evaluate` runs scripts in the execution context's global scope, without
calling the page's `eval`. Global lexical bindings survive subsequent evaluations
in that context; navigation creates a fresh context.

## Can I use Chrome extensions?

Obscura supports CDP automation but cannot load unpacked Chrome extensions
or install them from the Chrome Web Store. Connecting with Puppeteer or
Playwright does not start Chromium.

For common tasks, use the automation client directly.

- To read or change the DOM, run your own script with `page.evaluate()`.
- To block specific requests, use [request interception](Intercept-and-modify-requests.md).
- To keep site data across runs, [persist cookies and local storage](Persist-cookies-and-storage.md).

For example, you can use `page.evaluate()` to count words in an article and
insert a reading-time badge. To run a Chrome extension that does the same
thing, Obscura would need to read its manifest, match page URLs, enforce
permissions, and run its content script at the specified time, usually in
an isolated JavaScript environment.

Obscura also lacks extension service workers and APIs such as
`chrome.storage` and `chrome.declarativeNetRequest`.
See [#863](https://github.com/h4ckf0r0day/obscura/issues/863)
for the feature request.

## Capture example

```js
await page.setViewport({ width: 1440, height: 1000 });
await page.screenshot({ path: 'viewport.png' });
await page.screenshot({ path: 'full-page.png', fullPage: true });
await page.pdf({ path: 'page.pdf', format: 'A4', printBackground: true });
```

Rendering is included in official binaries and requires `--features render`
for source builds. The client-specific guides cover scrolling, raw CDP
screencasting, and current output limits.

## Raw CDP node queries

Playwright's `Frame.frameElement()` uses `DOM.getFrameOwner` to find the
element hosting a live child frame. `DOM.resolveNode` resolves the returned
backend node ID in the owner's document, including for nested frames.
`DOM.getFrameOwner` includes a frontend `nodeId` only if the session can
publish the owner through its requested top-level light DOM.

With rendering enabled, `Input.dispatchMouseEvent` takes top-level viewport
coordinates and routes trusted mouse and wheel events into the hit frame,
including nested cross-origin frames. Event coordinates are local to the
receiving frame. This does not change `document.elementFromPoint()` or give
page scripts access to cross-origin documents.

`DOM.getAttributes`, `DOM.requestNode`, `DOM.requestChildNodes`, and
`DOM.getNodeForLocation` support the top-level light DOM. Request the document
with `DOM.getDocument` before publishing frontend node IDs. Ancestors and
requested children arrive through session-scoped `DOM.setChildNodes` events;
navigation clears the node cache and emits `DOM.documentUpdated`.

Live mutation events are not implemented yet. Request the document again to
publish newly inserted children of an already-published parent. `requestChildNodes` accepts
`pierce: true` on plain light-DOM subtrees, but rejects requests that would
require frame or shadow-tree traversal. Detached-node publication and
`ignorePointerEventsNone: true` hit testing are not supported. The remaining work is tracked in
[#1291](https://github.com/h4ckf0r0day/obscura/issues/1291).

## Element visibility queries

Render builds implement `element.checkVisibility()` using the rendered flat tree.
Disconnected elements, `display: none` subtrees, `display: contents` elements,
closed-details content, and unassigned light-DOM children have no visible box.
Zero-sized boxes are not automatically rejected. Queries use the element's owning
document, including iframe documents.

The `opacityProperty` / `checkOpacity` and `visibilityProperty` /
`checkVisibilityCSS` options enable the corresponding CSS checks. Without
rendering, only inline styles are checked. CSS `content-visibility: hidden` and
`content-visibility: auto` skipping are not implemented, including the
`contentVisibilityAuto` option.
Listbox option/optgroup boxes are also not rendered, so their visibility queries
currently return `false` even when Chromium returns `true`.

Native table rows and sections can be revealed with explicit `display: table-row`,
`table-row-group`, `table-header-group`, and `table-footer-group` declarations.
CSS-created tables with explicit rows/groups share column tracks and expose row
and group geometry. Full anonymous-table fixup for mixed content is not implemented;
unsupported CSS table structures retain ordinary box layout rather than dropping
their non-table children.

## Response bodies

`Network.getResponseBody` decodes recognized text MIME types using their charset
and byte order mark. Binary, untyped, or undecodable bodies use Base64.
`Fetch.takeResponseBodyAsStream` transfers the original response bytes, including
legacy text encodings.

For Rust callers, `Page::get_response_body` keeps raw bytes;
`Page::get_response_body_for_cdp` returns the decoded CDP presentation.

## Current limits

- Pages on one CDP connection serialize JavaScript work. Separate connections
  execute on separate threads.
- PDF output is raster-backed; text is not selectable and tagged PDF,
  headers/footers, outlines, and full CSS paged media are not implemented.
- Service workers, native media playback, some Web APIs, and long-tail CSS or
  compositor effects are still incomplete relative to Chromium.
