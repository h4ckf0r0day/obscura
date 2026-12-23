# obscura

Embeddable Rust API for the [Obscura](https://github.com/h4ckf0r0day/obscura)
headless browser. Drive a real V8 + DOM browser (`Browser`, `Page`, `Element`,
`CookieStore`) directly from Rust, without CDP round-trips. Ordinary pages run
in-process; the opt-in WebGL preview starts a sandboxed helper when used.

## Install

This crate is not published to crates.io, so depend on it via git.
Cargo builds Obscura from source. On supported targets, the `v8` crate uses
a [prebuilt library](../../docs/Build-from-source.md#requirements) by default.

For the Linux-only WebGL 1 preview, enable the `native-webgl` feature and
follow the [helper and runtime setup](../../docs/WebGL-preview.md).

```toml
[dependencies]
obscura = { git = "https://github.com/h4ckf0r0day/obscura", features = ["api"] }
tokio = { version = "1", features = ["rt", "macros"] }
anyhow = "1"
```

## Usage

```rust,no_run
use obscura::Browser;
use std::time::Duration;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let browser = Browser::builder()
        .stealth(true)
        .storage_dir("/tmp/cookies")
        .build()?;

    let mut page = browser.new_page().await?;
    page.goto("https://example.com").await?;

    let el = page.wait_for_selector("a", Duration::from_secs(5)).await?;
    println!("{} -> {:?}", el.text(), el.attribute("href"));

    Ok(())
}
```

See `examples/basic.rs` for a runnable version (`cargo run -p obscura --example basic --features stealth`).
