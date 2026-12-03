use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::RwLock;
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProxyPoolError {
    #[error("Failed to read proxy file: {0}")]
    Io(#[from] std::io::Error),
    #[error("No valid proxies found in file")]
    EmptyPool,
}

#[derive(Debug)]
pub struct ProxyPool {
    proxies: Vec<String>,
    cursor: AtomicUsize,
    cooldowns: RwLock<HashMap<String, Instant>>,
    cooldown_duration: Duration,
    rotate_on_status: Vec<u16>,
}

impl ProxyPool {
    /// Load proxies (one per line: http://user:pass@host:port or socks5://...)
    pub fn from_file<P: AsRef<Path>>(
        path: P,
        cooldown_secs: u64,
        rotate_on_status: Vec<u16>,
    ) -> Result<Self, ProxyPoolError> {
        let content = fs::read_to_string(path)?;
        let proxies: Vec<String> = content
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(String::from)
            .collect();

        if proxies.is_empty() {
            return Err(ProxyPoolError::EmptyPool);
        }

        Ok(Self {
            proxies,
            cursor: AtomicUsize::new(0),
            cooldowns: RwLock::new(HashMap::new()),
            cooldown_duration: Duration::from_secs(cooldown_secs),
            rotate_on_status,
        })
    }

    /// Returns the next healthy proxy (skips proxies currently in cooldown)
    pub fn next_proxy(&self) -> Option<String> {
        let len = self.proxies.len();
        if len == 0 {
            return None;
        }

        let now = Instant::now();
        let cooldowns = self.cooldowns.read().ok()?;

        for _ in 0..len {
            let idx = self.cursor.fetch_add(1, Ordering::Relaxed) % len;
            let candidate = &self.proxies[idx];
            match cooldowns.get(candidate) {
                Some(&until) if until > now => continue,
                _ => return Some(candidate.clone()),
            }
        }

        // Fallback: if all proxies are in cooldown, return the next one anyway
        let idx = self.cursor.fetch_add(1, Ordering::Relaxed) % len;
        Some(self.proxies[idx].clone())
    }

    /// Mark a proxy as rate-limited or blocked (puts it on cooldown)
    pub fn mark_unhealthy(&self, proxy: &str) {
        if let Ok(mut cooldowns) = self.cooldowns.write() {
            cooldowns.insert(proxy.to_string(), Instant::now() + self.cooldown_duration);
        }
    }

    /// Check if HTTP status code should trigger proxy rotation & retry
    pub fn should_rotate(&self, status_code: u16) -> bool {
        self.rotate_on_status.contains(&status_code)
    }

    /// Redact credentials before logging
    pub fn redact_proxy(proxy: &str) -> String {
        if let Ok(mut parsed) = url::Url::parse(proxy) {
            if parsed.password().is_some() {
                let _ = parsed.set_password(Some("***"));
            }
            return parsed.to_string();
        }
        "<invalid-proxy>".to_string()
    }
}
