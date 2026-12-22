use std::collections::{HashMap, VecDeque};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use url::Url;

const DEFAULT_SAME_SITE: &str = "Lax";
const MAX_COOKIE_NAME_VALUE_BYTES: usize = 4096;
const MAX_COOKIE_ATTRIBUTE_BYTES: usize = 1024;
const MAX_COOKIES_PER_DOMAIN: usize = 180;
const MAX_COOKIES_TOTAL: usize = 3300;

/// SameSite is case-insensitive per RFC 6265bis; normalize a present value to
/// title-case so stored cookies compare equal regardless of how they were sent.
/// Unrecognized values fall back to Lax per spec.
fn normalize_same_site(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "strict" => "Strict",
        "none" => "None",
        _ => "Lax",
    }
    .to_string()
}

/// The jar key for a domain. RFC 6265 4.1.2.3 ignores a leading dot, and hosts are
/// case-insensitive, so both spellings have to collapse before they reach the map.
/// Not intended for `domain_matches`, which compares without allocating on the
/// per-request path.
pub fn canonical_domain(domain: &str) -> String {
    domain.trim().trim_start_matches('.').to_lowercase()
}

pub struct CookieJar {
    /// domain -> (name, path) -> entry. RFC 6265 §5.3 identifies a cookie by
    /// (name, domain, path); the outer map scopes by domain and the inner key
    /// carries name+path so same-name cookies on different paths coexist
    /// instead of clobbering each other.
    cookies: RwLock<CookieStore>,
}

#[derive(Clone)]
struct CookieStore {
    domains: HashMap<String, HashMap<(String, String), CookieEntry>>,
    order: Option<VecDeque<(u64, String, (String, String))>>,
    next_expiry: u64,
    next_order: u64,
    count: usize,
}

impl Default for CookieStore {
    fn default() -> Self {
        Self { domains: HashMap::new(), order: None, next_expiry: u64::MAX, next_order: 1, count: 0 }
    }
}

impl std::ops::Deref for CookieStore {
    type Target = HashMap<String, HashMap<(String, String), CookieEntry>>;
    fn deref(&self) -> &Self::Target { &self.domains }
}

impl std::ops::DerefMut for CookieStore {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.domains }
}

/// The site relationship used when deciding whether a cookie may be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SameSiteContext {
    SameSite,
    CrossSiteTopLevelSafe,
    CrossSite,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct CookieEntry {
    name: String,
    value: String,
    path: String,
    domain: String,
    /// Cookies set without a Domain attribute are host-only: sent to the exact
    /// origin host and never to subdomains. `serde(default)` keeps persisted
    /// cookie files from before this field existed loadable.
    #[serde(default)]
    host_only: bool,
    secure: bool,
    http_only: bool,
    expires: Option<u64>,
    same_site: String,
    #[serde(skip)]
    order: u64,
}

impl CookieJar {
    fn rebuild_order(cookies: &mut CookieStore) {
        let mut order: Vec<_> = cookies.iter()
            .flat_map(|(domain, entries)| entries.iter().map(move |(key, entry)|
                (entry.order, domain.clone(), key.clone())))
            .collect();
        order.sort_unstable_by_key(|entry| entry.0);
        cookies.order = Some(order.into());
    }

    fn insert_cookie(
        cookies: &mut CookieStore,
        domain: String,
        key: (String, String),
        mut entry: CookieEntry,
    ) {
        entry.order = cookies.next_order;
        cookies.next_order = cookies.next_order.wrapping_add(1);
        let queued = cookies.order.as_ref().map(|_| (entry.order, domain.clone(), key.clone()));
        if let Some(expiry) = entry.expires {
            cookies.next_expiry = cookies.next_expiry.min(expiry);
        }
        let domain_cookies = cookies.domains.entry(domain).or_default();
        if domain_cookies.insert(key, entry).is_none() {
            cookies.count += 1;
        }
        if domain_cookies.len() > MAX_COOKIES_PER_DOMAIN {
            if let Some(oldest) = domain_cookies.iter()
                .min_by_key(|(_, entry)| entry.order)
                .map(|(key, _)| key.clone()) {
                domain_cookies.remove(&oldest);
                cookies.count -= 1;
            }
        }
        if let Some(queued) = queued {
            cookies.order.as_mut().unwrap().push_back(queued);
        }
        if cookies.order.as_ref().is_some_and(|order| order.len() > 2 * MAX_COOKIES_TOTAL) {
            Self::rebuild_order(cookies);
        }
        if cookies.count <= MAX_COOKIES_TOTAL {
            return;
        }

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut count = cookies.count;
        if cookies.next_expiry <= now {
            cookies.retain(|_, domain_cookies| {
                domain_cookies.retain(|_, entry| entry.expires.is_none_or(|expiry| expiry > now));
                !domain_cookies.is_empty()
            });
            count = cookies.values().map(HashMap::len).sum();
            cookies.next_expiry = cookies.values().flat_map(|entries| entries.values())
                .filter_map(|entry| entry.expires).min().unwrap_or(u64::MAX);
            cookies.order = None;
        }
        if count > MAX_COOKIES_TOTAL && cookies.order.is_none() {
            Self::rebuild_order(cookies);
        }
        while count > MAX_COOKIES_TOTAL {
            let Some((order, domain, key)) = cookies.order.as_mut().and_then(VecDeque::pop_front) else { break; };
            if let Some(domain_cookies) = cookies.get_mut(&domain) {
                if domain_cookies.get(&key).is_some_and(|entry| entry.order == order) {
                    domain_cookies.remove(&key);
                    if domain_cookies.is_empty() { cookies.remove(&domain); }
                    count -= 1;
                }
            }
        }
        cookies.count = count;
    }
}

impl CookieJar {
    /// Lock accessors that survive poisoning. A panic while holding the lock
    /// (in any thread, for any reason) must not turn every later cookie
    /// operation in the process into a panic: the jar's state is a plain map
    /// that is valid at every point a guard can be dropped.
    fn read_jar(&self) -> RwLockReadGuard<'_, CookieStore> {
        self.cookies.read().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write_jar(&self) -> RwLockWriteGuard<'_, CookieStore> {
        self.cookies.write().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn new() -> Self {
        CookieJar {
            cookies: RwLock::new(CookieStore::default()),
        }
    }

    pub fn set_cookie(&self, set_cookie_str: &str, url: &Url) {
        let parts: Vec<&str> = set_cookie_str.splitn(2, ';').collect();
        let name_value = parts[0].trim();
        let (name, value) = match name_value.split_once('=') {
            Some((n, v)) => (n.trim().to_string(), v.trim().to_string()),
            None => return,
        };
        if name.len() + value.len() > MAX_COOKIE_NAME_VALUE_BYTES {
            return;
        }

        let request_host = url.host_str().unwrap_or("").to_lowercase();
        let mut domain_attr: Option<String> = None;
        let mut path_attr: Option<&str> = None;
        let mut secure = false;
        let mut http_only = false;
        let mut expires: Option<u64> = None;
        let mut max_age: Option<u64> = None;
        let mut same_site = "Lax".to_string();

        if parts.len() > 1 {
            for attr in parts[1].split(';') {
                let attr = attr.trim();
                if let Some((key, val)) = attr.split_once('=') {
                    match key.trim().to_lowercase().as_str() {
                        "domain" => {
                            if val.trim().len() <= MAX_COOKIE_ATTRIBUTE_BYTES {
                                domain_attr = Some(canonical_domain(val));
                            }
                        }
                        "path" => {
                            if val.trim().len() <= MAX_COOKIE_ATTRIBUTE_BYTES {
                                path_attr = Some(val.trim());
                            }
                        }
                        "expires" => {
                            if let Ok(ts) = parse_http_date(val.trim()) {
                                expires = Some(ts);
                            }
                        }
                        "max-age" => {
                            if val.trim().starts_with('+') {
                                continue;
                            }
                            if let Ok(secs) = val.trim().parse::<i64>() {
                                if secs <= 0 {
                                    max_age = Some(0);
                                } else {
                                    let now = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_secs();
                                    max_age = Some(now + secs as u64);
                                }
                            }
                        }
                        "samesite" => {
                            same_site = normalize_same_site(val);
                        }
                        _ => {}
                    }
                } else {
                    match attr.to_lowercase().as_str() {
                        "secure" => secure = true,
                        "httponly" => http_only = true,
                        _ => {}
                    }
                }
            }
        }

        // Validate Domain against the response origin (RFC 6265): an unrelated
        // or public-suffix Domain rejects the cookie so a response from attacker.test
        // cannot scope a cookie to victim.test (GHSA-f22c-8v6q-v6h6).
        // RFC 6265 5.3 step 3: Max-Age wins over Expires regardless of order.
        let expires = max_age.or(expires);
        if !cookie_prefix_allows(&name, secure, domain_attr.is_some(), path_attr) {
            return;
        }
        let path = path_attr.map(str::to_string)
            .unwrap_or_else(|| default_cookie_path(url.path()));
        let (domain, host_only) = match resolve_cookie_domain(&request_host, domain_attr.as_deref()) {
            Some(d) => d,
            None => return,
        };

        let source_is_secure = is_secure_cookie_context(url);
        if (secure && !source_is_secure) || (same_site == "None" && !secure) {
            return;
        }

        let mut cookies = self.write_jar();
        if !source_is_secure && secure_cookie_conflicts(&cookies, &name, &domain, &path) {
            return;
        }

        if let Some(exp) = expires {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            if exp <= now {
                if let Some(domain_cookies) = cookies.domains.get_mut(&domain) {
                    let removed = domain_cookies.remove(&(name.clone(), path.clone())).is_some();
                    let empty = domain_cookies.is_empty();
                    if empty { cookies.remove(&domain); }
                    if removed { cookies.count -= 1; }
                }
                return;
            }
        }

        let entry = CookieEntry {
            name: name.clone(),
            value,
            path: path.clone(),
            domain: domain.clone(),
            host_only,
            secure,
            http_only,
            expires,
            same_site,
            order: 0,
        };
        Self::insert_cookie(&mut cookies, domain, (name, path), entry);
    }

    /// Return cookies for a same-site request.
    ///
    /// Existing callers use this method without an initiator URL. Browser
    /// request paths use `get_cookie_header_in_context` so cross-site policy is
    /// still enforced where the site relationship is known.
    pub fn get_cookie_header(&self, url: &Url) -> String {
        self.get_cookie_header_same_site(url)
    }

    pub fn get_cookie_header_same_site(&self, url: &Url) -> String {
        self.get_cookie_header_in_context(url, SameSiteContext::SameSite)
    }

