`--storage-dir` persists cookies and `localStorage` so they survive across runs.

## CLI

```bash
obscura fetch https://example.com --storage-dir ./obscura-data
obscura fetch https://example.com --storage-dir ./obscura-data
```

The second invocation starts with the cookies and `localStorage` left by the first.

## Server

```bash
obscura serve --storage-dir ./obscura-data
```

All CDP sessions read and write to the same directory. Run separate `obscura serve` processes with different `--storage-dir` paths for isolated profiles.

For MCP, put the profile flag before the subcommand:

```bash
obscura --storage-dir ./obscura-data mcp
```

The MCP server also accepts `OBSCURA_STORAGE_DIR` and flushes the profile on exit.

## Layout

Inside `./obscura-data`:

- `cookies.json`: cookie jar in a stable format with `same_site`, `expires`, `http_only`, `secure`.
- `localStorage/<origin>-<digest>.json`: one file per origin, holding
  `{"origin": "...", "entries": [["key", "value"], ...]}`. The digest is an FNV-1a
  hash of the origin, avoiding collisions caused by filename sanitization.
  This implementation retains entries in insertion order.

The cookie jar retains at most 180 cookies per exact domain and 3,300 overall.
Cookie names and values together may use up to 4,096 bytes; Domain and Path
attributes may use up to 1,024 bytes each. When full, the jar evicts the oldest
stored cookie. These limits also apply when loading a saved profile.

Inspect one with `jq`:

```bash
jq '.entries' ./obscura-data/localStorage/*.json
```

The format is stable. Inspect with `jq`:

```bash
jq '.[] | select(.domain == "example.com")' ./obscura-data/cookies.json
```

## Keep the profile private

`cookies.json` holds live session tokens in plaintext. For a logged-in site the
cookie value is the login, so anyone who can read the file can act as you.
Treat the profile directory like a credential store: keep it out of version
control, backups you share and container images.

On unix, a directory Obscura creates to save into is owner-only (0700) and
`cookies.json` is written with mode 0600. A directory that already exists keeps
its mode. On Windows a new directory inherits the permissions of its parent, so
keep the profile somewhere only your user can read, such as your home folder.

If the cookies cannot be saved (for example the directory cannot be created),
Obscura logs an error saying they will not be persisted. `--quiet` turns the log
off, so check that `cookies.json` appears when persistence matters.

## When state is written

- After every navigation completes (CDP `Page.navigate`, MCP `browser_navigate`),
  and only when something actually changed.
- On clean process exit (Ctrl-C, SIGTERM).
- Manually via CDP `Network.setCookie` and `Network.deleteCookies`.

`sessionStorage` is deliberately not written to disk. It belongs to one tab and
is dropped when the tab goes away, the same as a real browser, but it does
survive navigation and CDP target switching within the process
([#678](https://github.com/h4ckf0r0day/obscura/issues/678)).

Web Storage is limited to 5 MiB per origin, 32 MiB per backing store and 256
origins. Failed profile writes and removals stay pending for a later flush.
The budgets count UTF-8 key/value bytes, excluding container overhead. Strings
containing unpaired UTF-16 units
or starting with NUL use a NUL-prefixed JSON string escape internally, including
in profile files; the JavaScript API decodes them losslessly. Normal strings are
stored unchanged. Encoded strings consume more of the byte budget.
Shared contexts serialize flushes with storage mutations. Use separate profile
directories for independent browser processes; this is not a cross-process
database. Opaque-origin documents cannot access either store.

Automatic cross-document `storage` events are not implemented by this change.

## IndexedDB

IndexedDB data lives in memory, shared by pages in the same browser context and
origin. It survives navigation, but not process restart. Incognito contexts do
not share it. `--storage-dir` does not persist IndexedDB.

Transactions stage record changes and publish them atomically on completion;
aborting also rolls back schema changes and generated keys. Values use structured
serialization, including typed keys, cyclic graphs, files and symmetric crypto
keys. Readonly writes and uncloneable values fail instead of reporting success.
Upgrades notify existing connections and wait for them to close.

The context has a 64 MiB budget for committed records, schema and pending writes,
including serialized-value and record overhead. Individual serialized values
are limited to 16 MiB and encoded keys to 64 KiB. Quota failures abort an
unhandled write transaction, leaving its committed records unchanged.

This is not full IndexedDB conformance. Transactions currently serialize per
database, including readonly transactions; index queries and cursor steps scan
records rather than using a native index. Store/index renaming,
`continuePrimaryKey()`, the newer bulk-read options dictionaries, and on-disk
durability are not implemented. Database and schema names containing unpaired
UTF-16 units are not supported. These limits do not change the behavior of
cookies or Web Storage.

## Login once, scrape many

```bash
obscura serve --storage-dir ./session-1
```

Drive a login flow once via Puppeteer or Playwright. Stop the server. Subsequent runs against the same `--storage-dir` start logged in.

## Multiple identities

```bash
obscura serve --port 9222 --storage-dir ./identity-a
obscura serve --port 9223 --storage-dir ./identity-b
```

To keep each storage directory paired with its own proxy, browser profile,
and timezone, save them as named identities and run with `--identity <NAME>`.
See [Manage identities](Manage-identities.md).

## Clear state

```bash
rm -rf ./obscura-data
```
