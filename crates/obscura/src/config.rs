use std::path::PathBuf;

use obscura_net::RootCertificate;

/// Configuration for launching a Browser instance.
pub struct BrowserConfig {
    /// Proxy URL (e.g., "socks5://127.0.0.1:1080")
    pub proxy: Option<String>,
    /// Enable stealth mode (fingerprint spoofing)
    pub stealth: bool,
    /// Custom User-Agent string
    pub user_agent: Option<String>,
    /// Directory for persistent cookie storage
    pub storage_dir: Option<PathBuf>,
    /// Extra trust anchors added to the bundled Mozilla roots.
    pub root_certificates: Vec<RootCertificate>,
    /// Explicit private-network decision. `Some(false)` refuses loopback /
    /// RFC1918 / link-local targets even when `OBSCURA_ALLOW_PRIVATE_NETWORK`
    /// is set; `Some(true)` allows them; `None` consults the environment.
    pub allow_private_network: Option<bool>,
}

impl Default for BrowserConfig {
    fn default() -> Self {
        Self {
            proxy: None,
            stealth: false,
            user_agent: None,
            storage_dir: None,
            root_certificates: Vec::new(),
            allow_private_network: None,
        }
    }
}

impl BrowserConfig {
    pub fn builder() -> BrowserConfigBuilder {
        BrowserConfigBuilder::default()
    }
}

#[derive(Default)]
pub struct BrowserConfigBuilder {
    config: BrowserConfig,
}

impl BrowserConfigBuilder {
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

    pub fn storage_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.config.storage_dir = Some(dir.into());
        self
    }

    pub fn root_certificate(mut self, certificate: RootCertificate) -> Self {
        self.config.root_certificates.push(certificate);
        self
    }

    pub fn allow_private_network(mut self, allow: bool) -> Self {
        self.config.allow_private_network = Some(allow);
        self
    }

    pub fn build(self) -> BrowserConfig {
        self.config
    }
}
