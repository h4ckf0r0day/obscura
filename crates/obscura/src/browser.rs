use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use obscura_browser::BrowserContext;
use obscura_net::CookieJar;
use obscura_net::StealthPlatform;

use crate::config::BrowserConfig;
use crate::cookie::CookieStore;
use crate::error::Error;
use crate::page::Page;

static NEXT_PAGE_ID: AtomicU64 = AtomicU64::new(1);

pub struct Browser {
    context: Arc<BrowserContext>,
    cookie_jar: Arc<CookieJar>,
}

impl Browser {
    pub fn new() -> Result<Self, Error> {
        Self::build(BrowserConfig::default())
    }

    pub fn build(config: BrowserConfig) -> Result<Self, Error> {
        Self::build_with_platform(config, StealthPlatform::default())
    }

    pub fn build_with_platform(config: BrowserConfig, platform: StealthPlatform) -> Result<Self, Error> {
        if let Some(ref proxy) = config.proxy {
            obscura_net::validate_proxy_url(proxy).map_err(|err| Error::Internal(err.into()))?;
        }
        let mut context = if let Some(dir) = &config.storage_dir {
            BrowserContext::with_storage_full(
                "api".to_string(),
                config.proxy,
                config.stealth,
                config.user_agent,
                Some(dir.clone()),
            )
        } else {
            BrowserContext::with_full_options(
                "api".to_string(),
                config.proxy,
                config.stealth,
                config.user_agent,
            )
        };
        context.stealth_platform = platform;

        let context = Arc::new(context);
        let cookie_jar = context.cookie_jar.clone();

        Ok(Browser { context, cookie_jar })
    }

    pub fn builder() -> BrowserBuilder {
        BrowserBuilder::default()
    }

    pub async fn new_page(&self) -> Result<Page, Error> {
        let id = NEXT_PAGE_ID.fetch_add(1, Ordering::Relaxed);
        let page = obscura_browser::Page::new(
            format!("page-{}", id),
            self.context.clone(),
        );
        Ok(Page {
            inner: RefCell::new(page),
        })
    }

    /// Access the cookie store for this browser session.
    pub fn cookies(&self) -> CookieStore {
        CookieStore::new(self.cookie_jar.clone())
    }

    /// Persist cookies and `localStorage` to `storage_dir`, if configured.
    /// Also called automatically when the `Browser` is dropped.
    pub fn save_storage(&self) {
        self.context.save_storage();
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.context.save_storage();
    }
}

#[derive(Default)]
pub struct BrowserBuilder {
    config: BrowserConfig,
    stealth_platform: StealthPlatform,
}

impl BrowserBuilder {
    pub fn proxy(mut self, proxy: impl Into<String>) -> Self {
        self.config.proxy = Some(proxy.into());
        self
    }
    pub fn stealth(mut self, stealth: bool) -> Self {
        self.config.stealth = stealth;
        self
    }
    pub fn user_agent(mut self, ua: impl Into<String>) -> Self {
        self.config.user_agent = Some(ua.into());
        self
    }
    pub fn storage_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.config.storage_dir = Some(dir.into());
        self
    }
    /// Select the OS for stealth requests and navigator APIs. Defaults to Windows.
    /// `StealthPlatform::Android` selects a phone viewport, display scale and touch input.
    /// `StealthPlatform::host()` matches the host OS family.
    pub fn stealth_platform(mut self, platform: StealthPlatform) -> Self {
        self.stealth_platform = platform;
        self
    }
    pub fn build(self) -> Result<Browser, Error> {
        Browser::build_with_platform(self.config, self.stealth_platform)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_storage_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("obscura-api-{label}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn save_storage_and_drop_persist_local_storage_and_cookies() {
        let dir = temp_storage_dir("persist");
        let origin = "https://example.test";

        {
            let browser = Browser::builder().storage_dir(&dir).build().unwrap();
            assert!(browser.context.local_storage.set(origin, "explicit".into(), "saved".into()));
            browser.cookies().set("sid=one; Path=/", origin).unwrap();
            browser.save_storage();

            let mid = Browser::builder().storage_dir(&dir).build().unwrap();
            assert_eq!(mid.context.local_storage.get(origin, "explicit").as_deref(), Some("saved"));
            assert_eq!(mid.cookies().get_all().len(), 1);

            assert!(browser.context.local_storage.set(origin, "on_drop".into(), "flushed".into()));
        }

        let reloaded = Browser::builder().storage_dir(&dir).build().unwrap();
        assert_eq!(reloaded.context.local_storage.get(origin, "explicit").as_deref(), Some("saved"));
        assert_eq!(reloaded.context.local_storage.get(origin, "on_drop").as_deref(), Some("flushed"));
        assert_eq!(reloaded.cookies().get_all().len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
