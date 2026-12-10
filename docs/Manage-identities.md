An identity saves the settings that should stay together for one browser
persona: a proxy, a browser profile, a timezone, a geolocation, a User-Agent,
stealth settings, a fingerprint seed, and a cookie and `localStorage` directory. Select one
per run with `--identity <NAME>`.

## Create an identity

```bash
export ALICE_PROXY_PASS=...   # read at run time, not stored
obscura identity add alice \
  --proxy 'http://user-country-us-session-a1:${ALICE_PROXY_PASS}@proxy.example.com:8080' \
  --timezone America/New_York \
  --geolocation 40.71,-74.00 \
  --platform macos \
  --fingerprint-seed 3742901571 \
  --stealth
```

`--proxy`, `--user-agent`, `--platform`, and `--stealth` are the usual global flags. The
other options belong to `identity add`. Every option is optional.

Write the proxy password as `${VAR}` and single-quote the URL so the shell does
not expand it. Obscura substitutes the variable each time the identity is
loaded and fails if it is unset or empty. A literal password works, but it is stored in
plain text and `identity add` prints a reminder.

`obscura identity profiles` lists the built-in browser profiles for `--profile`.
That pool is separate from the `--stealth` transport profile selected by
`--platform`. The seed (a decimal integer from `0` to `4294967295`) stabilizes
the randomized JavaScript values, not the complete browser fingerprint. Keep
the same build and settings when reproducing an identity.

## Use it

`--identity` is global, so it goes before or after the subcommand:

```bash
obscura --identity alice fetch https://example.com --dump text
obscura serve --port 9223 --identity alice
obscura --identity alice mcp
```

Cookies and `localStorage` persist in the identity's storage directory, so a
login made once through `serve` is still there on the next run. See
[Persist cookies and storage](Persist-cookies-and-storage.md).

`scrape` uses the identity settings except for its storage directory. Multiworker `serve` does not
forward the storage directory to its workers either.

## Precedence

1. Explicit flags (`--proxy`, `--user-agent`, `--storage-dir`, `--platform`) win.
2. Then the identity's values.
3. Then the `OBSCURA_PROFILE`, `OBSCURA_TIMEZONE`, `OBSCURA_GEOLOCATION`, `OBSCURA_FINGERPRINT_SEED`, and
   (for `serve`) `OBSCURA_PROXY` environment variables.

`--stealth` on the command line or in the identity turns stealth on. A pinned
`profile` takes priority over `OBSCURA_ROTATE_PROFILE`.

## Manage identities

```bash
obscura identity list                  # names and a short summary
obscura identity show alice            # settings and paths, proxy credentials masked
obscura identity add alice --force ... # replace settings, keep cookies
obscura identity remove alice          # delete settings and default storage
```

## Layout

Identities live in `$XDG_CONFIG_HOME/obscura/identities` (usually
`~/.config/obscura/identities`), or `%APPDATA%\obscura\identities` on Windows.
Set `OBSCURA_IDENTITIES_DIR` to use another directory.

```text
identities/
  alice/
    identity.json   settings
    storage/        cookies.json and localStorage/
```

`identity.json` can be edited by hand. Unknown keys are rejected so a typo does
not silently drop a setting:

```json
{
  "proxy": "http://user-country-us-session-a1:${ALICE_PROXY_PASS}@proxy.example.com:8080",
  "timezone": "America/New_York",
  "geolocation": "40.71,-74.00",
  "platform": "macos",
  "fingerprint_seed": 3742901571,
  "stealth": true
}
```

`storage_dir` overrides the storage location. A relative path resolves against
the identity directory. `identity remove` leaves a storage directory outside
the identity directory in place.

On unix the identity directory is created owner-only (0700) and
`identity.json` is written with mode 0600. The storage directory holds live
session cookies, so treat the whole tree like a credential store.

## Keep an identity consistent

One IP switching between browser identities is itself a signal. Give each
identity a sticky proxy session, pin its profile, and set the timezone and
geolocation to the proxy's region. See
[Configure stealth and proxies](Configure-stealth-and-proxies.md).
