Examples use Node.js ES modules. Save scripts with a `.mjs` extension.

## Setup

```bash
obscura serve --port 9222
npm install puppeteer-core
```

WebGL 1 requires the separate Linux preview archive and opt-in environment
variables before starting `serve`; see [WebGL preview](WebGL-preview.md).

## Connect

```js
import puppeteer from 'puppeteer-core';

const browser = await puppeteer.connect({
  browserWSEndpoint: 'ws://127.0.0.1:9222',
});
```

Use `puppeteer-core`, not `puppeteer`. The `puppeteer` package bundles a Chrome download.

## Navigate

```js
const page = await browser.newPage();
await page.goto('https://example.com');
await page.goto('https://example.com', { waitUntil: 'load' });
await page.goto('https://example.com', { waitUntil: 'networkidle0', timeout: 60000 });
```

Default `waitUntil` is `load`. Other values: `domcontentloaded`, `networkidle2`, `networkidle0`.

## Evaluate

```js
const title = await page.evaluate(() => document.title);

const items = await page.evaluate(() => {
  return Array.from(document.querySelectorAll('.item')).map(el => ({
    text: el.textContent,
    href: el.querySelector('a')?.href,
  }));
});
```

## Interact

```js
await page.click('#login-button');
await page.type('#username', 'alice');
await page.type('#password', 'secret');

await page.waitForSelector('#dashboard');
await page.waitForFunction(() => window.appReady === true);
```

## Cookies

```js
await page.setCookie({
  name: 'session',
  value: 'abc123',
  domain: 'example.com',
  path: '/',
  httpOnly: true,
  secure: true,
});

const cookies = await page.cookies();
```

For session persistence across runs see [Persist cookies and storage](Persist-cookies-and-storage.md).

## Intercept requests

```js
await page.setRequestInterception(true);

page.on('request', req => {
  if (req.resourceType() === 'image') {
    req.abort();
  } else {
    req.continue();
  }
});
```

See [Intercept and modify requests](Intercept-and-modify-requests.md).

Scripted fetch/XHR requests in stealth mode report Network events and retained
response bodies using the same request IDs as the normal transport. The existing
`OBSCURA_NETWORK_BODY_BUFFER_ENTRIES` and `OBSCURA_NETWORK_BODY_BUFFER_BYTES`
settings still control retention; disabling retention does not disable events.

## Expose a Node callback

```js
await page.exposeFunction('logFromPage', (msg) => {
  console.log('page:', msg);
});

await page.evaluate(() => {
  window.logFromPage('hello from the browser');
});
```

## Multiple pages

```js
const page1 = await browser.newPage();
const page2 = await browser.newPage();

await Promise.all([
  page1.goto('https://a.example.com'),
  page2.goto('https://b.example.com'),
]);
```

Pages on one CDP connection serialize JavaScript work. Separate CDP connections
run on separate threads and can execute in parallel.

## Screenshots, scrolling, and PDF

```js
await page.setViewport({ width: 1440, height: 1000, deviceScaleFactor: 1 });
await page.screenshot({ path: 'viewport.png' });

await page.evaluate(() => window.scrollTo(0, 1200));
await page.screenshot({ path: 'scrolled.png' });

await page.screenshot({ path: 'full-page.png', fullPage: true });
await page.pdf({ path: 'page.pdf', format: 'A4', printBackground: true });
```

A normal screenshot captures the live viewport and scroll position;
`fullPage: true` captures document space. PDF output includes selectable text
with embedded fonts for supported text. See [PDF output](PDF-output.md) for
raster fallbacks and current limits.

## Screencasting

Attach a raw CDP session to the page, acknowledge every frame, and detach it
when finished:

```js
const client = await page.createCDPSession();

client.on('Page.screencastFrame', async ({ data, sessionId }) => {
  const jpeg = Buffer.from(data, 'base64');
  // Consume or forward `jpeg` here.
  await client.send('Page.screencastFrameAck', { sessionId });
});

await client.send('Page.startScreencast', {
  format: 'jpeg',
  quality: 80,
  maxWidth: 1280,
  maxHeight: 720,
});

// ...navigate, scroll, and interact...

await client.send('Page.stopScreencast');
await client.detach();
```

Frames are activity-driven page captures, not fixed-rate desktop video.

## Disconnect

```js
await browser.disconnect();  // leaves obscura serve running
```

## Page lifecycle

`Page.setLifecycleEventsEnabled` replays completed lifecycle phases for the
current main-frame document to the requesting session, with their original
timestamps and loader ID. This lets a client attach after the initial page load
without waiting for a load event that has already happened.

`Page.stopLoading` cancels an in-flight document or parser-resource request,
clears queued document navigation, and leaves the target usable. Rendering
builds also cancel pending image/font loads, including `Image`/`decode()`
requests, without restarting those URLs on the next render turn. Already-loaded
resources are preserved. Ordinary JavaScript `fetch()` calls are not canceled.

HTML image `onload` and `onerror` handlers run asynchronously for parser-created
images and inserted HTML fragments, even when script never reads the image.
Reading cached image dimensions does not replay completion events.

`Page.close` runs the top-level document's `beforeunload` handlers. A document
activated through native input can request confirmation, reported through
`Page.javascriptDialogOpening` with type `beforeunload`. Use
`Page.handleJavaScriptDialog` to accept or dismiss it. `Target.closeTarget`
remains a force-close path. Other dialog types and child-frame unload hooks
are not implemented by this change.

## Current limits

- Some device emulation, service-worker, native media, long-tail CSS, and
  compositor behavior remains incomplete relative to Chromium.
- CPU-bound JavaScript can delay other pages on the same CDP connection.
- Some PDF text effects retain raster output. Tagged PDF is not yet available.

Network events are shared by sessions attached to the same target. An additional
CDP session can observe navigation and later fetch/XHR traffic without issuing a
second navigation. Request IDs and loader IDs match the driving session, so
`Network.getResponseBody` uses the same ID. Fetch interception control and the
navigation lifecycle keep their existing owner; sessions on other targets do
not receive this traffic.

ES-module roots, dependencies, and dynamic imports report their actual HTTP
status, response headers, and body size. Retained bodies remain readable by
request ID when a page's JavaScript runtime is suspended, subject to
`OBSCURA_NETWORK_BODY_BUFFER_ENTRIES` and `OBSCURA_NETWORK_BODY_BUFFER_BYTES`.
Cached imports do not produce another network request.

JavaScript modules can also load from `data:` URLs, including nested and dynamic
imports. These decode as UTF-8 and require a JavaScript MIME type. Unmapped
relative imports are rejected; absolute network dependencies retain the page's
network policy. Decoded sources use `OBSCURA_FETCH_MAX_BODY_BYTES`. Their responses
remain available through `Network.getResponseBody`.