    pub fn get_cookie_header_in_context(&self, url: &Url, context: SameSiteContext) -> String {
        let host = url.host_str().unwrap_or("");
        let path = url.path();
        let is_secure = is_secure_cookie_context(url);
        let cookies = self.read_jar();
        if cookies.is_empty() {
            return String::new();
        }
        let mut matching: Vec<String> = Vec::new();

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        for (domain, domain_cookies) in cookies.iter() {
            if !domain_matches(host, domain) {
                continue;
            }
            for entry in domain_cookies.values() {
                if entry.host_only && !host.eq_ignore_ascii_case(domain) {
                    continue;
                }
                if let Some(exp) = entry.expires {
                    if exp <= now {
                        continue;
                    }
                }
                if entry.secure && !is_secure {
                    continue;
                }
                match context {
                    SameSiteContext::SameSite => {}
                    SameSiteContext::CrossSiteTopLevelSafe => {
                        if entry.same_site == "Strict" {
                            continue;
                        }
                    }
                    SameSiteContext::CrossSite => {
                        if entry.same_site != "None" {
                            continue;
                        }
                    }
                }
                if !path_matches(path, &entry.path) {
                    continue;
                }
                matching.push(format!("{}={}", entry.name, entry.value));
            }
        }

        matching.join("; ")
    }

    pub fn get_all_cookies(&self) -> Vec<CookieInfo> {
        let cookies = self.read_jar();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut result = Vec::new();
        for domain_cookies in cookies.values() {
            for entry in domain_cookies.values() {
                if entry.expires.is_some_and(|expires| expires <= now) {
                    continue;
                }
                result.push(CookieInfo {
                    name: entry.name.clone(),
                    value: entry.value.clone(),
                    domain: entry.domain.clone(),
                    path: entry.path.clone(),
                    secure: entry.secure,
                    http_only: entry.http_only,
                    same_site: entry.same_site.clone(),
                    expires: entry.expires.map(|e| e as i64),
                });
            }
        }
        result
    }

    pub fn set_cookies_from_cdp(&self, cookies: Vec<CookieInfo>) {
        self.set_cookies_from_import(cookies.into_iter().map(|cookie| (cookie, false)));
    }

    /// Import CDP cookies while preserving whether each cookie was created
    /// from a URL (host-only) or an explicit Domain field (domain-scoped).
    #[doc(hidden)]
    pub fn set_cookies_from_cdp_with_scope(
        &self,
        cookies: impl IntoIterator<Item = (CookieInfo, bool)>,
    ) {
        self.set_cookies_from_import(cookies);
    }

    /// Replace this jar with an independent copy of another jar, including
    /// host-only scope which is intentionally absent from the public CDP model.
    pub fn copy_from(&self, source: &CookieJar) {
        if std::ptr::eq(self, source) {
            return;
        }
        let snapshot = source.read_jar().clone();
        let mut jar = self.write_jar();
        *jar = snapshot;
    }

    fn set_cookies_from_import(&self, cookies: impl IntoIterator<Item = (CookieInfo, bool)>) {
        let mut jar = self.write_jar();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        for (cookie, host_only) in cookies {
            if cookie.name.len() + cookie.value.len() > MAX_COOKIE_NAME_VALUE_BYTES
                || cookie.path.len() > MAX_COOKIE_ATTRIBUTE_BYTES
                || cookie.domain.len() > MAX_COOKIE_ATTRIBUTE_BYTES {
                continue;
            }
            // RFC 6265 4.1.2.3: the leading dot is ignored. The Set-Cookie path already strips
            // it, but this code did not, which is why one cookie became two entries.
            let domain = canonical_domain(&cookie.domain);
            if domain.is_empty() {
                continue;
            }
            let suffix_host = is_public_suffix(&domain)
                && domain != "localhost"
                && domain.parse::<std::net::IpAddr>().is_err();
            if cookie.same_site == "None" && !cookie.secure {
                continue;
            }
            // Trusted suffix imports are host-only, but an explicit dotted Domain still invalidates __Host-.
            let prefix_host_only = host_only || (suffix_host && !cookie.domain.trim().starts_with('.'));
            if !cookie_prefix_allows(&cookie.name, cookie.secure, !prefix_host_only, Some(&cookie.path)) {
                continue;
            }
            let host_only = host_only || suffix_host;
            if cookie.expires.is_some_and(|expires| {
                expires == 0 || (expires > 0 && expires <= now)
            }) {
                if let Some(domain_cookies) = jar.domains.get_mut(&domain) {
                    let removed = domain_cookies.remove(&(cookie.name, cookie.path)).is_some();
                    let empty = domain_cookies.is_empty();
                    if empty { jar.remove(&domain); }
                    if removed { jar.count -= 1; }
                }
                continue;
            }
            let same_site = if cookie.same_site.is_empty() {
                DEFAULT_SAME_SITE.to_string()
            } else {
                normalize_same_site(&cookie.same_site)
            };
            let expires = cookie.expires.and_then(|e| if e > 0 { Some(e as u64) } else { None });
            let entry = CookieEntry {
                name: cookie.name.clone(),
                value: cookie.value,
                path: cookie.path.clone(),
                domain: domain.clone(),
                host_only,
                secure: cookie.secure,
                http_only: cookie.http_only,
                expires,
                same_site,
                order: 0,
            };
            Self::insert_cookie(&mut jar, domain, (cookie.name, cookie.path), entry);
        }
    }

    pub fn get_js_visible_cookies(&self, url: &Url) -> String {
        let host = url.host_str().unwrap_or("");
        let path = url.path();
        let is_secure = is_secure_cookie_context(url);
        let cookies = self.read_jar();

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let mut matching: Vec<String> = Vec::new();

        for (domain, domain_cookies) in cookies.iter() {
            if !domain_matches(host, domain) {
                continue;
            }
            for entry in domain_cookies.values() {
                if entry.host_only && !host.eq_ignore_ascii_case(domain) {
                    continue;
                }
                if entry.http_only {
                    continue;
                }
                if let Some(exp) = entry.expires {
                    if exp <= now {
                        continue;
                    }
                }
                if entry.secure && !is_secure {
                    continue;
                }
                if !path_matches(path, &entry.path) {
                    continue;
                }
                matching.push(format!("{}={}", entry.name, entry.value));
            }
        }

        matching.join("; ")
    }

    pub fn set_cookie_from_js(&self, cookie_str: &str, url: &Url) {
        let parts: Vec<&str> = cookie_str.splitn(2, ';').collect();
        let name_value = parts[0].trim();
        let (name, value) = match name_value.split_once('=') {
            Some((n, v)) => (n.trim().to_string(), v.trim().to_string()),
            None => return,
        };
        if name.len() + value.len() > MAX_COOKIE_NAME_VALUE_BYTES {
            return;
        }

        let request_host = url.host_str().unwrap_or("").to_lowercase();
        let mut domain_attr: Option<String> = None;
        let mut path_attr: Option<&str> = None;
        let mut secure = false;
        let mut expires: Option<u64> = None;
        let mut max_age: Option<u64> = None;
        let mut same_site = "Lax".to_string();

        if parts.len() > 1 {
            for attr in parts[1].split(';') {
                let attr = attr.trim();
                if let Some((key, val)) = attr.split_once('=') {
                    match key.trim().to_lowercase().as_str() {
                        "domain" => {
                            if val.trim().len() <= MAX_COOKIE_ATTRIBUTE_BYTES {
                                domain_attr = Some(canonical_domain(val));
                            }
                        }
                        "path" => {
                            if val.trim().len() <= MAX_COOKIE_ATTRIBUTE_BYTES {
                                path_attr = Some(val.trim());
                            }
                        }
                        "expires" => {
                            if let Ok(ts) = parse_http_date(val.trim()) {
                                expires = Some(ts);
                            }
                        }
                        "max-age" => {
                            if val.trim().starts_with('+') {
                                continue;
                            }
                            if let Ok(secs) = val.trim().parse::<i64>() {
                                if secs <= 0 {
                                    max_age = Some(0);
                                } else {
                                    let now = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_secs();
                                    max_age = Some(now + secs as u64);
                                }
                            }
                        }
                        "samesite" => {
                            same_site = normalize_same_site(val);
                        }
                        _ => {}
                    }
                } else {
                    match attr.to_lowercase().as_str() {
                        "secure" => secure = true,
                        _ => {}
                    }
                }
            }
        }

        // RFC 6265 5.3 step 3: Max-Age wins over Expires regardless of order.
        let expires = max_age.or(expires);
        if !cookie_prefix_allows(&name, secure, domain_attr.is_some(), path_attr) {
            return;
        }
        let path = path_attr.map(str::to_string)
            .unwrap_or_else(|| default_cookie_path(url.path()));
        let (domain, host_only) = match resolve_cookie_domain(&request_host, domain_attr.as_deref()) {
            Some(d) => d,
            None => return,
        };

        let source_is_secure = is_secure_cookie_context(url);
        if (secure && !source_is_secure) || (same_site == "None" && !secure) {
            return;
        }

        let mut cookies = self.write_jar();
        if !source_is_secure && secure_cookie_conflicts(&cookies, &name, &domain, &path) {
            return;
        }

        if let Some(exp) = expires {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            if exp <= now {
                if let Some(domain_cookies) = cookies.domains.get_mut(&domain) {
                    // RFC 6265 §5.3: a non-HTTP API (document.cookie) must not
                    // delete an existing HttpOnly cookie.
                    let key = (name.clone(), path.clone());
                    if domain_cookies.get(&key).is_some_and(|e| e.http_only) {
                        return;
                    }
                    let removed = domain_cookies.remove(&key).is_some();
                    let empty = domain_cookies.is_empty();
                    if empty { cookies.remove(&domain); }
                    if removed { cookies.count -= 1; }
                }
                return;
            }
        }

        let entry = CookieEntry {
            name: name.clone(),
            value,
            path: path.clone(),
            domain: domain.clone(),
            host_only,
            secure,
            http_only: false,
            expires,
            same_site,
            order: 0,
        };

        // RFC 6265 §5.3: a non-HTTP API (document.cookie) must not overwrite an
        // existing HttpOnly cookie set by the server.
        if cookies.get(&domain)
            .and_then(|domain_cookies| domain_cookies.get(&(name.clone(), path.clone())))
            .is_some_and(|e| e.http_only)
        {
            return;
        }
        Self::insert_cookie(&mut cookies, domain, (name, path), entry);
    }

    pub fn delete_cookie(&self, name: &str, domain: &str) {
        let mut cookies = self.write_jar();
        if domain.is_empty() {
            for domain_cookies in cookies.values_mut() {
                domain_cookies.retain(|_k, e| e.name != name);
            }
        } else if let Some(domain_cookies) = cookies.get_mut(canonical_domain(domain).as_str()) {
            domain_cookies.retain(|_k, e| e.name != name);
        }
        cookies.retain(|_, domain_cookies| !domain_cookies.is_empty());
        cookies.count = cookies.values().map(HashMap::len).sum();
    }

    pub fn delete_cookies_filtered(&self, name: &str, domain: &str, path: Option<&str>) {
        let mut cookies = self.write_jar();
        let matches_path = |entry_path: &str| match path {
            Some(p) => entry_path == p,
            None => true,
        };
        if domain.is_empty() {
            for domain_cookies in cookies.values_mut() {
                domain_cookies.retain(|_k, e| !(e.name == name && matches_path(&e.path)));
            }
        } else if let Some(domain_cookies) = cookies.get_mut(canonical_domain(domain).as_str()) {
            domain_cookies.retain(|_k, e| !(e.name == name && matches_path(&e.path)));
        }
        cookies.retain(|_, domain_cookies| !domain_cookies.is_empty());
        cookies.count = cookies.values().map(HashMap::len).sum();
    }

