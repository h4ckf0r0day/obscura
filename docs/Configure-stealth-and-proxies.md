## Stealth mode

```bash
obscura fetch https://example.com --stealth
obscura serve --stealth
obscura scrape url1 url2 --stealth
obscura mcp --stealth
```

`--stealth` is a global flag, so it works before or after the subcommand and applies to `fetch`, `serve`, `scrape`, and `mcp`. In a `scrape` run each worker inherits it.

What `--stealth` changes:

- Uses the wreq HTTP client with browser-matching TLS fingerprints (ClientHello, ALPN, cipher order).
- Loads a tracker blocklist that drops requests to known analytics and fingerprinting endpoints.
- Bundles webpki roots instead of relying on the system store.

Requires a build that includes the stealth feature. Use a `-stealth` archive
with rendering or a `-no-render-stealth` archive without it. To build the
rendering variant yourself:

```bash
cargo build --release -p obscura-cli --bins --features render,stealth
```

Omit rendering with `cargo build --release -p obscura-cli --bins --no-default-features --features stealth`.

## What stealth handles

- Basic bot detection that checks TLS fingerprint or User-Agent.
- Sites that rely on third-party analytics being reachable.

## What stealth does not handle

- Cloudflare interactive challenges.
- Datadome and Akamai bot manager active challenges.
- CAPTCHAs.
- IP-based rate limiting (use proxies).
- **Passive TCP/IP stack fingerprinting.** Classifiers that inspect the raw SYN
  packet (tcp_options order, window size, window scaling, ip_id) can distinguish
  Linux from macOS even when the TLS and HTTP layers are identical, because those
  fields are set by the OS kernel, not by Obscura. The same binary on Linux
  (`tcp_options: "M1460,S,T,N,W10"`, window 64240) and macOS
  (`tcp_options: "M1460,N,W6,N,N,T,S,E,E"`, window 65535) produces a different
  passive fingerprint. Obscura operates in userspace and cannot override these
  kernel defaults. If TCP/IP passive detection is a concern, run Obscura on a host or VM
  with the required kernel, or route
  connections through a proxy whose TCP stack presents the desired profile.

## Proxies

HTTP proxy:

```bash
obscura fetch https://example.com --proxy http://proxy.example.com:8080
obscura serve --proxy http://proxy.example.com:8080
```

With auth:

```bash
obscura fetch https://example.com --proxy http://user:pass@proxy.example.com:8080
```

SOCKS5:

```bash
obscura fetch https://example.com --proxy socks5://proxy.example.com:1080
```

## Custom User-Agent

```bash
obscura fetch https://example.com --user-agent "Mozilla/5.0 (...) ..."
obscura serve --user-agent "Mozilla/5.0 (...) ..."
```

The default profile uses a Windows Chrome identity. `--user-agent` overrides
the User-Agent; it does not change the host operating system or TLS profile.

## Android and viewport size

Use `--platform android` with `--stealth` to test mobile navigation, responsive
layouts and touch controls. The profile reports Android 15 through
`platformVersion`. The reduced Chrome User-Agent uses `Android 10; K`.

```bash
obscura --stealth --platform android fetch https://example.com \
  --eval '[navigator.userAgentData.toJSON(), innerWidth, innerHeight, devicePixelRatio, navigator.maxTouchPoints]'
```

The defaults match Playwright's Pixel 7 dimensions. The browser has 412 × 839
CSS pixels on a 412 × 915 screen with a device scale factor of 2.625. The
page starts with one touch point. Both CSS and `matchMedia()` match
`(pointer: coarse) and (hover: none)`. A desktop or tablet User-Agent
override disables these phone defaults.

On navigation, a page with `<meta name="viewport" content="width=device-width">`
gets the phone width. Obscura fits a desktop layout of up to 980 CSS pixels
onto the phone when the HTML has no viewport declaration. Check
`visualViewport.scale` for the scale used to fit the page.

CLI screenshots use CSS pixels. Set a fixed viewport before navigation to
override the automatic fit and capture a different size.

