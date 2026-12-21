use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use obscura_browser::BrowserContext;
use obscura_net::{CookieJar, RootCertificate};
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
        let mut context = BrowserContext::with_storage_network_and_roots(
            "api".to_string(),
            config.proxy,
            config.stealth,
            config.user_agent,
            config.storage_dir,
            false,
            config.allow_private_network,
            config.root_certificates,
        );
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
    /// Add an extra trust anchor (PEM bundle or single DER certificate) on top
    /// of the bundled Mozilla roots.
    pub fn root_certificate(mut self, certificate: RootCertificate) -> Self {
        self.config.root_certificates.push(certificate);
        self
    }
    /// Pin private-network access. `false` refuses loopback / RFC1918 /
    /// link-local targets even when `OBSCURA_ALLOW_PRIVATE_NETWORK` is set in
    /// the environment; `true` allows them.
    pub fn allow_private_network(mut self, allow: bool) -> Self {
        self.config.allow_private_network = Some(allow);
        self
    }
    /// The OS family the stealth identity claims (`StealthPlatform::Windows`,
    /// `MacOS`, or `Linux`). Omitted keeps the Windows
    /// default (always x86_64); `StealthPlatform::host()` matches the host OS family.
    pub fn stealth_platform(mut self, platform: StealthPlatform) -> Self {
        self.stealth_platform = platform;
        self
    }
    pub fn build(self) -> Result<Browser, Error> {
        Browser::build_with_platform(self.config, self.stealth_platform)
    }
}