    pub fn clear(&self) {
        let mut jar = self.write_jar();
        *jar = CookieStore::default();
    }

    /// Serialize all non-expired cookies to a JSON file.
    /// Writes atomically via tempfile then rename.
    pub fn save_to_file(&self, path: &std::path::Path) -> Result<(), std::io::Error> {
        use std::io::Write;

        let cookies = self.read_jar();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let mut all: Vec<PersistedCookie> = Vec::new();
        for domain_cookies in cookies.values() {
            for entry in domain_cookies.values() {
                if let Some(exp) = entry.expires {
                    if exp <= now {
                        continue;
                    }
                }
                all.push(PersistedCookie {
                    cookie: CookieInfo {
                        name: entry.name.clone(),
                        value: entry.value.clone(),
                        domain: entry.domain.clone(),
                        path: entry.path.clone(),
                        secure: entry.secure,
                        http_only: entry.http_only,
                        same_site: entry.same_site.clone(),
                        expires: entry.expires.map(|e| e as i64),
                    },
                    host_only: Some(entry.host_only),
                });
            }
        }

        let json = serde_json::to_string_pretty(&all).map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, e)
        })?;
        if let Some(parent) = path.parent() {
            create_private_dir_all(parent)?;
        }
        let mut tmp = tempfile::NamedTempFile::new_in(
            path.parent().unwrap_or(std::path::Path::new(".")),
        )?;
        // Cookie values are live session tokens. Do not depend on the tempfile
        // crate's default mode for keeping them private.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tmp.as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        tmp.write_all(json.as_bytes())?;
        tmp.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    /// Load cookies from a JSON file into the jar.
    /// Merges with existing cookies (does not clear).
    /// Returns the number of cookies loaded.
    pub fn load_from_file(&self, path: &std::path::Path) -> Result<usize, std::io::Error> {
        if !path.exists() {
            return Ok(0);
        }
        let data = std::fs::read_to_string(path)?;
        let cookies: Vec<PersistedCookie> = serde_json::from_str(&data)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let count = cookies.len();
        self.set_cookies_from_import(
            cookies
                .into_iter()
                .map(|persisted| (persisted.cookie, persisted.host_only.unwrap_or(false))),
        );
        Ok(count)
    }
}