```bash
OBSCURA_SHOT_W=390 OBSCURA_SHOT_H=844 obscura --stealth --platform android \
  fetch https://example.com --screenshot phone.png
```

Start the server with `obscura --stealth --platform android serve`.
Playwright supplies its own viewport by default. To use `locator.tap()`,
give the context matching dimensions and enable touch.

```js
import { chromium } from 'playwright'

const browser = await chromium.connectOverCDP('http://127.0.0.1:9222')
const context = await browser.newContext({
  viewport: { width: 412, height: 839 },
  screen: { width: 412, height: 915 },
  deviceScaleFactor: 2.625,
  isMobile: true,
  hasTouch: true,
})
const page = await context.newPage()
await page.setContent('<label><input type="checkbox"> Send receipts</label>')
const receipts = page.getByRole('checkbox')
await receipts.tap()
console.log(await receipts.isChecked())
await browser.close()
```

CDP clients can override the display with `Emulation.setDeviceMetricsOverride`
and restore the profile with `Emulation.clearDeviceMetricsOverride`.
`Emulation.setTouchEmulationEnabled` controls touch separately.
`Input.dispatchTouchEvent` supports taps, cancelled touches, drag scrolling
and multiple contacts supplied together up to the configured limit.

This profile runs Obscura's own engine. It does not run Android or provide
a soft keyboard, pinch zoom or inertial scrolling. Viewport handling reads
the initial HTML. Dynamic changes to the viewport tag, numeric width hints
and author zoom limits are not supported.

## Browser profile, timezone, and geolocation

The built-in browser profiles set `navigator.platform`,
`navigator.userAgentData`, and the User-Agent together. The stealth HTTP
transport uses its own profile instead of this pool (Windows by default;
override with `--platform`). In standard builds,
`canvas.getContext('webgl')` returns `null`. The opt-in Linux
[WebGL preview](WebGL-preview.md) reports its actual software-renderer
capabilities; choosing a browser profile does not make that renderer match a
Windows or macOS GPU.

The UA and platform profile stays fixed by default; choosing a profile does not
pin randomized values such as the reported screen size and CPU count. Profile
rotation is opt-in:

```bash
OBSCURA_PROFILE=2 obscura serve          # pin a specific profile by index
OBSCURA_ROTATE_PROFILE=1 obscura serve   # random profile per browser context
```

For a persistent fingerprint, set `OBSCURA_FINGERPRINT_SEED` before starting
Obscura and reuse the same value after a restart:

```bash
OBSCURA_FINGERPRINT_SEED=3742901571 obscura serve --stealth
```

You can also save a seed and an OS selection in a [named identity](Manage-identities.md).

The seed applies to all pages, frames, and workers of the process. It stabilizes
the engine's seeded values (including screen size, CPU count, device memory,
and simulated audio), not the UA, TLS, or proxy settings. Keep the same build
and other identity settings. If using the built-in profile pool, leave rotation
off or pin a profile.
Use a different seed and process for each identity you want to keep separate.
Reusing a seed can let sites correlate otherwise separate sessions.

Timezone is driven by the process zone so `Date` (`getTimezoneOffset`, `toString`) and `Intl.DateTimeFormat` report the same region. Default is `Europe/Berlin`; set it to match the exit IP:

```bash
OBSCURA_TIMEZONE=America/New_York obscura serve
```

`navigator.geolocation` reports configurable coordinates. Set them as `lat,lon` and keep them consistent with the timezone and proxy region:

```bash
OBSCURA_GEOLOCATION="40.7128,-74.0060" obscura serve
```

Keep these aligned. A rotated or mismatched profile carries no matching TLS or timezone fingerprint, so when you pin a proxy region or TLS fingerprint, leave rotation off and set the timezone and geolocation to the same region. See [Environment variables](Environment-variables.md) for the full list.

## Combine

```bash
obscura serve \
  --stealth \
  --proxy http://user:pass@proxy.example.com:8080 \
  --user-agent "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 ..."
```