/// Create `dir` and any missing parents. On unix, directories created here
/// are owner-only (0700) because the cookie file inside holds session tokens.
/// A directory that already exists keeps the mode its owner gave it. On
/// Windows a new directory inherits the ACL of its parent.
fn create_private_dir_all(dir: &std::path::Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

impl Default for CookieJar {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CookieInfo {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    #[serde(rename = "httpOnly")]
    pub http_only: bool,
    #[serde(default, rename = "sameSite")]
    pub same_site: String,
    #[serde(default)]
    pub expires: Option<i64>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct PersistedCookie {
    #[serde(flatten)]
    cookie: CookieInfo,
    /// Absent in older/third-party cookie files, whose Domain field has always
    /// meant a domain-scoped cookie. Files written by Obscura preserve the
    /// distinction explicitly.
    #[serde(default, rename = "hostOnly", skip_serializing_if = "Option::is_none")]
    host_only: Option<bool>,
}

pub(crate) fn parse_http_date(s: &str) -> Result<u64, ()> {
    let months = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

    let s = s.replace('-', " ");
    let parts: Vec<&str> = s.split_whitespace().collect();

    if parts.len() < 5 { return Err(()); }

    let day: u64 = parts[1].parse().map_err(|_| ())?;
    let month = months.iter().position(|m| parts[2].to_lowercase().starts_with(m))
        .ok_or(())? as u64 + 1;
    let year: u64 = parts[3].parse().map_err(|_| ())?;

    let time_parts: Vec<&str> = parts[4].split(':').collect();
    let hour: u64 = time_parts.first().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minute: u64 = time_parts.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let second: u64 = time_parts.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);

    // RFC 6265 5.1.1 field ranges. Bounding the year also bounds the calendar
    // walk below: any server can send `Expires=Thu, 01 Jan 99999999999 ...`,
    // which otherwise spins this parser for hours with no JS involved.
    if !(1..=31).contains(&day)
        || !(1601..=9999).contains(&year)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return Err(());
    }

    let mut days_total: u64 = 0;
    for y in 1970..year {
        days_total += if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) { 366 } else { 365 };
    }
    let days_in_month = [0, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    for m in 1..month {
        days_total += days_in_month[m as usize] + if m == 2 && is_leap { 1 } else { 0 };
    }
    days_total += day - 1;

    Ok(days_total * 86400 + hour * 3600 + minute * 60 + second)
}

/// Resolve the storage domain and host-only flag for a cookie being set from
/// `origin_host` (RFC 6265 §5.2/§5.3). With no Domain attribute the cookie is
/// host-only: scoped to the exact origin host. A Domain attribute is honored
/// only when it domain-matches the origin (equal to it or a parent domain) and
/// is not a public suffix. Invalid Domain attributes reject the cookie rather
/// than silently widening or changing its scope. Per RFC 6265, a public suffix
/// equal to the request host is retained as a host-only cookie.
///
fn resolve_cookie_domain(origin_host: &str, domain_attr: Option<&str>) -> Option<(String, bool)> {
    let origin = canonical_domain(origin_host);
    if origin.is_empty() {
        return None;
    }
    let dom = match domain_attr {
        None => return Some((origin, true)),
        Some(raw) => canonical_domain(raw),
    };
    if dom.is_empty() {
        return None;
    }
    if is_public_suffix(&dom) {
        return (dom == origin).then_some((origin, true));
    }
    // RFC 6265 5.1.3: an IP address domain-matches only itself. The dotted
    // suffix rule below would otherwise let a server at 192.168.1.100 set
    // Domain=168.1.100 and have the cookie sent to 10.168.1.100.
    if host_is_ip_address(&origin) || host_is_ip_address(&dom) {
        return (dom == origin).then_some((origin, true));
    }
    (dom == origin
        || origin
            .strip_suffix(&dom)
            .is_some_and(|prefix| prefix.ends_with('.')))
    .then_some((dom, false))
}

/// RFC 6265bis 4.1.3 cookie name prefixes. `__Secure-` requires the Secure
/// attribute; `__Host-` additionally requires no Domain attribute and
/// `Path=/`, which is what makes it a host-only cookie a sibling or parent
/// host cannot plant. Chrome matches the prefixes case-insensitively.
/// Header and JS setters pass None when Path was omitted, even if the
/// default path would be /. CDP and file imports already carry a resolved path.
fn cookie_prefix_allows(name: &str, secure: bool, has_domain_attr: bool, path: Option<&str>) -> bool {
    let has_prefix = |prefix: &str| {
        name.get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    };
    if has_prefix("__host-") {
        secure && !has_domain_attr && path == Some("/")
    } else if has_prefix("__secure-") {
        secure
    } else {
        true
    }
}

fn is_public_suffix(domain: &str) -> bool {
    psl::suffix_str(domain).is_some_and(|suffix| suffix.eq_ignore_ascii_case(domain))
}

/// Chromium treats HTTP loopback origins as secure for cookie purposes. Keep
/// the exception host-scoped so ordinary cleartext origins still cannot set,
/// read, or send `Secure` cookies.
fn is_secure_cookie_context(url: &Url) -> bool {
    if url.scheme() == "https" {
        return true;
    }
    if url.scheme() != "http" {
        return false;
    }
    match url.host() {
        Some(url::Host::Domain(host)) => {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .get(host.len().saturating_sub(".localhost".len())..)
                    .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".localhost"))
        }
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

/// RFC 6265bis secure-overlay protection: an insecure response must not replace
/// or shadow a Secure cookie. Cookie writes are rare, so scanning the jar here
/// is preferable to adding another index to every request hot path.
fn secure_cookie_conflicts(
    cookies: &HashMap<String, HashMap<(String, String), CookieEntry>>,
    name: &str,
    domain: &str,
    path: &str,
) -> bool {
    cookies.iter().any(|(stored_domain, entries)| {
        (domain_matches(domain, stored_domain) || domain_matches(stored_domain, domain))
            && entries.values().any(|entry| {
                entry.secure
                    && entry.name == name
                    && (path_matches(path, &entry.path) || path_matches(&entry.path, path))
            })
    })
}

pub fn same_site(source: &Url, target: &Url) -> bool {
    if source.scheme() != target.scheme() {
        return false;
    }
    let (Some(source_host), Some(target_host)) = (source.host_str(), target.host_str()) else {
        return false;
    };
    let source_site = psl::domain_str(source_host).unwrap_or(source_host);
    let target_site = psl::domain_str(target_host).unwrap_or(target_host);
    source_site.eq_ignore_ascii_case(target_site)
}

// RFC 6265 5.1.4 default-path: the path a cookie is scoped to when its
// Set-Cookie carries no Path attribute. It is the request URI's directory — the
// path up to but not including the right-most '/' — NOT the full request path.
// Using the full path scopes a session cookie to the exact URL that set it: a
// cookie set on `/app/login` would then not match `/app/dashboard`, silently
// logging the user out on the next navigation. Browsers store `/app` here.
pub fn default_cookie_path(request_path: &str) -> String {
    // "If the uri-path is empty or if the first character is not '/', output /."
    if !request_path.starts_with('/') {
        return "/".to_string();
    }
    match request_path.rfind('/') {
        // "If the uri-path contains no more than one '/', output /."
        Some(0) | None => "/".to_string(),
        // "Output the characters up to, but not including, the right-most '/'."
        Some(idx) => request_path[..idx].to_string(),
    }
}

// RFC 6265 5.1.4 path-match. A bare `starts_with` over-matches sibling paths
// that share a string prefix (a Path=/admin cookie leaking to /administrator),
// so a prefix match also requires the boundary to fall on a '/'.
fn path_matches(request_path: &str, cookie_path: &str) -> bool {
    if request_path == cookie_path {
        return true;
    }
    if !request_path.starts_with(cookie_path) {
        return false;
    }
    // Prefix match: exact when the cookie-path already ends in '/', otherwise
    // the next char of the request-path must be the '/' boundary.
    cookie_path.ends_with('/') || request_path.as_bytes().get(cookie_path.len()) == Some(&b'/')
}

fn domain_matches(host: &str, domain: &str) -> bool {
    // Avoid allocations on the hot path. Cookie lookup runs per fetch
    // (every subresource on a page) and walks every domain in the jar.
    // Previously this allocated 2 lowercase Strings + a "." prefix
    // per (host, domain) pair.
    let domain = domain.trim_start_matches('.');
    if host.len() < domain.len() {
        return false;
    }
    // Exact match (case-insensitive)
    if host.eq_ignore_ascii_case(domain) {
        return true;
    }
    // Suffix match with a '.' boundary: host = "sub.example.com",
    // domain = "example.com". The byte before the suffix in host
    // must be '.'.
    let prefix_len = host.len() - domain.len();
    if prefix_len < 1 { return false; }
    if !host.is_char_boundary(prefix_len) { return false; }
    if host.as_bytes()[prefix_len - 1] != b'.' { return false; }
    if !host[prefix_len..].eq_ignore_ascii_case(domain) { return false; }
    // Only a would-be match pays for the parse: an IP address never
    // suffix-matches (RFC 6265 5.1.3), whatever the jar stored it under.
    !host_is_ip_address(host) && !host_is_ip_address(domain)
}

/// True for a dotted IPv4 or a (bracketed or bare) IPv6 literal, the forms
/// `Url::host_str` and a Domain attribute can carry.
fn host_is_ip_address(host: &str) -> bool {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<std::net::IpAddr>()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_set_and_get_cookie() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/path").unwrap();
        jar.set_cookie("session=abc123; Path=/; Secure; HttpOnly", &url);

        let header = jar.get_cookie_header_same_site(&url);
        assert!(header.contains("session=abc123"));
    }

    #[test]
    fn oversized_cookies_are_rejected_from_http_and_javascript() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        let max_value = "a".repeat(4096 - "key".len());
        jar.set_cookie(&format!("key={max_value}"), &url);
        assert_eq!(jar.get_all_cookies().len(), 1);
        jar.set_cookie(&format!("key={max_value}b"), &url);
        jar.set_cookie_from_js(&format!("other={}", "b".repeat(4096)), &url);
        let cookies = jar.get_all_cookies();
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].value, max_value);
    }

    #[test]
    fn cookie_store_evicts_oldest_entries_at_domain_and_global_limits() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        for index in 0..181 {
            jar.set_cookie(&format!("key{index}=value"), &url);
        }
        let cookies = jar.get_all_cookies();
        assert_eq!(cookies.len(), 180);
        assert!(!cookies.iter().any(|cookie| cookie.name == "key0"));
        assert!(cookies.iter().any(|cookie| cookie.name == "key180"));

        for index in 0..3300 {
            let url = Url::parse(&format!("https://host{index}.example.test/")).unwrap();
            jar.set_cookie("marker=value", &url);
        }
        let cookies = jar.get_all_cookies();
        assert_eq!(cookies.len(), 3300);
        assert_eq!(jar.read_jar().count, cookies.len());
        assert!(!cookies.iter().any(|cookie| cookie.name == "key1"));
        assert!(cookies.iter().any(|cookie| cookie.domain == "host3299.example.test"));
    }

    #[test]
    fn saturated_cookie_store_keeps_eviction_order_bounded_after_rewrites() {
        let jar = CookieJar::new();
        for domain in 0..33 {
            let url = Url::parse(&format!("https://host{domain}.example.test/")).unwrap();
            for index in 0..100 {
                jar.set_cookie(&format!("key{index}=value"), &url);
            }
        }
        let last = Url::parse("https://host32.example.test/").unwrap();
        jar.set_cookie("new=value", &last);
        for _ in 0..7000 {
            jar.set_cookie("key99=updated", &last);
        }
        jar.set_cookie("next=value", &last);
        let cookies = jar.get_all_cookies();
        assert_eq!(cookies.len(), MAX_COOKIES_TOTAL);
        assert!(!cookies.iter().any(|cookie| cookie.domain == "host0.example.test" && cookie.name == "key0"));
        assert!(!cookies.iter().any(|cookie| cookie.domain == "host0.example.test" && cookie.name == "key1"));
        assert!(cookies.iter().any(|cookie| cookie.domain == "host32.example.test" && cookie.name == "key99" && cookie.value == "updated"));
        assert!(jar.read_jar().order.as_ref().unwrap().len() <= 2 * MAX_COOKIES_TOTAL);
    }

    #[test]
    fn expired_cookie_frees_space_before_global_eviction() {
        let jar = CookieJar::new();
        for domain in 0..33 {
            let url = Url::parse(&format!("https://host{domain}.example.test/")).unwrap();
            for index in 0..100 {
                jar.set_cookie(&format!("key{index}=value"), &url);
            }
        }
        {
            let mut store = jar.write_jar();
            store.domains.get_mut("host32.example.test").unwrap()
                .get_mut(&("key99".into(), "/".into())).unwrap().expires = Some(1);
            store.next_expiry = 1;
        }
        let url = Url::parse("https://host32.example.test/").unwrap();
        jar.set_cookie("new=value", &url);
        let cookies = jar.get_all_cookies();
        assert_eq!(cookies.len(), MAX_COOKIES_TOTAL);
        assert!(cookies.iter().any(|cookie| cookie.domain == "host0.example.test" && cookie.name == "key0"));
        assert!(!cookies.iter().any(|cookie| cookie.domain == "host32.example.test" && cookie.name == "key99"));
    }

    #[test]
    fn oversized_cookie_attribute_is_ignored_and_empty_domains_are_removed() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/dir/page").unwrap();
        jar.set_cookie(&format!("sid=ok; Path=/{}", "x".repeat(1024)), &url);
        assert_eq!(jar.get_all_cookies()[0].path, "/dir");
        jar.set_cookie("sid=gone; Max-Age=0", &url);
        assert!(jar.read_jar().is_empty());
        assert_eq!(jar.read_jar().count, 0);
    }

    #[test]
    fn cdp_cookie_import_respects_the_same_size_limit() {
        let jar = CookieJar::new();
        jar.set_cookies_from_cdp(vec![CookieInfo {
            name: "key".to_string(),
            value: "x".repeat(4094),
            domain: "example.com".to_string(),
            path: "/".to_string(),
            secure: false,
            http_only: false,
            same_site: String::new(),
            expires: None,
        }]);
        assert!(jar.get_all_cookies().is_empty());
    }

    #[test]
    fn host_prefix_cookies_require_an_explicit_root_path() {
        let setters: [fn(&CookieJar, &str, &Url); 2] =
            [CookieJar::set_cookie, CookieJar::set_cookie_from_js];
        for (source, set) in setters.into_iter().enumerate() {
            for request_path in ["/", "/page", "/dir/page"] {
                let url = Url::parse(&format!("https://example.test{request_path}")).unwrap();
                for prefix in ["__Host-", "__host-", "__hOsT-"] {
                    for (attrs, accepted) in [
                        ("Secure", false),
                        ("Secure; Path=/", true),
                        ("Secure; pAtH = /", true),
                        ("Secure; Path=", false),
                        ("Secure; Path=relative", false),
                        ("Secure; Path=/dir", false),
                        ("Secure; Path=/; Path=/dir", false),
                        ("Secure; Path=/dir; Path=/", true),
                    ] {
                        let jar = CookieJar::new();
                        let value = format!("{prefix}sid=ok");
                        set(&jar, &format!("{value}; {attrs}"), &url);
                        // Inspect storage, not just path-filtered lookup: a
                        // rejected cookie must not survive on another path.
                        assert_eq!(jar.get_all_cookies().len(), usize::from(accepted),
                            "setter {source}, {request_path}, {prefix}, {attrs}");
                        if accepted {
                            assert_eq!(jar.get_cookie_header_same_site(&url), value);
                        }
                    }
                }

                // Only __Host- requires an explicit Path. Ordinary and
                // __Secure- cookies still use the request's default path.
                for name in ["ordinary", "__Secure-sid"] {
                    let jar = CookieJar::new();
                    let value = format!("{name}=ok");
                    set(&jar, &format!("{value}; Secure"), &url);
                    let cookies = jar.get_all_cookies();
                    assert_eq!(cookies.len(), 1);
                    assert_eq!(cookies[0].path, default_cookie_path(request_path));
                    assert_eq!(jar.get_cookie_header_same_site(&url), value);
                }
            }
        }
    }

    #[test]
    fn host_prefix_cookie_without_path_cannot_replace_or_delete() {
        let setters: [fn(&CookieJar, &str, &Url); 2] =
            [CookieJar::set_cookie, CookieJar::set_cookie_from_js];
        let url = Url::parse("https://example.test/page").unwrap();
        for set in setters {
            let jar = CookieJar::new();
            set(&jar, "__Host-sid=kept; Secure; Path=/", &url);
            for invalid in [
                "__Host-sid=replaced; Secure",
                "__Host-sid=; Secure; Max-Age=0",
                "__Host-sid=; Secure; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
            ] {
                set(&jar, invalid, &url);
                assert_eq!(jar.get_cookie_header_same_site(&url), "__Host-sid=kept",
                    "a rejected cookie changed the jar: {invalid}");
            }
            set(&jar, "__Host-sid=; Secure; Path=/; Max-Age=0", &url);
            assert!(jar.get_all_cookies().is_empty(), "valid deletion must still work");
        }
    }

    #[test]
    fn host_prefix_cookie_import_and_reload_preserve_root_path() {
        let url = Url::parse("https://example.test/page").unwrap();
        let source = CookieJar::new();
        source.set_cookie("__Host-sid=kept; Secure; Path=/", &url);

        // CDP imports and persisted cookies carry a resolved path rather
        // than a raw Set-Cookie attribute list. Preserve their validation.
        let imported = CookieJar::new();
        imported.set_cookies_from_cdp_with_scope(
            source.get_all_cookies().into_iter().map(|cookie| (cookie, true)),
        );
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("cookies.json");
        source.save_to_file(&path).unwrap();
        let loaded = CookieJar::new();
        assert_eq!(loaded.load_from_file(&path).unwrap(), 1);
        let subdomain = Url::parse("https://sub.example.test/page").unwrap();
        for jar in [&imported, &loaded] {
            assert_eq!(jar.get_cookie_header_same_site(&url), "__Host-sid=kept");
            assert!(jar.get_cookie_header_same_site(&subdomain).is_empty());
        }
    }

    // RFC 6265 §5.3: document.cookie (a non-HTTP API) must not overwrite or
    // delete a server-set HttpOnly cookie. See #915.
    #[test]
    fn js_cannot_overwrite_httponly_cookie() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("session=server_secret; Path=/; HttpOnly", &url);

        jar.set_cookie_from_js("session=attacker_value", &url);

        assert!(
            jar.get_cookie_header(&url).contains("session=server_secret"),
            "JS must not overwrite an HttpOnly cookie"
        );
        assert!(
            !jar.get_cookie_header_same_site(&url)
                .contains("attacker_value"),
            "the attacker value must not be stored"
        );
    }

    #[test]
    fn js_cannot_delete_httponly_cookie() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("session=server_secret; Path=/; HttpOnly", &url);

        jar.set_cookie_from_js("session=; Max-Age=0", &url);

        assert!(
            jar.get_cookie_header(&url).contains("session=server_secret"),
            "JS must not delete an HttpOnly cookie"
        );
    }

    #[test]
    fn js_can_still_overwrite_non_httponly_cookie() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("pref=light; Path=/", &url);

        jar.set_cookie_from_js("pref=dark", &url);

        assert!(
            jar.get_cookie_header_same_site(&url).contains("pref=dark"),
            "JS must remain able to overwrite a non-HttpOnly cookie"
        );
    }

    #[test]
    fn test_cookie_domain_matching() {
        let jar = CookieJar::new();
        let url = Url::parse("https://www.example.com/").unwrap();
        jar.set_cookie("token=xyz; Domain=example.com", &url);

        let header = jar.get_cookie_header_same_site(&url);
        assert!(header.contains("token=xyz"));

        let sub_url = Url::parse("https://api.example.com/").unwrap();
        let header2 = jar.get_cookie_header_same_site(&sub_url);
        assert!(header2.contains("token=xyz"));

        let other_url = Url::parse("https://other.com/").unwrap();
        let header3 = jar.get_cookie_header_same_site(&other_url);
        assert!(header3.is_empty());
    }

    #[test]
    fn test_cdp_cookie_with_leading_dot_domain_matches_requests() {
        let jar = CookieJar::new();
        jar.set_cookies_from_cdp(vec![CookieInfo {
            name: "token".to_string(),
            value: "xyz".to_string(),
            domain: ".example.com".to_string(),
            path: "/".to_string(),
            secure: false,
            http_only: false,
            same_site: String::new(),
            expires: None,
        }]);

        let apex_url = Url::parse("https://example.com/").unwrap();
        let apex_header = jar.get_cookie_header_same_site(&apex_url);
        assert!(apex_header.contains("token=xyz"));

        let subdomain_url = Url::parse("https://api.example.com/").unwrap();
        let subdomain_header = jar.get_cookie_header_same_site(&subdomain_url);
        assert!(subdomain_header.contains("token=xyz"));

        let other_url = Url::parse("https://other.com/").unwrap();
        let other_header = jar.get_cookie_header_same_site(&other_url);
        assert!(other_header.is_empty());
    }

    #[test]
    fn test_secure_cookie_not_sent_over_http() {
        let jar = CookieJar::new();
        let https_url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("secure_token=secret; Secure", &https_url);

        let http_url = Url::parse("http://example.com/").unwrap();
        let header = jar.get_cookie_header_same_site(&http_url);
        assert!(header.is_empty());
    }

    #[test]
    fn secure_cookies_work_on_http_loopback_origins() {
        for origin in [
            "http://localhost/",
            "http://app.localhost/",
            "http://127.0.0.1/",
            "http://[::1]/",
        ] {
            let url = Url::parse(origin).unwrap();

            let response_jar = CookieJar::new();
            response_jar.set_cookie("server=1; Secure; Path=/", &url);
            assert_eq!(response_jar.get_cookie_header_same_site(&url), "server=1");
            assert_eq!(response_jar.get_js_visible_cookies(&url), "server=1");

            let script_jar = CookieJar::new();
            script_jar.set_cookie_from_js("script=1; Secure; Path=/", &url);
            assert_eq!(script_jar.get_cookie_header_same_site(&url), "script=1");
            assert_eq!(script_jar.get_js_visible_cookies(&url), "script=1");
        }
    }

    #[test]
    fn test_max_age_zero_deletes_cookie() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("session=abc", &url);
        assert!(jar
            .get_cookie_header_same_site(&url)
            .contains("session=abc"));

        jar.set_cookie("session=abc; Max-Age=0", &url);
        assert!(jar.get_cookie_header_same_site(&url).is_empty());
    }

    #[test]
    fn max_age_takes_precedence_over_expires_in_any_order() {
        let url = Url::parse("https://example.com/").unwrap();
        let setters: [fn(&CookieJar, &str, &Url); 2] = [CookieJar::set_cookie, CookieJar::set_cookie_from_js];
        for set_cookie in setters {
            for (max_age, expires, expected) in [
                ("3600", "Thu, 01 Jan 2015 00:00:00 GMT", "sid=abc"),
                ("0", "Fri, 01 Jan 2100 00:00:00 GMT", ""),
                ("-1", "Fri, 01 Jan 2100 00:00:00 GMT", ""),
            ] {
                for attributes in [
                    format!("Max-Age={max_age}; Expires={expires}"),
                    format!("Expires={expires}; Max-Age={max_age}"),
                ] {
                    let jar = CookieJar::new();
                    jar.set_cookie("sid=old", &url);
                    set_cookie(&jar, &format!("sid=abc; {attributes}"), &url);
                    assert_eq!(jar.get_cookie_header_same_site(&url), expected, "{attributes}");
                }
            }
        }
    }

    #[test]
    fn invalid_max_age_falls_back_to_expires() {
        let url = Url::parse("https://example.com/").unwrap();
        let setters: [fn(&CookieJar, &str, &Url); 2] = [CookieJar::set_cookie, CookieJar::set_cookie_from_js];
        for set_cookie in setters {
            for max_age in ["soon", "+0", "+3600", "", "-"] {
                for (expires, expected) in [
                    ("Thu, 01 Jan 2015 00:00:00 GMT", ""),
                    ("Fri, 01 Jan 2100 00:00:00 GMT", "sid=abc"),
                ] {
                    for attributes in [
                        format!("Max-Age={max_age}; Expires={expires}"),
                        format!("Expires={expires}; Max-Age={max_age}"),
                    ] {
                        let jar = CookieJar::new();
                        jar.set_cookie("sid=old", &url);
                        set_cookie(&jar, &format!("sid=abc; {attributes}"), &url);
                        assert_eq!(jar.get_cookie_header_same_site(&url), expected, "{attributes}");
                    }
                }
            }
        }
    }

    #[test]
    fn last_valid_max_age_takes_precedence() {
        let url = Url::parse("https://example.com/").unwrap();
        let setters: [fn(&CookieJar, &str, &Url); 2] = [CookieJar::set_cookie, CookieJar::set_cookie_from_js];
        for set_cookie in setters {
            for (attributes, expected) in [
                ("Max-Age=0; Max-Age=3600; Expires=Thu, 01 Jan 2015 00:00:00 GMT", "sid=abc"),
                ("Max-Age=3600; Max-Age=0; Expires=Fri, 01 Jan 2100 00:00:00 GMT", ""),
                ("Max-Age=3600; Max-Age=soon; Expires=Thu, 01 Jan 2015 00:00:00 GMT", "sid=abc"),
                ("Max-Age=0; Max-Age=+3600; Expires=Fri, 01 Jan 2100 00:00:00 GMT", ""),
            ] {
                let jar = CookieJar::new();
                set_cookie(&jar, &format!("sid=abc; {attributes}"), &url);
                assert_eq!(jar.get_cookie_header_same_site(&url), expected, "{attributes}");
            }
        }
    }

    #[test]
    fn test_same_name_cookies_with_different_paths_coexist() {
        // RFC 6265 §5.3: a cookie is identified by (name, domain, path). Two
        // cookies that share a name but differ in path are distinct and must
        // both be retained — storing by name alone clobbers the first.
        let jar = CookieJar::new();
        let set_url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("id=1; Path=/a", &set_url);
        jar.set_cookie("id=2; Path=/b", &set_url);

        let header_a = jar.get_cookie_header(&Url::parse("https://example.com/a/page").unwrap());
        let header_b = jar.get_cookie_header(&Url::parse("https://example.com/b/page").unwrap());
        assert!(header_a.contains("id=1"), "/a must see the Path=/a cookie, got: {header_a:?}");
        assert!(header_b.contains("id=2"), "/b must see the Path=/b cookie, got: {header_b:?}");
        assert!(!header_a.contains("id=2"), "Path=/b cookie leaked to /a: {header_a:?}");
        assert!(!header_b.contains("id=1"), "Path=/a cookie leaked to /b: {header_b:?}");
    }

    #[test]
    fn test_same_name_same_path_cookie_is_replaced() {
        // Same (name, path): the newer value replaces the older one — still
        // one entry, not two.
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/a/x").unwrap();
        jar.set_cookie("id=1; Path=/a", &url);
        jar.set_cookie("id=2; Path=/a", &url);
        let header = jar.get_cookie_header_same_site(&url);
        assert!(header.contains("id=2"), "newer value must win: {header:?}");
        assert!(!header.contains("id=1"), "old value must be replaced: {header:?}");
    }

    #[test]
    fn test_max_age_zero_deletes_only_matching_path() {
        // A Max-Age=0 Set-Cookie deletes the (name, path) it targets, leaving a
        // same-name cookie on a different path intact.
        let jar = CookieJar::new();
        let set_url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("id=1; Path=/a", &set_url);
        jar.set_cookie("id=2; Path=/b", &set_url);
        jar.set_cookie("id=x; Path=/a; Max-Age=0", &set_url);

        let header_a = jar.get_cookie_header(&Url::parse("https://example.com/a/page").unwrap());
        let header_b = jar.get_cookie_header(&Url::parse("https://example.com/b/page").unwrap());
        assert!(header_a.is_empty(), "Path=/a cookie should be deleted: {header_a:?}");
        assert!(header_b.contains("id=2"), "Path=/b cookie must survive: {header_b:?}");
    }

    #[test]
    fn test_max_age_sets_expiry() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("token=xyz; Max-Age=3600", &url);
        assert!(jar.get_cookie_header_same_site(&url).contains("token=xyz"));
    }

    #[test]
    fn test_expired_cookie_not_sent() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("old=current", &url);
        jar.set_cookie("old=gone; Expires=Thu, 01 Jan 2020 00:00:00 GMT", &url);
        assert!(jar.get_cookie_header_same_site(&url).is_empty());
        assert!(jar.get_all_cookies().is_empty());
    }

    #[test]
    fn test_expired_js_cookie_deletes_existing_cookie() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie_from_js("old=current", &url);
        jar.set_cookie_from_js(
            "old=gone; Expires=Thu, 01 Jan 2020 00:00:00 GMT",
            &url,
        );
        assert!(jar.get_all_cookies().is_empty());
    }

    #[test]
    fn test_samesite_parsed() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("strict_cookie=val; SameSite=Strict", &url);
        assert!(jar
            .get_cookie_header_same_site(&url)
            .contains("strict_cookie=val"));
    }

    #[test]
    fn test_clear_cookies() {
        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("a=1", &url);
        assert!(!jar.get_cookie_header_same_site(&url).is_empty());

        jar.clear();
        assert!(jar.get_cookie_header_same_site(&url).is_empty());
    }

    #[test]
    fn test_set_cookies_from_cdp_preserves_same_site_and_expires() {
        let jar = CookieJar::new();
        let future_expiry = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 3600;
        jar.set_cookies_from_cdp(vec![CookieInfo {
            name: "sid".to_string(),
            value: "abc".to_string(),
            domain: "example.com".to_string(),
            path: "/".to_string(),
            secure: true,
            http_only: true,
            same_site: "Strict".to_string(),
            expires: Some(future_expiry),
        }]);

        let cookies = jar.get_all_cookies();
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].same_site, "Strict");
        assert_eq!(cookies[0].expires, Some(future_expiry));
    }

    #[test]
    fn test_set_cookies_from_cdp_session_when_expires_none() {
        let jar = CookieJar::new();
        jar.set_cookies_from_cdp(vec![CookieInfo {
            name: "n".to_string(),
            value: "v".to_string(),
            domain: "example.com".to_string(),
            path: "/".to_string(),
            secure: false,
            http_only: false,
            same_site: String::new(),
            expires: None,
        }]);
        let cookies = jar.get_all_cookies();
        assert_eq!(cookies[0].expires, None);
        assert_eq!(cookies[0].same_site, DEFAULT_SAME_SITE);
    }

    #[test]
    fn test_set_cookies_from_cdp_minus_one_is_a_session_cookie() {
        let jar = CookieJar::new();
        jar.set_cookies_from_cdp(vec![CookieInfo {
            name: "n".to_string(),
            value: "v".to_string(),
            domain: "example.com".to_string(),
            path: "/".to_string(),
            secure: false,
            http_only: false,
            same_site: String::new(),
            expires: Some(-1),
        }]);
        let cookies = jar.get_all_cookies();
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].expires, None);
    }

    fn cdp(name: &str, value: &str, domain: &str, path: &str) -> CookieInfo {
        CookieInfo {
            name: name.to_string(),
            value: value.to_string(),
            domain: domain.to_string(),
            path: path.to_string(),
            secure: false,
            http_only: false,
            same_site: String::new(),
            expires: None,
        }
    }

    fn marker(jar: &CookieJar) -> Vec<CookieInfo> {
        jar.get_all_cookies().into_iter().filter(|c| c.name == "marker").collect()
    }

    #[test]
    fn test_cdp_domain_leading_dot_is_not_a_separate_cookie() {
        // The two entrances disagreed: CDP retained the dot, while Set-Cookie stripped it.
        let jar = CookieJar::new();
        let url = Url::parse("https://app.example.com/").unwrap();

        jar.set_cookies_from_cdp(vec![cdp("marker", "stale", ".example.com", "/")]);
        jar.set_cookie("marker=fresh; Domain=example.com; Path=/", &url);

        assert_eq!(marker(&jar).len(), 1, "one cookie, one entry, got: {:?}", marker(&jar));
        let header = jar.get_cookie_header(&url);
        assert_eq!(header.matches("marker=").count(), 1, "header: {header:?}");
        assert!(header.contains("marker=fresh"), "newer value must win: {header:?}");
    }

    #[test]
    fn test_cdp_stored_domain_field_carries_no_dot() {
        // The dotted spelling comes LAST. That is why an implementation which only
        // canonicalizes the map key and leaves `entry.domain` raw also fails here.
        let jar = CookieJar::new();
        jar.set_cookies_from_cdp(vec![cdp("marker", "one", "example.com", "/")]);
        jar.set_cookies_from_cdp(vec![cdp("marker", "two", ".EXAMPLE.com", "/")]);

        let all = marker(&jar);
        assert_eq!(all.len(), 1, "both spellings collapse, got: {all:?}");
        assert_eq!(all[0].domain, "example.com", "entry.domain is canonical, got: {:?}", all[0].domain);
        assert_eq!(all[0].value, "two", "newer value must win");
    }

    #[test]
    fn test_cdp_domain_leading_dot_repairs_a_persisted_store() {
        // load_from_file() imports through here, so an old store must not resurrect the
        // duplicate.
        let jar = CookieJar::new();
        jar.set_cookies_from_cdp(vec![
            cdp("marker", "one", ".example.com", "/"),
            cdp("marker", "two", "example.com", "/"),
        ]);
        assert_eq!(marker(&jar).len(), 1, "got: {:?}", marker(&jar));
    }

    #[test]
    fn test_cdp_zero_expiry_deletes_across_domain_spellings() {
        // The insert canonicalizes the key, so every delete path has to canonicalize its
        // lookup too. Otherwise the cookie becomes unreachable and keeps going out.
        for (stored, deleted) in [
            ("Example.COM", "Example.COM"),
            (".example.com", "example.com"),
            ("example.com", ".EXAMPLE.com"),
        ] {
            let jar = CookieJar::new();
            jar.set_cookies_from_cdp(vec![cdp("marker", "current", stored, "/")]);
            let mut gone = cdp("marker", "", deleted, "/");
            gone.expires = Some(0);
            jar.set_cookies_from_cdp(vec![gone]);
            assert!(marker(&jar).is_empty(), "stored {stored:?}, deleted {deleted:?}: {:?}", marker(&jar));
        }
    }

    #[test]
    fn test_delete_cookie_canonicalizes_its_lookup() {
        for spelling in ["Example.COM", ".example.com", "example.com"] {
            let jar = CookieJar::new();
            jar.set_cookies_from_cdp(vec![cdp("marker", "current", "Example.COM", "/")]);
            jar.delete_cookie("marker", spelling);
            assert!(marker(&jar).is_empty(), "delete_cookie({spelling:?}): {:?}", marker(&jar));

            let jar = CookieJar::new();
            jar.set_cookies_from_cdp(vec![cdp("marker", "current", "Example.COM", "/")]);
            jar.delete_cookies_filtered("marker", spelling, Some("/"));
            assert!(marker(&jar).is_empty(), "delete_cookies_filtered({spelling:?}): {:?}", marker(&jar));
        }
    }

    #[test]
    fn test_set_cookies_from_cdp_zero_expiry_deletes_matching_cookie() {
        let jar = CookieJar::new();
        jar.set_cookies_from_cdp(vec![CookieInfo {
            name: "sid".to_string(),
            value: "current".to_string(),
            domain: ".example.com".to_string(),
            path: "/account".to_string(),
            secure: false,
            http_only: false,
            same_site: String::new(),
            expires: None,
        }]);
        jar.set_cookies_from_cdp(vec![CookieInfo {
            name: "sid".to_string(),
            value: String::new(),
            domain: "example.com".to_string(),
            path: "/account".to_string(),
            secure: false,
            http_only: false,
            same_site: String::new(),
            expires: Some(0),
        }]);
        assert!(jar.get_all_cookies().is_empty());
    }

    #[test]
    fn test_delete_cookies_filtered_path_mismatch_preserves_cookie() {
        let jar = CookieJar::new();
        jar.set_cookies_from_cdp(vec![CookieInfo {
            name: "sid".to_string(),
            value: "v".to_string(),
            domain: "example.com".to_string(),
            path: "/admin".to_string(),
            secure: false,
            http_only: false,
            same_site: String::new(),
            expires: None,
        }]);
        jar.delete_cookies_filtered("sid", "example.com", Some("/other"));
        assert_eq!(jar.get_all_cookies().len(), 1);

        jar.delete_cookies_filtered("sid", "example.com", Some("/admin"));
        assert!(jar.get_all_cookies().is_empty());
    }

    #[test]
    fn test_delete_cookies_filtered_no_path_deletes_regardless() {
        let jar = CookieJar::new();
        jar.set_cookies_from_cdp(vec![CookieInfo {
            name: "sid".to_string(),
            value: "v".to_string(),
            domain: "example.com".to_string(),
            path: "/admin".to_string(),
            secure: false,
            http_only: false,
            same_site: String::new(),
            expires: None,
        }]);
        jar.delete_cookies_filtered("sid", "example.com", None);
        assert!(jar.get_all_cookies().is_empty());
    }

    #[test]
    fn test_set_cookies_from_cdp_expired_does_not_persist() {
        let jar = CookieJar::new();
        jar.set_cookies_from_cdp(vec![CookieInfo {
            name: "old".to_string(),
            value: "current".to_string(),
            domain: "example.com".to_string(),
            path: "/".to_string(),
            secure: false,
            http_only: false,
            same_site: String::new(),
            expires: None,
        }]);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        jar.set_cookies_from_cdp(vec![CookieInfo {
            name: "old".to_string(),
            value: "v".to_string(),
            domain: "example.com".to_string(),
            path: "/".to_string(),
            secure: false,
            http_only: false,
            same_site: String::new(),
            expires: Some(now - 1),
        }]);
        assert!(jar.get_all_cookies().is_empty());
    }
    #[test]
    fn test_save_load_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("cookies.json");

        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("session=abc123; Domain=example.com; Path=/", &url);
        jar.set_cookie("token=xyz; Secure; HttpOnly", &url);

        jar.save_to_file(&path).unwrap();
        assert!(path.exists());

        let jar2 = CookieJar::new();
        let count = jar2.load_from_file(&path).unwrap();
        assert_eq!(count, 2);

        let header = jar2.get_cookie_header_same_site(&url);
        assert!(header.contains("session=abc123"));
        assert!(header.contains("token=xyz"));
    }

    #[test]
    fn save_to_file_reports_an_uncreatable_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let blocker = tmp.path().join("not-a-dir");
        std::fs::write(&blocker, "x").unwrap();

        let jar = CookieJar::new();
        let url = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("session=abc123; Path=/", &url);

        let result = jar.save_to_file(&blocker.join("profile").join("cookies.json"));
        assert!(result.is_err(), "a save that cannot create its directory must fail");
        assert!(!blocker.join("profile").exists());
    }

    #[cfg(unix)]
    mod private_storage {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        fn mode(path: &std::path::Path) -> u32 {
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        }

        fn jar_with_session() -> CookieJar {
            let jar = CookieJar::new();
            let url = Url::parse("https://example.com/").unwrap();
            jar.set_cookie("session=abc123; Path=/", &url);
            jar
        }

        #[test]
        fn creates_directories_0700_and_file_0600() {
            let tmp = tempfile::tempdir().unwrap();
            let profile = tmp.path().join("profile");
            let path = profile.join("nested").join("cookies.json");

            jar_with_session().save_to_file(&path).unwrap();

            assert_eq!(mode(&profile), 0o700);
            assert_eq!(mode(&profile.join("nested")), 0o700);
            assert_eq!(mode(&path), 0o600);
        }

        #[test]
        fn leaves_an_existing_directory_mode_alone() {
            let tmp = tempfile::tempdir().unwrap();
            let profile = tmp.path().join("profile");
            std::fs::create_dir(&profile).unwrap();
            std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o750)).unwrap();

            jar_with_session()
                .save_to_file(&profile.join("cookies.json"))
                .unwrap();

            assert_eq!(mode(&profile), 0o750);
        }

        #[test]
        fn tightens_a_cookie_file_left_world_readable() {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("cookies.json");
            std::fs::write(&path, "[]").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

            jar_with_session().save_to_file(&path).unwrap();

            assert_eq!(mode(&path), 0o600);
        }
    }

    #[test]
    fn test_load_nonexistent_file_returns_zero() {
        let jar = CookieJar::new();
        let count = jar
            .load_from_file(std::path::Path::new("/nonexistent/cookies.json"))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn test_domain_matches_subdomain_without_leading_dot() {
        let jar = CookieJar::new();
        jar.set_cookies_from_cdp(vec![CookieInfo {
            name: "session".to_string(),
            value: "abc".to_string(),
            domain: "xiaohongshu.com".to_string(),
            path: "/".to_string(),
            secure: false,
            http_only: true,
            same_site: String::new(),
            expires: None,
        }]);
        let url = Url::parse("https://www.xiaohongshu.com/explore").unwrap();
        let header = jar.get_cookie_header(&url);
        assert!(header.contains("session=abc"), "Cookie header was: '{}'", header);
    }

    #[test]
    fn test_cookie_from_file_load_then_send_in_request() {
        // Simulate what happens: load cookies from file → navigate → cookie should be in request
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("cookies.json");
        
        // Write cookies like we exported from Chrome
        let cookies = serde_json::json!([
            {"name": "a1", "value": "testval", "domain": "xiaohongshu.com", "path": "/", "secure": false, "httpOnly": false},
            {"name": "web_session", "value": "sess123", "domain": "xiaohongshu.com", "path": "/", "secure": false, "httpOnly": true},
        ]);
        std::fs::write(&path, serde_json::to_string(&cookies).unwrap()).unwrap();
        
        let jar = CookieJar::new();
        let count = jar.load_from_file(&path).unwrap();
        assert_eq!(count, 2, "Should load 2 cookies");
        
        let url = Url::parse("https://www.xiaohongshu.com/explore").unwrap();
        let header = jar.get_cookie_header_same_site(&url);
        assert!(header.contains("a1=testval"), "Missing a1 in: '{}'", header);
        assert!(header.contains("web_session=sess123"), "Missing web_session in: '{}'", header);
    }

    #[test]
    fn attacker_response_cannot_set_unrelated_victim_domain_cookie() {
        // GHSA-f22c-8v6q-v6h6: a response from attacker.test must not be able to
        // plant a cookie scoped to victim.test.
        let jar = CookieJar::new();
        let attacker = Url::parse("http://attacker.test/").unwrap();
        jar.set_cookie("sid=attacker; Domain=victim.test; Path=/", &attacker);

        let victim = Url::parse("http://victim.test/account").unwrap();
        assert!(
            !jar.get_cookie_header_same_site(&victim)
                .contains("sid=attacker"),
            "cross-domain cookie leaked to victim: {}",
            jar.get_cookie_header_same_site(&victim)
        );
        // An invalid Domain attribute rejects the cookie rather than silently
        // changing its scope.
        assert!(!jar
            .get_cookie_header_same_site(&attacker)
            .contains("sid=attacker"));
    }

    #[test]
    fn expires_with_out_of_range_fields_is_rejected_quickly() {
        // A hostile Set-Cookie can name any year. The parser must bound the
        // field before it walks the calendar year by year.
        let started = std::time::Instant::now();
        assert!(parse_http_date("Thu, 01 Jan 99999999999 00:00:00 GMT").is_err());
        assert!(parse_http_date("Thu, 00 Jan 2030 00:00:00 GMT").is_err());
        assert!(parse_http_date("Thu, 32 Jan 2030 00:00:00 GMT").is_err());
        assert!(parse_http_date("Thu, 01 Jan 2030 24:00:00 GMT").is_err());
        assert!(parse_http_date("Thu, 01 Jan 2030 00:60:00 GMT").is_err());
        assert!(parse_http_date("Thu, 01 Jan 2030 00:00:60 GMT").is_err());
        assert!(parse_http_date("Thu, 01 Jan 1600 00:00:00 GMT").is_err());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "rejecting a bad date must not cost a calendar walk"
        );
        assert!(parse_http_date("Thu, 01 Jan 2030 00:00:00 GMT").is_ok());
        assert!(parse_http_date("Thu, 01-Jan-2030 23:59:59 GMT").is_ok());

        // Through the public path the cookie degrades to a session cookie.
        let jar = CookieJar::new();
        let url = Url::parse("http://example.test/").unwrap();
        jar.set_cookie("sid=abc; Expires=Thu, 01 Jan 99999999999 00:00:00 GMT", &url);
        assert!(jar.get_cookie_header_same_site(&url).contains("sid=abc"));
    }

    #[test]
    fn ip_address_origin_cannot_set_a_cookie_for_a_numeric_suffix() {
        // RFC 6265 5.1.3: an IP address domain-matches only itself. Dotted
        // suffix matching would let a server at 192.168.1.100 plant a cookie
        // that is then sent to 10.168.1.100.
        let jar = CookieJar::new();
        let server = Url::parse("http://192.168.1.100/").unwrap();
        jar.set_cookie("sid=planted; Domain=168.1.100; Path=/", &server);
        let victim = Url::parse("http://10.168.1.100/").unwrap();
        assert!(
            !jar.get_cookie_header_same_site(&victim).contains("sid=planted"),
            "cookie leaked to an unrelated address: {}",
            jar.get_cookie_header_same_site(&victim)
        );
        assert!(
            !jar.get_cookie_header_same_site(&server).contains("sid=planted"),
            "an invalid Domain attribute rejects the cookie"
        );

        // The address itself is a valid Domain attribute and stays host-only.
        jar.set_cookie("sid=own; Domain=192.168.1.100; Path=/", &server);
        assert!(jar.get_cookie_header_same_site(&server).contains("sid=own"));
        assert!(!jar.get_cookie_header_same_site(&victim).contains("sid=own"));
    }

    #[test]
    fn domain_matches_never_suffix_matches_an_ip_address() {
        assert!(domain_matches("192.168.1.100", "192.168.1.100"));
        assert!(!domain_matches("10.168.1.100", "168.1.100"));
        assert!(!domain_matches("10.168.1.100", ".168.1.100"));
        assert!(!domain_matches("[::ffff:10.0.0.1]", "0.0.1"));
        // Names keep working as before.
        assert!(domain_matches("sub.example.com", "example.com"));
    }

    #[test]
    fn document_cookie_cannot_set_unrelated_victim_domain_cookie() {
        let jar = CookieJar::new();
        let attacker = Url::parse("http://attacker.test/").unwrap();
        jar.set_cookie_from_js("js_sid=attacker; Domain=victim.test; Path=/", &attacker);

        let victim = Url::parse("http://victim.test/account").unwrap();
        assert!(
            !jar.get_cookie_header_same_site(&victim)
                .contains("js_sid=attacker"),
            "cross-domain JS cookie leaked to victim: {}",
            jar.get_cookie_header_same_site(&victim)
        );
    }

    #[test]
    fn public_suffix_domain_attribute_is_ignored() {
        let jar = CookieJar::new();
        let url = Url::parse("http://www.example.com/").unwrap();
        jar.set_cookie("bad=1; Domain=com; Path=/", &url);
        // "com" is a public suffix; the cookie must not be scoped to it.
        let other = Url::parse("http://other.com/").unwrap();
        assert!(!jar.get_cookie_header_same_site(&other).contains("bad=1"));
    }

    #[test]
    fn multi_label_and_private_public_suffixes_are_rejected() {
        for (origin, suffix, sibling) in [
            (
                "https://a.example.co.uk/",
                "co.uk",
                "https://b.example.co.uk/",
            ),
            (
                "https://alice.github.io/",
                "github.io",
                "https://bob.github.io/",
            ),
        ] {
            let jar = CookieJar::new();
            jar.set_cookie(
                &format!("sid=secret; Domain={suffix}; Path=/; Secure"),
                &Url::parse(origin).unwrap(),
            );
            assert!(jar
                .get_cookie_header_same_site(&Url::parse(origin).unwrap())
                .is_empty());
            assert!(jar
                .get_cookie_header_same_site(&Url::parse(sibling).unwrap())
                .is_empty());
        }

        let jar = CookieJar::new();
        let public_suffix_host = Url::parse("https://github.io/").unwrap();
        jar.set_cookie(
            "sid=secret; Domain=github.io; Path=/; Secure",
            &public_suffix_host,
        );
        assert!(jar
            .get_cookie_header_same_site(&public_suffix_host)
            .contains("sid=secret"));
        assert!(jar
            .get_cookie_header_same_site(&Url::parse("https://sub.github.io/").unwrap())
            .is_empty());
    }

    #[test]
    fn imported_public_suffix_cookies_are_host_only() {
        for domain in ["httpbin.org", ".httpbin.org", "com", ".co.uk"] {
            let jar = CookieJar::new();
            jar.set_cookies_from_cdp(vec![CookieInfo {
                name: "session".into(), value: "restored".into(), domain: domain.into(),
                path: "/".into(), secure: true, http_only: true,
                same_site: "Lax".into(), expires: None,
            }]);
            let host = canonical_domain(domain);
            let cookies = jar.get_all_cookies();
            assert_eq!(cookies.len(), 1, "trusted cookie import for {domain}");
            assert_eq!(cookies[0].domain, host);
            assert!(jar.get_cookie_header_same_site(&Url::parse(&format!("https://{host}/")).unwrap()).contains("session=restored"));
            assert!(jar.get_cookie_header_same_site(&Url::parse(&format!("https://sub.{host}/")).unwrap()).is_empty(), "public suffix import must not reach subdomains: {domain}");
            let profile = tempfile::tempdir().unwrap();
            let file = profile.path().join("cookies.json");
            jar.save_to_file(&file).unwrap();
            let reloaded = CookieJar::new();
            assert_eq!(reloaded.load_from_file(&file).unwrap(), 1);
            assert!(reloaded.get_cookie_header_same_site(&Url::parse(&format!("https://{host}/")).unwrap()).contains("session=restored"));
            assert!(reloaded.get_cookie_header_same_site(&Url::parse(&format!("https://sub.{host}/")).unwrap()).is_empty());
        }
    }

    #[test]
    fn imported_public_suffix_host_prefixes_preserve_scope_after_reload() {
        for (domain, secure, path, accepted) in [
            ("httpbin.org", true, "/", true),
            (".httpbin.org", true, "/", false),
            ("httpbin.org", false, "/", false),
            ("httpbin.org", true, "/admin", false),
        ] {
            let jar = CookieJar::new();
            jar.set_cookies_from_cdp(vec![CookieInfo {
                name: "__Host-session".into(), value: "restored".into(), domain: domain.into(),
                path: path.into(), secure, http_only: true,
                same_site: "Lax".into(), expires: None,
            }]);
            assert_eq!(!jar.get_all_cookies().is_empty(), accepted, "{domain} secure={secure} path={path}");
            let profile = tempfile::tempdir().unwrap();
            let file = profile.path().join("cookies.json");
            jar.save_to_file(&file).unwrap();
            let reloaded = CookieJar::new();
            assert_eq!(reloaded.load_from_file(&file).unwrap(), usize::from(accepted));
            assert_eq!(reloaded.get_cookie_header_same_site(&Url::parse("https://httpbin.org/").unwrap()).contains("__Host-session=restored"), accepted);
            assert!(reloaded.get_cookie_header_same_site(&Url::parse("https://sub.httpbin.org/").unwrap()).is_empty());
        }
    }

    #[test]
    fn insecure_origin_cannot_set_or_overwrite_secure_cookie() {
        let jar = CookieJar::new();
        let https = Url::parse("https://example.com/").unwrap();
        let http = Url::parse("http://example.com/").unwrap();

        jar.set_cookie("sid=secure; Secure; Path=/", &https);
        jar.set_cookie("sid=attacker; Path=/", &http);
        assert_eq!(jar.get_cookie_header_same_site(&https), "sid=secure");

        jar.set_cookie("new=attacker; Secure; Path=/", &http);
        assert!(!jar.get_cookie_header_same_site(&https).contains("new="));
    }

    #[test]
    fn host_only_scope_survives_save_and_load() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("cookies.json");
        let jar = CookieJar::new();
        let host = Url::parse("https://www.example.com/").unwrap();
        jar.set_cookie("sid=host-only; Secure; Path=/", &host);
        jar.save_to_file(&path).unwrap();

        let loaded = CookieJar::new();
        loaded.load_from_file(&path).unwrap();
        assert!(loaded
            .get_cookie_header_same_site(&host)
            .contains("sid=host-only"));
        assert!(loaded
            .get_cookie_header_same_site(&Url::parse("https://sub.www.example.com/").unwrap())
            .is_empty());
    }

    #[test]
    fn same_site_is_enforced_for_subresources() {
        let jar = CookieJar::new();
        let target = Url::parse("https://api.example.com/data").unwrap();
        jar.set_cookie(
            "strict=1; Domain=example.com; SameSite=Strict; Secure",
            &target,
        );
        jar.set_cookie("lax=1; Domain=example.com; SameSite=Lax; Secure", &target);
        jar.set_cookie("none=1; Domain=example.com; SameSite=None; Secure", &target);

        let same_site_source = Url::parse("https://www.example.com/page").unwrap();
        assert!(same_site(&same_site_source, &target));
        let same_site_header = jar.get_cookie_header_in_context(&target, SameSiteContext::SameSite);
        assert!(same_site_header.contains("strict=1"));
        assert!(same_site_header.contains("lax=1"));
        assert!(same_site_header.contains("none=1"));

        let cross_site_source = Url::parse("https://attacker.test/page").unwrap();
        assert!(!same_site(&cross_site_source, &target));
        let subresource = jar.get_cookie_header_in_context(&target, SameSiteContext::CrossSite);
        assert_eq!(subresource, "none=1");

        let top_level =
            jar.get_cookie_header_in_context(&target, SameSiteContext::CrossSiteTopLevelSafe);
        assert!(!top_level.contains("strict=1"));
        assert!(top_level.contains("lax=1"));
        assert!(top_level.contains("none=1"));
    }

    #[test]
    fn same_site_none_requires_secure() {
        let jar = CookieJar::new();
        let target = Url::parse("https://example.com/").unwrap();
        jar.set_cookie("insecure=1; SameSite=None", &target);
        jar.set_cookie("secure=1; SameSite=None; Secure", &target);
        assert_eq!(
            jar.get_cookie_header_in_context(&target, SameSiteContext::CrossSite),
            "secure=1"
        );
    }

    #[test]
    fn host_prefix_cookies_must_be_secure_host_only_and_root_path() {
        // RFC 6265bis 4.1.3 / Chrome: __Host- promises host-only isolation,
        // so a subdomain must not be able to plant one with a Domain scope.
        let jar = CookieJar::new();
        let sub = Url::parse("https://sub.example.test/").unwrap();
        let parent = Url::parse("https://example.test/").unwrap();
        jar.set_cookie("__Host-session=evil; Domain=example.test; Secure; Path=/", &sub);
        jar.set_cookie("__Host-a=1; Secure; Path=/admin", &sub);
        jar.set_cookie("__Host-b=1; Path=/", &sub);
        jar.set_cookie_from_js("__Host-c=1; Secure; Domain=example.test", &sub);
        jar.set_cookies_from_cdp_with_scope([(
            CookieInfo {
                name: "__Host-d".into(),
                value: "1".into(),
                domain: "example.test".into(),
                path: "/".into(),
                secure: true,
                http_only: false,
                same_site: String::new(),
                expires: None,
            },
            false,
        )]);
        for url in [&sub, &parent] {
            let header = jar.get_cookie_header_same_site(url);
            assert!(!header.contains("__Host-"), "{}: {header}", url);
        }

        // The compliant form is stored, host-only, and the prefix match is
        // case-insensitive like Chrome's.
        jar.set_cookie("__Host-ok=1; Secure; Path=/", &sub);
        jar.set_cookie("__host-ci=1; Secure; Path=/", &sub);
        jar.set_cookie_from_js("__Host-js=1; Secure; Path=/", &sub);
        let header = jar.get_cookie_header_same_site(&sub);
        assert!(header.contains("__Host-ok=1"), "{header}");
        assert!(header.contains("__host-ci=1"), "{header}");
        assert!(header.contains("__Host-js=1"), "{header}");
        let other = Url::parse("https://other.sub.example.test/").unwrap();
        assert!(!jar.get_cookie_header_same_site(&other).contains("__Host-"));
    }

    #[test]
    fn secure_prefix_cookies_require_the_secure_attribute() {
        let jar = CookieJar::new();
        let origin = Url::parse("https://example.test/").unwrap();
        jar.set_cookie("__Secure-token=plain", &origin);
        jar.set_cookie_from_js("__Secure-js=plain", &origin);
        jar.set_cookies_from_cdp_with_scope([(
            CookieInfo {
                name: "__Secure-cdp".into(),
                value: "plain".into(),
                domain: "example.test".into(),
                path: "/".into(),
                secure: false,
                http_only: false,
                same_site: String::new(),
                expires: None,
            },
            true,
        )]);
        assert!(!jar.get_cookie_header_same_site(&origin).contains("__Secure-"));

        jar.set_cookie("__Secure-token=ok; Secure", &origin);
        assert!(jar.get_cookie_header_same_site(&origin).contains("__Secure-token=ok"));
    }

    #[test]
    fn a_poisoned_jar_lock_does_not_take_down_later_cookie_operations() {
        // One panic while holding the lock (any thread, any cause) used to
        // turn every later cookie call in the process into a panic.
        let jar = std::sync::Arc::new(CookieJar::new());
        let url = Url::parse("http://example.test/").unwrap();
        jar.set_cookie("before=1", &url);
        let poisoner = jar.clone();
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.cookies.write().unwrap();
            panic!("poison the jar lock while holding it");
        })
        .join();
        assert!(jar.cookies.is_poisoned());
        jar.set_cookie("after=2", &url);
        let header = jar.get_cookie_header_same_site(&url);
        assert!(header.contains("before=1") && header.contains("after=2"), "{header}");
    }

    #[test]
    fn host_only_cookie_not_sent_to_subdomain() {
        let jar = CookieJar::new();
        let www = Url::parse("http://www.example.com/").unwrap();
        jar.set_cookie("hostonly=1; Path=/", &www); // no Domain attribute -> host-only

        assert!(jar.get_cookie_header_same_site(&www).contains("hostonly=1"));
        let sub = Url::parse("http://sub.www.example.com/").unwrap();
        assert!(
            !jar.get_cookie_header_same_site(&sub).contains("hostonly=1"),
            "host-only cookie leaked to subdomain: {}",
            jar.get_cookie_header_same_site(&sub)
        );
    }

    #[test]
    fn valid_subdomain_can_set_parent_domain_cookie() {
        // A subdomain setting Domain=<parent> (a legitimate parent) still works.
        let jar = CookieJar::new();
        let www = Url::parse("http://www.example.com/").unwrap();
        jar.set_cookie("token=1; Domain=example.com; Path=/", &www);

        let apex = Url::parse("http://example.com/").unwrap();
        assert!(jar.get_cookie_header_same_site(&apex).contains("token=1"));
        let api = Url::parse("http://api.example.com/").unwrap();
        assert!(jar.get_cookie_header_same_site(&api).contains("token=1"));
    }

    #[test]
    fn cookie_path_requires_slash_boundary() {
        // RFC 6265 5.1.4: a Path=/admin cookie must NOT be sent to a sibling
        // path like /administrator that merely shares the string prefix. It is
        // sent to /admin, /admin/, and /admin/x.
        let jar = CookieJar::new();
        let admin = Url::parse("https://example.com/admin").unwrap();
        jar.set_cookie("sess=1; Path=/admin", &admin);

        let sibling = Url::parse("https://example.com/administrator").unwrap();
        assert!(
            !jar.get_cookie_header_same_site(&sibling).contains("sess=1"),
            "cookie leaked to sibling path /administrator: {}",
            jar.get_cookie_header_same_site(&sibling)
        );

        assert!(jar.get_cookie_header_same_site(&admin).contains("sess=1"));
        let exact_slash = Url::parse("https://example.com/admin/").unwrap();
        assert!(jar
            .get_cookie_header_same_site(&exact_slash)
            .contains("sess=1"));
        let sub = Url::parse("https://example.com/admin/panel").unwrap();
        assert!(jar.get_cookie_header_same_site(&sub).contains("sess=1"));
    }

    #[test]
    fn default_cookie_path_is_request_directory() {
        // RFC 6265 5.1.4 default-path: up to (not including) the right-most '/'.
        assert_eq!(default_cookie_path("/app/login"), "/app");
        assert_eq!(default_cookie_path("/app/"), "/app");
        assert_eq!(default_cookie_path("/a/b/c"), "/a/b");
        // No more than one '/', empty, or non-absolute -> "/".
        assert_eq!(default_cookie_path("/foo"), "/");
        assert_eq!(default_cookie_path("/"), "/");
        assert_eq!(default_cookie_path(""), "/");
        assert_eq!(default_cookie_path("relative"), "/");
    }

    #[test]
    fn cookie_without_path_defaults_to_directory_not_full_path() {
        // A Set-Cookie with no Path attribute on /app/login must scope to /app
        // (RFC 6265 5.1.4), so the session survives navigation to /app/dashboard.
        // Before this fix it was scoped to the full path /app/login and vanished
        // on the next page, appearing as a silent logout.
        let jar = CookieJar::new();
        let login = Url::parse("https://example.com/app/login").unwrap();
        jar.set_cookie("sid=abc", &login);

        let dashboard = Url::parse("https://example.com/app/dashboard").unwrap();
        assert!(
            jar.get_cookie_header_same_site(&dashboard)
                .contains("sid=abc"),
            "session cookie was not sent to a sibling path under the same directory: {}",
            jar.get_cookie_header_same_site(&dashboard)
        );
        // Still sent at the directory root and the original path.
        let app_root = Url::parse("https://example.com/app/").unwrap();
        assert!(jar
            .get_cookie_header_same_site(&app_root)
            .contains("sid=abc"));
        assert!(jar.get_cookie_header_same_site(&login).contains("sid=abc"));

        // But not to an unrelated top-level path outside the directory.
        let other = Url::parse("https://example.com/other").unwrap();
        assert!(
            !jar.get_cookie_header_same_site(&other).contains("sid=abc"),
            "cookie leaked outside its default-path directory"
        );
    }

    #[test]
    fn js_cookie_without_path_also_defaults_to_directory() {
        // document.cookie set on /shop/cart with no path must reach /shop/checkout.
        let jar = CookieJar::new();
        let cart = Url::parse("https://example.com/shop/cart").unwrap();
        jar.set_cookie_from_js("cart=xyz", &cart);
        let checkout = Url::parse("https://example.com/shop/checkout").unwrap();
        assert!(
            jar.get_js_visible_cookies(&checkout).contains("cart=xyz"),
            "JS cookie not visible at sibling path: {}",
            jar.get_js_visible_cookies(&checkout)
        );
    }
}
