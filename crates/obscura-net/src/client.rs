use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use std::net::{IpAddr, SocketAddr};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, USER_AGENT};
use reqwest::redirect::Policy;
use reqwest::{Client, Method};
use tokio::sync::{RwLock, watch};
use url::Url;

use crate::cookies::{same_site, CookieJar, SameSiteContext};
use crate::interceptor::{InterceptAction, RequestInterceptor};

fn configured_root_paths() -> Vec<std::path::PathBuf> {
    let mut paths = Vec::new();
    if let Some(path) = std::env::var_os("SSL_CERT_FILE").filter(|path| !path.is_empty()) {
        paths.push(path.into());
    }
    if let Some(directory) = std::env::var_os("SSL_CERT_DIR").filter(|path| !path.is_empty()) {
        match std::fs::read_dir(directory) {
            Ok(entries) => {
                paths.extend(entries.filter_map(|entry| entry.ok().map(|entry| entry.path())));
            }
            Err(error) => {
                tracing::warn!(%error, "failed to read SSL_CERT_DIR");
            }
        }
    }
    paths.sort();
    paths
}

fn configured_root_certificates() -> &'static [reqwest::Certificate] {
    static ROOTS: OnceLock<Vec<reqwest::Certificate>> = OnceLock::new();

    ROOTS.get_or_init(|| {
        let mut certificates = Vec::new();
        for path in configured_root_paths() {
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "failed to read CA certificate file");
                    continue;
                }
            };
            match reqwest::Certificate::from_pem_bundle(&bytes) {
                Ok(mut bundle) if !bundle.is_empty() => certificates.append(&mut bundle),
                _ => match reqwest::Certificate::from_der(&bytes) {
                    Ok(certificate) => certificates.push(certificate),
                    Err(error) => {
                        tracing::warn!(%error, path = %path.display(), "failed to parse CA certificate file");
                    }
                },
            }
        }
        certificates
    })
}

/// Whether SSL_CERT_FILE / SSL_CERT_DIR request a custom TLS trust store. A
/// variable that is set but empty (e.g. `SSL_CERT_FILE=""`, a common shell
/// accident) is treated as unset, matching the `!is_empty()` filter in
/// `configured_root_paths` above. The stealth client (wreq) relies on this:
/// supplying a store to `tls_cert_store` REPLACES the bundled webpki roots, so
/// an empty value would otherwise build a near-empty store and break all HTTPS.
///
/// The only non-test caller is the stealth (wreq) client, so a plain build
/// without the `stealth` feature sees it as unused.
#[cfg_attr(not(feature = "stealth"), allow(dead_code))]
pub(crate) fn custom_cert_store_requested(
    cert_file: Option<&std::ffi::OsStr>,
    cert_dir: Option<&std::ffi::OsStr>,
) -> bool {
    cert_file.is_some_and(|v| !v.is_empty()) || cert_dir.is_some_and(|v| !v.is_empty())
}

fn is_supported_proxy_scheme(scheme: &str) -> bool {
    matches!(
        scheme,
        "http" | "https" | "socks5" | "socks5h" | "socks4" | "socks4a"
    )
}

fn parse_proxy_url(proxy: &str) -> Result<Url, ObscuraNetError> {
    let proxy = proxy.trim();
    let mut url = match Url::parse(proxy) {
        Ok(url) if is_supported_proxy_scheme(url.scheme()) => Ok(url),
        _ if !proxy.contains("://") => Url::parse(&format!("http://{proxy}")),
        result => result,
    }
    .map_err(|_| ObscuraNetError::InvalidProxy("expected a proxy host and optional port"))?;
    if !is_supported_proxy_scheme(url.scheme()) {
        return Err(ObscuraNetError::InvalidProxy("expected an HTTP, HTTPS, or SOCKS proxy"));
    }
    if url.host().is_none() {
        return Err(ObscuraNetError::InvalidProxy("missing proxy host"));
    }
    if url.scheme().starts_with("socks") && url.port().is_none() {
        url.set_port(Some(1080))
            .map_err(|_| ObscuraNetError::InvalidProxy("invalid SOCKS proxy port"))?;
    }
    // Proxy::all only parses a URL. Its matcher can still discard it later.
    let matcher = hyper_util::client::proxy::matcher::Matcher::builder()
        .all(url.as_str())
        .build();
    let destination = "http://example.invalid/".parse().expect("valid HTTP URI");
    if matcher.intercept(&destination).is_none() {
        return Err(ObscuraNetError::InvalidProxy("rejected by the HTTP proxy matcher"));
    }
    Ok(url)
}

fn reqwest_proxy_from_url(url: &Url) -> Result<reqwest::Proxy, ObscuraNetError> {
    reqwest::Proxy::all(url.as_str())
        .map_err(|_| ObscuraNetError::InvalidProxy("rejected by the HTTP transport"))
}

/// Install an explicit proxy without allowing a malformed rule to become a direct connection.
pub fn reqwest_proxy(proxy: &str) -> Result<reqwest::Proxy, ObscuraNetError> {
    reqwest_proxy_from_url(&parse_proxy_url(proxy)?)
}

#[cfg(feature = "stealth")]
pub(crate) fn stealth_proxy(proxy: &str) -> Result<wreq::Proxy, ObscuraNetError> {
    stealth_proxy_from_url(&parse_proxy_url(proxy)?)
}

#[cfg(feature = "stealth")]
fn stealth_proxy_from_url(url: &Url) -> Result<wreq::Proxy, ObscuraNetError> {
    wreq::Proxy::all(url.as_str())
        .map_err(|_| ObscuraNetError::InvalidProxy("rejected by the stealth transport"))
}

/// Reject invalid explicit proxy configuration before starting a client or server.
pub fn validate_proxy_url(proxy: &str) -> Result<(), ObscuraNetError> {
    let url = parse_proxy_url(proxy)?;
    reqwest_proxy_from_url(&url)?;
    #[cfg(feature = "stealth")]
    {
        stealth_proxy_from_url(&url)?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Response {
    pub url: Url,
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
    pub redirected_from: Vec<Url>,
}

impl Response {
    /// Decode the body as text, honoring the response charset.
    ///
    /// Uses the HTTP `Content-Type` header's `charset=` parameter, then for
    /// HTML responses falls back to sniffing `<meta charset>` in the first
    /// 1KB, then UTF-8. Mirrors browser behaviour per the HTML5 spec.
    pub fn text(&self) -> String {
        if self.is_html() {
            crate::encoding::decode_response(&self.body, self.content_type())
        } else {
            crate::encoding::decode_non_html(&self.body, self.content_type())
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_lowercase()).map(|s| s.as_str())
    }

    pub fn content_type(&self) -> Option<&str> {
        self.header("content-type")
    }

    pub fn is_html(&self) -> bool {
        self.content_type()
            .map(|ct| ct.contains("text/html"))
            .unwrap_or(false)
    }
}

/// Fold one response header line into the collected header map.
///
/// A plain `HashMap` insert keeps only the *last* value when a response repeats
/// a header name (`Link`, `Via`, `WWW-Authenticate`, ...), silently dropping the
/// earlier lines. Per RFC 9110 §5.3 duplicate field lines of the same name may
/// be combined into one comma-separated value without changing semantics.
/// `Set-Cookie` is the exception (RFC 6265 forbids folding it): it is captured
/// individually by the cookie jar via `get_all`, so the map keeps it only as a
/// presence signal and last-wins there is fine.
pub(crate) fn merge_response_header(map: &mut HashMap<String, String>, name: String, value: String) {
    if name == "set-cookie" {
        map.insert(name, value);
        return;
    }
    map.entry(name)
        .and_modify(|existing| {
            existing.push_str(", ");
            existing.push_str(&value);
        })
        .or_insert(value);
}

#[derive(Debug, Clone)]
pub struct RequestInfo {
    pub url: Url,
    pub method: String,
    pub headers: HashMap<String, String>,
    pub resource_type: ResourceType,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub enum ResourceType {
    Document,
    Script,
    Stylesheet,
    Image,
    Font,
    Xhr,
    Fetch,
    Other,
}

/// Fetch metadata for a browser-owned request. Navigation keeps its existing
/// profile; render resources use this type so they do not masquerade as HTML
/// documents when they move onto the page's asynchronous transport.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub enum RequestMode {
    Navigate,
    NoCors,
    Cors,
    SameOrigin,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub enum RequestCredentials {
    Omit,
    SameOrigin,
    Include,
}

impl RequestMode {
    pub(crate) fn header_value(self) -> &'static str {
        match self {
            Self::Navigate => "navigate",
            Self::NoCors => "no-cors",
            Self::Cors => "cors",
            Self::SameOrigin => "same-origin",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceRequest {
    pub resource_type: ResourceType,
    /// Origin-bearing environment that owns the request. This controls CORS,
    /// credentials, and Sec-Fetch-Site and must remain the document/realm for
    /// every descendant in a module graph.
    pub initiator: Option<Url>,
    /// URL used to derive the Referer header. Usually the same as `initiator`,
    /// but a module dependency is referred by its importing module while its
    /// credentials mode is still relative to the owning document.
    pub referrer: Option<Url>,
    pub mode: RequestMode,
    pub credentials: RequestCredentials,
    /// Hard limit for the decoded response body retained by this request.
    /// Callers can lower it for especially constrained resource consumers.
    pub max_response_bytes: usize,
}

impl ResourceRequest {
    /// Navigate with metadata and cookie context derived from the owning document.
    pub fn navigation_from_document(initiator: &Url) -> Self {
        Self::subresource(ResourceType::Document, initiator)
    }

    pub fn navigation() -> Self {
        Self {
            resource_type: ResourceType::Document,
            initiator: None,
            referrer: None,
            mode: RequestMode::Navigate,
            credentials: RequestCredentials::Include,
            max_response_bytes: 64 * 1024 * 1024,
        }
    }

    pub fn subresource(resource_type: ResourceType, initiator: &Url) -> Self {
        let mode = match resource_type {
            ResourceType::Font | ResourceType::Xhr | ResourceType::Fetch => RequestMode::Cors,
            ResourceType::Document => RequestMode::Navigate,
            ResourceType::Script
            | ResourceType::Stylesheet
            | ResourceType::Image
            | ResourceType::Other => RequestMode::NoCors,
        };
        let credentials = match resource_type {
            ResourceType::Document
            | ResourceType::Script
            | ResourceType::Stylesheet
            | ResourceType::Image
            | ResourceType::Other => RequestCredentials::Include,
            ResourceType::Font | ResourceType::Xhr | ResourceType::Fetch => {
                RequestCredentials::SameOrigin
            }
        };
        Self {
            resource_type,
            initiator: Some(initiator.clone()),
            referrer: Some(initiator.clone()),
            mode,
            credentials,
            max_response_bytes: match resource_type {
                ResourceType::Stylesheet | ResourceType::Font => 16 * 1024 * 1024,
                ResourceType::Script | ResourceType::Other => 32 * 1024 * 1024,
                ResourceType::Document
                | ResourceType::Image
                | ResourceType::Xhr
                | ResourceType::Fetch => 64 * 1024 * 1024,
            },
        }
    }

    /// Fetch profile for JavaScript modules. Unlike classic scripts, module
    /// scripts are CORS-enabled and use `same-origin` credentials by default.
    /// Keep this separate from `subresource(Script, ..)`, whose no-CORS,
    /// include-credentials profile is still correct for classic scripts.
    pub fn module_script(initiator: &Url, referrer: &Url) -> Self {
        Self {
            resource_type: ResourceType::Script,
            initiator: Some(initiator.clone()),
            referrer: Some(referrer.clone()),
            mode: RequestMode::Cors,
            credentials: RequestCredentials::SameOrigin,
            // OBSCURA_FETCH_MAX_BODY_BYTES (the fetch()/XHR override from #581)
            // also raises this cap: a large SPA bundle otherwise dies silently
            // at 32 MiB while fetch() of the same URL succeeds (#849).
            max_response_bytes: std::env::var("OBSCURA_FETCH_MAX_BODY_BYTES")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(32 * 1024 * 1024),
        }
    }

    pub fn with_max_response_bytes(mut self, max_response_bytes: usize) -> Self {
        self.max_response_bytes = max_response_bytes;
        self
    }

    pub(crate) fn destination(&self) -> &'static str {
        match self.resource_type {
            ResourceType::Document => "document",
            ResourceType::Script => "script",
            ResourceType::Stylesheet => "style",
            ResourceType::Image => "image",
            ResourceType::Font => "font",
            ResourceType::Xhr | ResourceType::Fetch | ResourceType::Other => "empty",
        }
    }

    pub(crate) fn accept(&self) -> &'static str {
        match self.resource_type {
            ResourceType::Document => "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7",
            ResourceType::Stylesheet => "text/css,*/*;q=0.1",
            // Wildcards also permit AVIF/JXL, which the renderer cannot decode.
            ResourceType::Image => "image/webp,image/apng,image/svg+xml,image/png,image/jpeg,image/gif,image/bmp,image/x-icon,image/vnd.microsoft.icon",
            ResourceType::Script
            | ResourceType::Font
            | ResourceType::Xhr
            | ResourceType::Fetch
            | ResourceType::Other => "*/*",
        }
    }

    pub(crate) fn sends_credentials_to(&self, target: &Url) -> bool {
        match self.credentials {
            RequestCredentials::Omit => false,
            RequestCredentials::Include => true,
            RequestCredentials::SameOrigin => self
                .initiator
                .as_ref()
                .is_some_and(|initiator| initiator.origin() == target.origin()),
        }
    }
}

pub(crate) struct InFlightGuard {
    counter: Arc<AtomicU32>,
}

impl InFlightGuard {
    pub(crate) fn new(counter: &Arc<AtomicU32>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self {
            counter: counter.clone(),
        }
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) fn same_origin(request: &ResourceRequest, target: &Url) -> bool {
    request
        .initiator
        .as_ref()
        .is_some_and(|initiator| initiator.origin() == target.origin())
}

pub(crate) fn cors_required(request: &ResourceRequest, target: &Url) -> bool {
    request.mode == RequestMode::Cors && !same_origin(request, target)
}

/// Serialize the request origin used by both the Origin request header and the
/// response CORS check. A redirect chain that changes origin after it has
/// already left the initiator origin is tainted and serializes to `null`.
pub(crate) fn serialized_request_origin(
    request: &ResourceRequest,
    redirect_tainted: bool,
) -> String {
    if redirect_tainted {
        return "null".to_string();
    }
    request
        .initiator
        .as_ref()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_else(|| "null".to_string())
}

pub(crate) fn redirect_taints_origin(
    request: &ResourceRequest,
    current: &Url,
    next: &Url,
) -> bool {
    current.origin() != next.origin()
        && request
            .initiator
            .as_ref()
            .is_none_or(|initiator| initiator.origin() != current.origin())
}

pub(crate) fn validate_request_mode(
    request: &ResourceRequest,
    target: &Url,
) -> Result<(), ObscuraNetError> {
    if request.mode == RequestMode::SameOrigin && !same_origin(request, target) {
        return Err(ObscuraNetError::Cors(format!(
            "same-origin request blocked for {}",
            target
        )));
    }
    Ok(())
}

pub(crate) fn validate_cors_response(
    request: &ResourceRequest,
    target: &Url,
    serialized_origin: &str,
    allow_origin: Option<&str>,
    allow_credentials: Option<&str>,
) -> Result<(), ObscuraNetError> {
    if !cors_required(request, target) {
        return Ok(());
    }

    let allow_origin = allow_origin.ok_or_else(|| {
        ObscuraNetError::Cors(format!(
            "{} did not include Access-Control-Allow-Origin for origin {}",
            target, serialized_origin
        ))
    })?;
    if request.credentials != RequestCredentials::Include && allow_origin == "*" {
        return Ok(());
    }
    if allow_origin != serialized_origin {
        return Err(ObscuraNetError::Cors(format!(
            "{} returned Access-Control-Allow-Origin {:?}, expected {:?}",
            target, allow_origin, serialized_origin
        )));
    }
    if request.credentials == RequestCredentials::Include
        && allow_credentials != Some("true")
    {
        return Err(ObscuraNetError::Cors(format!(
            "credentialed response from {} requires Access-Control-Allow-Credentials: true",
            target
        )));
    }
    Ok(())
}

pub(crate) fn response_too_large(url: &Url, limit: usize) -> ObscuraNetError {
    ObscuraNetError::ResponseTooLarge {
        url: url.to_string(),
        limit,
    }
}

pub(crate) fn request_fetch_site(request: &ResourceRequest, target: &Url, redirect_tainted: bool) -> &'static str {
    let Some(initiator) = request.initiator.as_ref() else {
        return "none";
    };
    if !redirect_tainted && initiator.origin() == target.origin() {
        "same-origin"
    } else {
        // A public-suffix-aware `same-site` classification will be added with
        // the page resource scheduler. Until then, cross-site is the safe
        // conservative value; it never overstates ambient trust.
        "cross-site"
    }
}

pub(crate) fn request_origin_header<'a>(
    request: &ResourceRequest, target: &Url, serialized_origin: &'a str, method_is_safe: bool,
) -> Option<&'a str> {
    if cors_required(request, target) {
        return Some(serialized_origin);
    }
    if request.mode != RequestMode::Navigate || method_is_safe || request.initiator.is_none() {
        return None;
    }
    if request.initiator.as_ref().is_some_and(|source| source.scheme() == "https" && target.scheme() == "http") {
        Some("null")
    } else {
        Some(serialized_origin)
    }
}

pub(crate) fn same_site_context(
    request: &ResourceRequest,
    target: &Url,
    method_is_safe: bool,
) -> SameSiteContext {
    let Some(initiator) = request.initiator.as_ref() else {
        return SameSiteContext::SameSite;
    };
    if same_site(initiator, target) {
        SameSiteContext::SameSite
    } else if request.mode == RequestMode::Navigate && method_is_safe {
        SameSiteContext::CrossSiteTopLevelSafe
    } else {
        SameSiteContext::CrossSite
    }
}

pub(crate) fn request_referrer(source: Option<&Url>, target: &Url) -> Option<String> {
    let source = source?;
    if !matches!(source.scheme(), "http" | "https")
        || !matches!(target.scheme(), "http" | "https")
        || (source.scheme() == "https" && target.scheme() == "http")
    {
        return None;
    }
    if source.origin() == target.origin() {
        let mut value = source.clone();
        let _ = value.set_username("");
        let _ = value.set_password(None);
        value.set_fragment(None);
        Some(value.to_string())
    } else {
        Some(format!("{}/", source.origin().ascii_serialization()))
    }
}

pub type RequestCallback = Arc<dyn Fn(&RequestInfo) + Send + Sync>;
pub type ResponseCallback = Arc<dyn Fn(&RequestInfo, &Response) + Send + Sync>;

/// Page-scoped store for the passive on_request/on_response callbacks (issue
/// #408). Each `Page` owns one, so a callback never fires for another page's
/// requests and dies with its page. The HTTP client itself stays
/// callback-free; page-driven fetches pass the page's registry in. Ids keep
/// the `u64` shape #416 established on `Page::on_request`/`on_response`.
pub struct CallbackRegistry {
    on_request: RwLock<Vec<(u64, RequestCallback)>>,
    on_response: RwLock<Vec<(u64, ResponseCallback)>>,
    id_counter: std::sync::atomic::AtomicU64,
}

impl CallbackRegistry {
    pub fn new() -> Self {
        CallbackRegistry {
            on_request: RwLock::new(Vec::new()),
            on_response: RwLock::new(Vec::new()),
            id_counter: std::sync::atomic::AtomicU64::new(1),
        }
    }

    fn next_id(&self) -> u64 {
        self.id_counter
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    /// Register a request callback; the returned id detaches it via
    /// `remove_request`. Sync like the pre-registry push path: registration
    /// happens from `Page` setup where no reader holds the lock, so
    /// `try_write` cannot fail there.
    pub fn add_request(&self, cb: RequestCallback) -> u64 {
        let id = self.next_id();
        if let Ok(mut v) = self.on_request.try_write() {
            v.push((id, cb));
        }
        id
    }

    /// Register a response callback; see `add_request`.
    pub fn add_response(&self, cb: ResponseCallback) -> u64 {
        let id = self.next_id();
        if let Ok(mut v) = self.on_response.try_write() {
            v.push((id, cb));
        }
        id
    }

    /// Detach a request callback. Returns true when the id was found and
    /// removed, so a double detach is a visible no-op.
    pub fn remove_request(&self, id: u64) -> bool {
        match self.on_request.try_write() {
            Ok(mut v) => {
                let before = v.len();
                v.retain(|(cid, _)| *cid != id);
                v.len() != before
            }
            Err(_) => false,
        }
    }

    /// Detach a response callback; see `remove_request`.
    pub fn remove_response(&self, id: u64) -> bool {
        match self.on_response.try_write() {
            Ok(mut v) => {
                let before = v.len();
                v.retain(|(cid, _)| *cid != id);
                v.len() != before
            }
            Err(_) => false,
        }
    }

    /// True when at least one request callback is registered. Lets fire sites
    /// skip building a `RequestInfo` when nobody listens.
    pub async fn has_request_callbacks(&self) -> bool {
        !self.on_request.read().await.is_empty()
    }

    /// True when at least one response callback is registered.
    pub async fn has_response_callbacks(&self) -> bool {
        !self.on_response.read().await.is_empty()
    }

    pub async fn fire_request(&self, info: &RequestInfo) {
        for (_, cb) in self.on_request.read().await.iter() {
            cb(info);
        }
    }

    pub async fn fire_response(&self, info: &RequestInfo, resp: &Response) {
        for (_, cb) in self.on_response.read().await.iter() {
            cb(info, resp);
        }
    }
}

impl Default for CallbackRegistry {
    fn default() -> Self {
        Self::new()
    }
}

pub use obscura_ssrf::{env_allows_private_network, is_forbidden_ip};

/// DNS resolver that performs the lookup and then rejects the whole request if
/// ANY resolved address is in the SSRF deny-set. This closes the DNS-rebinding
/// bypass a host-string check alone cannot: a public name that resolves to
/// 127.0.0.1 / 169.254.169.254 / an RFC1918 address is blocked at connect time,
/// using the very addresses the client will dial. When private access is
/// permitted (`--allow-private-network` or `OBSCURA_ALLOW_PRIVATE_NETWORK`) the
/// lookup passes through unfiltered.
///
/// Implemented for both transports: `reqwest::dns::Resolve` just below, and
/// `wreq::dns::Resolve` in `wreq_client.rs`, so `--stealth` never trades the
/// guard away for a better TLS fingerprint.
pub struct SsrfGuardResolver {
    pub(crate) allow_private: bool,
}

impl SsrfGuardResolver {
    pub fn new(allow_private: bool) -> Self {
        Self { allow_private }
    }
}

impl Resolve for SsrfGuardResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let allow = self.allow_private || env_allows_private_network();
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { Box::new(e) })?
                .collect();
            if !allow {
                if let Some(bad) = addrs.iter().find(|sa| is_forbidden_ip(sa.ip())) {
                    return Err(ObscuraNetError::Blocked(format!(
                        "SSRF blocked: '{}' resolves to forbidden address {}",
                        host,
                        bad.ip()
                    )).into());
                }
            }
            let iter: Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

pub(crate) fn validate_url(url: &Url, allow_private_network: bool) -> Result<(), ObscuraNetError> {
    let allow_private_network = allow_private_network || env_allows_private_network();
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" && scheme != "file" {
        return Err(ObscuraNetError::Network(format!(
            "Forbidden URL scheme '{}' - only http, https, and file are allowed",
            scheme
        )));
    }

    if scheme == "file" || allow_private_network {
        return Ok(());
    }

    if let Some(host) = url.host() {
        match host {
            url::Host::Ipv4(ip) => {
                if is_forbidden_ip(IpAddr::V4(ip)) {
                    return Err(ObscuraNetError::Blocked(format!(
                        "Access to private/internal IP address {} is not allowed",
                        ip
                    )));
                }
            }
            url::Host::Ipv6(ip) => {
                if is_forbidden_ip(IpAddr::V6(ip)) {
                    return Err(ObscuraNetError::Blocked(format!(
                        "Access to private/internal IPv6 address {} is not allowed",
                        ip
                    )));
                }
            }
            // Octal, hex, decimal and overlong IPv4 spellings ("0x7f000001",
            // "0177.0.0.1", "2130706433") never reach this arm: for the http
            // and https schemes the url crate normalizes them to Host::Ipv4,
            // which is checked above. This arm is a belt-and-braces check on
            // names, and the resolver re-checks whatever the name resolves to.
            url::Host::Domain(domain) => {
                let lower_domain = domain.to_lowercase();
                if lower_domain == "localhost"
                    || lower_domain.ends_with(".localhost")
                    || lower_domain == "127.0.0.1"
                    || lower_domain == "::1"
                {
                    return Err(ObscuraNetError::Blocked(format!(
                        "Access to localhost domain '{}' is not allowed",
                        domain
                    )));
                }
            }
        }
    }

    Ok(())
}

/// The only reader of local files in the net layer. It checks the opt-in
/// itself so a new caller cannot read `file://` by forgetting the gate.
pub(crate) async fn fetch_file_url(
    url: &Url,
    max_response_bytes: usize,
    allow_file_access: bool,
) -> Result<Response, ObscuraNetError> {
    if !allow_file_access {
        return Err(ObscuraNetError::Network(format!(
            "file:// access is disabled (requires --allow-file-access): {url}"
        )));
    }
    let path = url
        .to_file_path()
        .map_err(|_| ObscuraNetError::Network("Invalid file URL".to_string()))?;
    if let Ok(metadata) = tokio::fs::metadata(&path).await {
        if metadata.len() > max_response_bytes as u64 {
            return Err(response_too_large(url, max_response_bytes));
        }
    }
    let body = tokio::fs::read(&path)
        .await
        .map_err(|e| ObscuraNetError::Network(format!("Failed to read file: {}", e)))?;
    if body.len() > max_response_bytes {
        return Err(response_too_large(url, max_response_bytes));
    }

    let mut headers = HashMap::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let ct = match ext.to_lowercase().as_str() {
            "html" | "htm" => "text/html",
            "css" => "text/css",
            "js" | "mjs" => "application/javascript",
            "json" => "application/json",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "svg" => "image/svg+xml",
            "webp" => "image/webp",
            "ico" => "image/x-icon",
            _ => "application/octet-stream",
        };
        headers.insert("content-type".to_string(), ct.to_string());
    }

    Ok(Response {
        url: url.clone(),
        status: 200,
        headers,
        body,
        redirected_from: Vec::new(),
    })
}

fn response_header_value<'a>(
    headers: &'a HeaderMap,
    name: &'static str,
    url: &Url,
) -> Result<Option<&'a str>, ObscuraNetError> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(ObscuraNetError::Cors(format!(
            "{} returned multiple {} headers",
            url, name
        )));
    }
    first.to_str().map(Some).map_err(|_| {
        ObscuraNetError::Cors(format!("{} returned an invalid {} header", url, name))
    })
}

fn validate_reqwest_cors_response(
    request: &ResourceRequest,
    target: &Url,
    serialized_origin: &str,
    headers: &HeaderMap,
) -> Result<(), ObscuraNetError> {
    if !cors_required(request, target) {
        return Ok(());
    }
    let allow_origin = response_header_value(
        headers,
        "access-control-allow-origin",
        target,
    )?;
    let allow_credentials = response_header_value(
        headers,
        "access-control-allow-credentials",
        target,
    )?;
    validate_cors_response(
        request,
        target,
        serialized_origin,
        allow_origin,
        allow_credentials,
    )
}

fn reject_oversized_content_length(
    headers: &HeaderMap,
    url: &Url,
    limit: usize,
) -> Result<(), ObscuraNetError> {
    let Some(value) = headers.get(reqwest::header::CONTENT_LENGTH) else {
        return Ok(());
    };
    let Ok(value) = value.to_str() else {
        return Ok(());
    };
    if value
        .trim()
        .parse::<u64>()
        .is_ok_and(|length| length > limit as u64)
    {
        return Err(response_too_large(url, limit));
    }
    Ok(())
}

/// Read a response with a cap on both advertised and decoded body bytes.
pub async fn read_reqwest_body_limited(
    response: reqwest::Response,
    url: &Url,
    limit: usize,
) -> Result<Vec<u8>, ObscuraNetError> {
    let mut body = Vec::new();
    read_reqwest_body_into(response, url, limit, &mut body).await.map_err(|failure| failure.error)?;
    Ok(body)
}

pub(crate) struct BodyReadFailure {
    pub error: ObscuraNetError,
    pub timeout: bool,
}

impl BodyReadFailure {
    pub(crate) fn failed(error: ObscuraNetError) -> Self { Self { error, timeout: false } }
}

async fn read_reqwest_body_into(
    mut response: reqwest::Response,
    url: &Url,
    limit: usize,
    body: &mut Vec<u8>,
) -> Result<(), BodyReadFailure> {
    reject_oversized_content_length(response.headers(), url, limit).map_err(BodyReadFailure::failed)?;
    let capacity = response
        .content_length()
        .and_then(|length| usize::try_from(length).ok())
        .unwrap_or(0)
        .min(limit);
    body.reserve_exact(capacity);
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        BodyReadFailure {
            timeout: error.is_timeout(),
            error: ObscuraNetError::Network(format!("Failed to read body: {}", error_chain(&error))),
        }
    })? {
        if chunk.len() > limit.saturating_sub(body.len()) {
            return Err(BodyReadFailure::failed(response_too_large(url, limit)));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(())
}

pub struct ObscuraHttpClient {
    client: tokio::sync::OnceCell<Client>,
    transport_driver: OnceLock<tokio::runtime::Handle>,
    proxy_url: Option<String>,
    pub cookie_jar: Arc<CookieJar>,
    pub user_agent: RwLock<String>,
    pub accept_language: RwLock<String>,
    accepted_client_hints: RwLock<HashMap<String, Vec<String>>>,
    pub extra_headers: RwLock<HashMap<String, String>>,
    pub interceptor: RwLock<Option<Box<dyn RequestInterceptor + Send + Sync>>>,
    pub timeout: Duration,
    pub in_flight: Arc<std::sync::atomic::AtomicU32>,
    pub block_trackers: bool,
    resource_loader: Mutex<ResourceLoaderState>,
    /// When true, `validate_url` lets localhost / RFC1918 / link-local addresses
    /// through in addition to the `OBSCURA_ALLOW_PRIVATE_NETWORK` env var.
    /// Set via `--allow-private-network` on the CLI (issue #33).
    pub allow_private_network: bool,
    /// Lets `fetch_file_url` read local files. Off by default. Atomic because
    /// `BrowserContext` flips it after the client is already shared.
    allow_file_access: AtomicBool,
}

const RESOURCE_CACHE_MAX_ENTRIES: usize = 256;
const RESOURCE_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct ResourceCacheKey {
    url: String,
    resource_type: ResourceType,
    mode: RequestMode,
    credentials: RequestCredentials,
    initiator: Option<String>,
    referrer: Option<String>,
    user_agent: String,
    extra_headers: Vec<(String, String)>,
    max_response_bytes: usize,
}

#[derive(Clone)]
struct ResourceCacheEntry {
    response: Response,
    expires_at: Instant,
}

#[derive(Default)]
struct ResourceCache {
    entries: HashMap<ResourceCacheKey, ResourceCacheEntry>,
    insertion_order: VecDeque<ResourceCacheKey>,
    body_bytes: usize,
}

#[derive(Default)]
struct ResourceLoaderState {
    cache: ResourceCache,
    shared_fetches: HashMap<ResourceCacheKey, SharedFetchSender>,
}

fn lock_resource_loader(loader: &Mutex<ResourceLoaderState>) -> MutexGuard<'_, ResourceLoaderState> {
    loop {
        match loader.lock() {
            Ok(state) => return state,
            Err(poisoned) => {
                let mut state = poisoned.into_inner();
                // Cache entries, eviction order and byte accounting can be
                // out of sync. Keep the independent, live fetch channels.
                let cache = std::mem::take(&mut state.cache);
                loader.clear_poison();
                drop(state);
                drop(cache);
                if !std::thread::panicking() {
                    tracing::warn!("discarded poisoned resource cache");
                }
            }
        }
    }
}

#[derive(Clone)]
enum SharedFetchOutcome {
    Cacheable(Response),
    RetryUncoalesced,
}

type SharedFetchSender = watch::Sender<Option<SharedFetchOutcome>>;

struct SharedFetchLeader<'a> {
    loader: &'a Mutex<ResourceLoaderState>,
    key: ResourceCacheKey,
    sender: SharedFetchSender,
    finished: bool,
}

impl SharedFetchLeader<'_> {
    fn finish(mut self, outcome: SharedFetchOutcome) {
        lock_resource_loader(self.loader).shared_fetches.remove(&self.key);
        let _ = self.sender.send(Some(outcome));
        self.finished = true;
    }
}

impl Drop for SharedFetchLeader<'_> {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        lock_resource_loader(self.loader).shared_fetches.remove(&self.key);
        let _ = self.sender.send(Some(SharedFetchOutcome::RetryUncoalesced));
    }
}

impl ResourceCache {
    fn get(&mut self, key: &ResourceCacheKey) -> Option<Response> {
        let entry = self.entries.get(key)?;
        if entry.expires_at <= Instant::now() {
            let expired = self.entries.remove(key)?;
            self.body_bytes = self.body_bytes.saturating_sub(expired.response.body.len());
            self.insertion_order.retain(|queued| queued != key);
            return None;
        }
        Some(entry.response.clone())
    }

    fn insert(&mut self, key: ResourceCacheKey, response: Response, expires_at: Instant) {
        let response_bytes = response.body.len();
        if response_bytes > RESOURCE_CACHE_MAX_BYTES {
            return;
        }
        if let Some(previous) = self.entries.remove(&key) {
            self.body_bytes = self.body_bytes.saturating_sub(previous.response.body.len());
            self.insertion_order.retain(|queued| queued != &key);
        }
        while self.entries.len() >= RESOURCE_CACHE_MAX_ENTRIES
            || self.body_bytes.saturating_add(response_bytes) > RESOURCE_CACHE_MAX_BYTES
        {
            let Some(oldest) = self.insertion_order.pop_front() else {
                break;
            };
            if let Some(entry) = self.entries.remove(&oldest) {
                self.body_bytes = self.body_bytes.saturating_sub(entry.response.body.len());
            }
        }
        self.body_bytes = self.body_bytes.saturating_add(response_bytes);
        self.insertion_order.push_back(key.clone());
        self.entries.insert(
            key,
            ResourceCacheEntry {
                response,
                expires_at,
            },
        );
    }
}

fn response_cache_lifetime(response: &Response, response_delay: Duration) -> Option<Duration> {
    response_cache_lifetime_with_clock(response, response_delay, || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|time| time.as_secs())
    })
}

fn response_cache_lifetime_with_clock(
    response: &Response,
    response_delay: Duration,
    now: impl FnOnce() -> Option<u64>,
) -> Option<Duration> {
    if !(200..300).contains(&response.status)
        || !response.redirected_from.is_empty()
        || response.header("set-cookie").is_some()
        || response
            .header("vary")
            .is_some_and(|vary| vary.split(',').any(|name| name.trim() == "*"))
    {
        return None;
    }
    if let Some(cache_control) = response.header("cache-control") {
        let mut max_age = None;
        for directive in cache_control.split(',').map(str::trim) {
            let (name, value) = match directive.split_once('=') {
                Some((name, value)) => (name.trim(), Some(value.trim())),
                None => (directive, None),
            };
            if name.eq_ignore_ascii_case("no-store") || name.eq_ignore_ascii_case("no-cache") {
                // Qualified no-cache would require stripping or validating fields.
                return None;
            }
            if name.eq_ignore_ascii_case("max-age") {
                let value = value?;
                let value = if value.starts_with('"') { value.strip_prefix('"')?.strip_suffix('"')? } else { value };
                if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                let seconds = value.parse::<u64>().ok()?;
                // Invalid or repeated explicit freshness must not enable heuristics.
                if max_age.replace(seconds).is_some() {
                    return None;
                }
            }
        }
        if let Some(seconds) = max_age {
            return (seconds > 0).then(|| Duration::from_secs(seconds));
        }
    }
    heuristic_cache_lifetime(response, now()?, response_delay)
}

/// Upper bound for a heuristic lifetime, so a file last changed years ago is
/// still re-checked at least daily.
const HEURISTIC_FRESHNESS_CAP: Duration = Duration::from_secs(24 * 60 * 60);

/// RFC 9111 4.2.2: with no explicit expiry a cache may assign a heuristic
/// freshness lifetime. Browsers use 10% of the time since Last-Modified, so
/// servers that send only Last-Modified for static files (common on older
/// stacks) do not get every script re-downloaded on each navigation.
fn heuristic_cache_lifetime(response: &Response, now: u64, response_delay: Duration) -> Option<Duration> {
    // Heuristically cacheable 2xx codes (RFC 9110 15.1).
    if !matches!(response.status, 200 | 203 | 204 | 206) {
        return None;
    }
    // An explicit Expires is not evaluated here; stay uncached rather than
    // second-guess it with a heuristic.
    if response.header("expires").is_some() {
        return None;
    }
    let last_modified = crate::cookies::parse_http_date(response.header("last-modified")?).ok()?;
    // An unparsed Date must not make an old response look newly generated.
    let date = match response.header("date") {
        Some(value) => crate::cookies::parse_http_date(value).ok()?,
        None => now,
    };
    let lifetime = Duration::from_secs(date.checked_sub(last_modified)? / 10).min(HEURISTIC_FRESHNESS_CAP);
    // Freshness is measured from origin generation/validation, not cache insertion.
    let age = match response.header("age") {
        Some(value) => value.parse::<u64>().ok()?,
        None => 0,
    };
    let current_age = Duration::from_secs(now.saturating_sub(date))
        .max(Duration::from_secs(age).checked_add(response_delay)?);
    let lifetime = lifetime.checked_sub(current_age)?;
    (!lifetime.is_zero()).then_some(lifetime)
}

/// Derive the brand, platform and mobile hints for both HTTP clients.
pub(crate) fn chrome_client_hints(ua: &str) -> (String, String, &'static str) {
    let major: usize = ua
        .split("Chrome/")
        .nth(1)
        .and_then(|s| s.split('.').next())
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(145);
    const GREASE_CHARS: [char; 11] = [' ', '(', ':', '-', '.', '/', ')', ';', '=', '?', '_'];
    const GREASE_VER: [&str; 3] = ["8", "99", "24"];
    const PERMS: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
    let grease_brand = format!(
        "Not{}A{}Brand",
        GREASE_CHARS[major % 11],
        GREASE_CHARS[(major + 1) % 11]
    );
    let brands = [
        (grease_brand, GREASE_VER[major % 3].to_string()),
        ("Chromium".to_string(), major.to_string()),
        ("Google Chrome".to_string(), major.to_string()),
    ];
    let p = PERMS[major % 6];
    let sec_ch_ua = p
        .iter()
        .map(|&i| format!("\"{}\";v=\"{}\"", brands[i].0, brands[i].1))
        .collect::<Vec<_>>()
        .join(", ");
    let platform = crate::StealthPlatform::from_user_agent(ua);
    let mobile = platform.is_phone(ua);
    (sec_ch_ua, format!("\"{}\"", platform.ua_platform()), if mobile { "?1" } else { "?0" })
}

const MAX_ACCEPT_CH_ORIGINS: usize = 256;
const MAX_CLIENT_HINTS_PER_ORIGIN: usize = 16;

fn is_trustworthy_client_hint_origin(url: &Url) -> bool {
    url.scheme() == "https"
        || (url.scheme() == "http"
            && matches!(
                url.host_str(),
                Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
            ))
}

impl ObscuraHttpClient {
    pub fn new() -> Self {
        Self::with_cookie_jar(Arc::new(CookieJar::new()))
    }

    pub fn with_cookie_jar(cookie_jar: Arc<CookieJar>) -> Self {
        Self::with_options(cookie_jar, None)
    }

    pub fn with_options(cookie_jar: Arc<CookieJar>, proxy_url: Option<&str>) -> Self {
        Self::with_full_options(cookie_jar, proxy_url, false)
    }

    pub fn with_full_options(
        cookie_jar: Arc<CookieJar>,
        proxy_url: Option<&str>,
        allow_private_network: bool,
    ) -> Self {
        ObscuraHttpClient {
            client: tokio::sync::OnceCell::new(),
            transport_driver: OnceLock::new(),
            proxy_url: proxy_url.map(|s| s.to_string()),
            cookie_jar,
            user_agent: RwLock::new(
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0.0.0 Safari/537.36".to_string(),
            ),
            accept_language: RwLock::new("en-US,en;q=0.9".to_string()),
            accepted_client_hints: RwLock::new(HashMap::new()),
            extra_headers: RwLock::new(HashMap::new()),
            interceptor: RwLock::new(None),
            in_flight: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            timeout: Duration::from_secs(30),
            block_trackers: false,
            resource_loader: Mutex::new(ResourceLoaderState::default()),
            allow_private_network,
            allow_file_access: AtomicBool::new(false),
        }
    }

    pub fn allow_file_access(&self) -> bool {
        self.allow_file_access.load(Ordering::Relaxed)
    }

    pub fn set_allow_file_access(&self, allow: bool) {
        self.allow_file_access.store(allow, Ordering::Relaxed);
    }

    /// Install once, before this connection issues requests. The CDP I/O
    /// runtime must outlive all pages that borrow its transport driver.
    pub fn set_transport_driver(&self, driver: tokio::runtime::Handle) {
        let _ = self.transport_driver.set(driver);
    }

    pub fn inherit_transport_driver(&self, source: &Self) {
        if let Some(driver) = source.transport_driver.get() {
            self.set_transport_driver(driver.clone());
        }
    }

    async fn get_client(&self) -> Result<&Client, ObscuraNetError> {
        self.client.get_or_try_init(|| async {
            let proxy = self.proxy_url.as_deref().map(reqwest_proxy).transpose()?;
            let mut builder = Client::builder()
                .redirect(Policy::none())
                .timeout(self.timeout)
                .danger_accept_invalid_certs(false)
                // Read a folded header line (obs-fold) as browsers do instead of
                // failing the response.
                .http1_allow_obsolete_multiline_headers_in_responses(true)
                // SSRF guard: reject hostnames that resolve to a private/loopback IP.
                .dns_resolver(Arc::new(SsrfGuardResolver::new(self.allow_private_network)));

            if std::env::var_os("SSL_CERT_FILE").is_some()
                || std::env::var_os("SSL_CERT_DIR").is_some()
            {
                for certificate in configured_root_certificates() {
                    builder = builder.add_root_certificate(certificate.clone());
                }
            }

            if let Some(proxy) = proxy {
                builder = builder.proxy(proxy);
            }

            builder
                .build()
                .map_err(|err| ObscuraNetError::Network(format!("failed to build HTTP client: {err}")))
        }).await
    }

    /// Clone the request client owned by this browser context.
    ///
    /// Scripted fetch/XHR uses the same pool as navigation instead of a
    /// process-global client. This keeps its async network state inside the
    /// same ownership boundary as the V8 runtime (issue #453). Returns an
    /// error if the configured proxy or the transport cannot be initialized.
    pub async fn request_client(&self) -> Result<Client, ObscuraNetError> {
        Ok(self.get_client().await?.clone())
    }

    /// Read-only accessor for the proxy URL the client was configured with
    /// (if any). Exposed so callers outside the `obscura-net` crate — notably
    /// `op_fetch_url` in `obscura-js` (#139) — can route their own reqwest
    /// requests through the same upstream proxy.
    pub fn proxy_url(&self) -> Option<&str> {
        self.proxy_url.as_deref()
    }

    pub async fn fetch(&self, url: &Url) -> Result<Response, ObscuraNetError> {
        self.fetch_with_method(Method::GET, url, None, None).await
    }

    /// `fetch` that also fires the page's passive on_request/on_response
    /// callbacks (issue #408: callbacks are page-scoped, so the page-driven
    /// fetch paths pass their registry in).
    pub async fn fetch_with_callbacks(
        &self,
        url: &Url,
        callbacks: Option<&CallbackRegistry>,
    ) -> Result<Response, ObscuraNetError> {
        self.fetch_with_method(Method::GET, url, None, callbacks).await
    }

    pub async fn post_form(&self, url: &Url, body: &str) -> Result<Response, ObscuraNetError> {
        self.fetch_with_method(Method::POST, url, Some(body.as_bytes().to_vec()), None).await
    }

    /// `post_form` variant of `fetch_with_callbacks`.
    pub async fn post_form_with_callbacks(
        &self,
        url: &Url,
        body: &str,
        callbacks: Option<&CallbackRegistry>,
    ) -> Result<Response, ObscuraNetError> {
        self.fetch_with_method(Method::POST, url, Some(body.as_bytes().to_vec()), callbacks)
            .await
    }

    pub async fn fetch_with_method(
        &self,
        initial_method: Method,
        url: &Url,
        initial_body: Option<Vec<u8>>,
        callbacks: Option<&CallbackRegistry>,
    ) -> Result<Response, ObscuraNetError> {
        self.fetch_with_profile(
            initial_method,
            url,
            initial_body,
            callbacks,
            ResourceRequest::navigation(),
        )
        .await
    }

    /// Fetch a non-navigation resource through the same validated client,
    /// cookie jar, proxy, connection pool, interception and callback path as
    /// the owning page. The renderer can seed its byte cache from this result
    /// instead of opening a second synchronous HTTP stack.
    pub async fn fetch_resource_with_callbacks(
        &self,
        url: &Url,
        request: ResourceRequest,
        callbacks: Option<&CallbackRegistry>,
    ) -> Result<Response, ObscuraNetError> {
        self.fetch_with_profile(Method::GET, url, None, callbacks, request)
            .await
    }

    /// Continue an intercepted subresource with request-local overrides.
    pub async fn fetch_resource_request_with_callbacks(
        &self, url: &Url, request: ResourceRequest, method: &str,
        body: Option<Vec<u8>>, headers: Option<HashMap<String, String>>,
        callbacks: Option<&CallbackRegistry>,
    ) -> Result<Response, ObscuraNetError> {
        let method = Method::from_bytes(method.as_bytes())
            .map_err(|error| ObscuraNetError::Network(error.to_string()))?;
        self.fetch_request_uncached(method, url, body, callbacks, request, headers).await
    }

    async fn resource_cache_key(
        &self,
        method: &Method,
        url: &Url,
        body: &Option<Vec<u8>>,
        request: &ResourceRequest,
    ) -> Option<ResourceCacheKey> {
        if *method != Method::GET
            || body.is_some()
            || request.resource_type == ResourceType::Document
            || !matches!(url.scheme(), "http" | "https")
            || self.interceptor.read().await.is_some()
        {
            return None;
        }
        let mut extra_headers = self
            .extra_headers
            .read()
            .await
            .iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), value.clone()))
            .collect::<Vec<_>>();
        extra_headers.sort();
        if extra_headers.iter().any(|(name, value)| {
            name == "authorization"
                || name == "cookie"
                || (name == "cache-control"
                    && (value.to_ascii_lowercase().contains("no-cache")
                        || value.to_ascii_lowercase().contains("no-store")))
        }) {
            return None;
        }
        if request.sends_credentials_to(url)
            && !self
                .cookie_jar
                .get_cookie_header_in_context(url, SameSiteContext::SameSite)
                .is_empty()
        {
            return None;
        }
        Some(ResourceCacheKey {
            url: url.to_string(),
            resource_type: request.resource_type,
            mode: request.mode,
            credentials: request.credentials,
            initiator: request.initiator.as_ref().map(ToString::to_string),
            referrer: request.referrer.as_ref().map(ToString::to_string),
            user_agent: self.user_agent.read().await.clone(),
            extra_headers,
            max_response_bytes: request.max_response_bytes,
        })
    }

    async fn fetch_with_profile(
        &self,
        initial_method: Method,
        url: &Url,
        initial_body: Option<Vec<u8>>,
        callbacks: Option<&CallbackRegistry>,
        request: ResourceRequest,
    ) -> Result<Response, ObscuraNetError> {
        let Some(cache_key) = self
            .resource_cache_key(&initial_method, url, &initial_body, &request)
            .await
        else {
            return self
                .fetch_with_profile_uncached(initial_method, url, initial_body, callbacks, request)
                .await;
        };

        enum Acquisition {
            Cached(Response),
            Follower(watch::Receiver<Option<SharedFetchOutcome>>),
            Leader(SharedFetchSender),
        }

        // Cache lookup and leader election are one critical section.  Without
        // that atomicity a request can miss the cache, pause, and install a
        // second leader after the first request has already populated it.
        let acquisition = {
            let mut loader = lock_resource_loader(&self.resource_loader);
            if let Some(response) = loader.cache.get(&cache_key) {
                Acquisition::Cached(response)
            } else if let Some(sender) = loader.shared_fetches.get(&cache_key) {
                Acquisition::Follower(sender.subscribe())
            } else {
                let (sender, _receiver) = watch::channel(None);
                loader
                    .shared_fetches
                    .insert(cache_key.clone(), sender.clone());
                Acquisition::Leader(sender)
            }
        };

        match acquisition {
            Acquisition::Cached(response) => {
                self.fire_logical_resource_callbacks(callbacks, url, &request, &response)
                    .await;
                Ok(response)
            }
            Acquisition::Follower(mut receiver) => loop {
                let outcome = { receiver.borrow().clone() };
                if let Some(outcome) = outcome {
                    break match outcome {
                        SharedFetchOutcome::Cacheable(response) => {
                            self.fire_logical_resource_callbacks(
                                callbacks, url, &request, &response,
                            )
                            .await;
                            Ok(response)
                        }
                        SharedFetchOutcome::RetryUncoalesced => {
                            self.fetch_with_profile_uncached(
                                initial_method,
                                url,
                                initial_body,
                                callbacks,
                                request,
                            )
                            .await
                        }
                    };
                }
                if receiver.changed().await.is_err() {
                    break self
                        .fetch_with_profile_uncached(
                            initial_method,
                            url,
                            initial_body,
                            callbacks,
                            request,
                        )
                        .await;
                }
            },
            Acquisition::Leader(sender) => {
                // If this future is cancelled or panics while awaiting I/O,
                // the guard removes the stale leader and wakes followers so
                // they can retry instead of waiting forever.
                let leader = SharedFetchLeader {
                    loader: &self.resource_loader,
                    key: cache_key.clone(),
                    sender,
                    finished: false,
                };
                let request_started = Instant::now();
                let result = self
                    .fetch_with_profile_uncached(
                        initial_method,
                        url,
                        initial_body,
                        callbacks,
                        request,
                    )
                    .await;
                let shared_outcome = match &result {
                    Ok(response) => {
                        let expiry = response_cache_lifetime(response, request_started.elapsed())
                            .and_then(|lifetime| Instant::now().checked_add(lifetime));
                        if let Some(expiry) = expiry {
                            lock_resource_loader(&self.resource_loader).cache.insert(
                                cache_key, response.clone(), expiry,
                            );
                            SharedFetchOutcome::Cacheable(response.clone())
                        } else {
                            SharedFetchOutcome::RetryUncoalesced
                        }
                    }
                    Err(_) => SharedFetchOutcome::RetryUncoalesced,
                };
                leader.finish(shared_outcome);
                result
            }
        }
    }

    /// A cache hit or shared transport still represents an independent page
    /// request.  Keep passive request/response observers at logical-resource
    /// granularity even when only one HTTP transaction reaches the server.
    async fn fire_logical_resource_callbacks(
        &self,
        callbacks: Option<&CallbackRegistry>,
        url: &Url,
        request: &ResourceRequest,
        response: &Response,
    ) {
        let Some(callbacks) = callbacks else {
            return;
        };
        let request_info = RequestInfo {
            url: url.clone(),
            method: Method::GET.to_string(),
            headers: self.extra_headers.read().await.clone(),
            resource_type: request.resource_type,
        };
        callbacks.fire_request(&request_info).await;
        callbacks.fire_response(&request_info, response).await;
    }

    async fn fetch_with_profile_uncached(
        &self,
        initial_method: Method,
        url: &Url,
        initial_body: Option<Vec<u8>>,
        callbacks: Option<&CallbackRegistry>,
        request: ResourceRequest,
    ) -> Result<Response, ObscuraNetError> {
        self.fetch_request_uncached(initial_method, url, initial_body, callbacks, request, None).await
    }

    /// A navigation continued by an interceptor uses request-local overrides.
    pub async fn fetch_navigation_request(
        &self, url: &Url, method: &str, body: Option<Vec<u8>>,
        headers: Option<HashMap<String, String>>, callbacks: Option<&CallbackRegistry>,
    ) -> Result<Response, ObscuraNetError> {
        self.fetch_navigation_request_from_document(url, method, body, headers, None, callbacks).await
    }

    /// Fetch a navigation with an optional owning document, retaining it across redirects.
    pub async fn fetch_navigation_request_from_document(
        &self, url: &Url, method: &str, body: Option<Vec<u8>>,
        headers: Option<HashMap<String, String>>, initiator: Option<&Url>,
        callbacks: Option<&CallbackRegistry>,
    ) -> Result<Response, ObscuraNetError> {
        let method = Method::from_bytes(method.as_bytes())
            .map_err(|error| ObscuraNetError::Network(error.to_string()))?;
        let request = initiator.map(ResourceRequest::navigation_from_document)
            .unwrap_or_else(ResourceRequest::navigation);
        self.fetch_request_uncached(method, url, body, callbacks, request, headers).await
    }

    async fn fetch_request_uncached(
        &self, initial_method: Method, url: &Url, initial_body: Option<Vec<u8>>,
        callbacks: Option<&CallbackRegistry>, request: ResourceRequest,
        mut request_headers: Option<HashMap<String, String>>,
    ) -> Result<Response, ObscuraNetError> {
        validate_url(url, self.allow_private_network)?;
        validate_request_mode(&request, url)?;
        let document_request = crate::DocumentRequest::claim(request.resource_type);

        if url.scheme() == "file" {
            return fetch_file_url(url, request.max_response_bytes, self.allow_file_access()).await;
        }

        let mut method = initial_method;
        let mut body = initial_body;
        if self.block_trackers {
            if let Some(host) = url.host_str() {
                if crate::blocklist::is_blocked(host) {
                    tracing::debug!("Blocked tracker: {}", url);
                    return Ok(Response {
                        status: 0,
                        url: url.clone(),
                        headers: HashMap::new(),
                        body: Vec::new(),
                        redirected_from: Vec::new(),
                    });
                }
            }
        }

        let mut current_url = url.clone();
        let mut redirects = Vec::new();
        // Follow up to 20 redirects, matching the Fetch spec and the fetch()/XHR
        // path in obscura-js. `0..=max_redirects` makes max_redirects+1 requests
        // (the initial one plus 20 hops), so the 20th redirect is still followed
        // and only the 21st fails. The old `0..max_redirects` made 20 requests
        // total and thus followed only 19 (WPT redirect-count: 20 must pass).
        let max_redirects = 20;
        let mut redirect_tainted = false;
        let mut referrer = request.referrer.clone().or_else(|| request.initiator.clone());
        let mut request_callback_fired = false;

        for _redirect_count in 0..=max_redirects {
            validate_request_mode(&request, &current_url)?;
            let request_info = RequestInfo {
                url: current_url.clone(),
                method: method.to_string(),
                headers: match request_headers.as_ref() { Some(headers) => headers.clone(), None => self.extra_headers.read().await.clone() },
                resource_type: request.resource_type.clone(),
            };

            if let Some(interceptor) = self.interceptor.read().await.as_ref() {
                match interceptor.intercept(&request_info).await {
                    InterceptAction::Continue => {}
                    InterceptAction::Block => {
                        return Err(ObscuraNetError::Blocked(current_url.to_string()));
                    }
                    InterceptAction::Fulfill(response) => {
                        return Ok(response);
                    }
                    InterceptAction::ModifyHeaders(headers) => {
                        let mut extra = self.extra_headers.write().await;
                        extra.extend(headers);
                    }
                }
            }

            if !request_callback_fired {
                if let Some(cbs) = callbacks {
                    cbs.fire_request(&request_info).await;
                }
                request_callback_fired = true;
            }

            let ua = self.user_agent.read().await.clone();
            let (sec_ch_ua, sec_ch_ua_platform, mobile) = chrome_client_hints(&ua);
            let mut headers = HeaderMap::new();
            // Chrome's top-level navigation header order. (reqwest appends
            // accept-encoding/host after these, so accept-encoding lands after
            // accept-language rather than before it; the rest matches Chrome.)
            headers.insert(
                HeaderName::from_static("sec-ch-ua"),
                HeaderValue::from_str(&sec_ch_ua)
                    .unwrap_or_else(|_| HeaderValue::from_static("\"Not:A-Brand\";v=\"99\", \"Google Chrome\";v=\"145\", \"Chromium\";v=\"145\"")),
            );
            headers.insert(HeaderName::from_static("sec-ch-ua-mobile"), HeaderValue::from_static(mobile));
            headers.insert(
                HeaderName::from_static("sec-ch-ua-platform"),
                HeaderValue::from_str(&sec_ch_ua_platform)
                    .unwrap_or_else(|_| HeaderValue::from_static("\"Windows\"")),
            );
            for (name, val) in self
                .high_entropy_client_hint_headers(&current_url, &ua, &sec_ch_ua)
                .await
            {
                headers.insert(name, val);
            }
            if request.mode == RequestMode::Navigate {
                headers.insert(HeaderName::from_static("upgrade-insecure-requests"), HeaderValue::from_static("1"));
            }
            headers.insert(USER_AGENT, HeaderValue::from_str(&ua).unwrap_or_else(|_| {
                HeaderValue::from_static("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0.0.0 Safari/537.36")
            }));
            headers.insert(
                reqwest::header::ACCEPT,
                HeaderValue::from_static(request.accept()),
            );
            headers.insert(
                HeaderName::from_static("sec-fetch-site"),
                HeaderValue::from_static(request_fetch_site(&request, &current_url, redirect_tainted)),
            );
            headers.insert(
                HeaderName::from_static("sec-fetch-mode"),
                HeaderValue::from_static(request.mode.header_value()),
            );
            if request.mode == RequestMode::Navigate {
                headers.insert(HeaderName::from_static("sec-fetch-user"), HeaderValue::from_static("?1"));
            }
            headers.insert(
                HeaderName::from_static("sec-fetch-dest"),
                HeaderValue::from_static(request.destination()),
            );
            let referer = request_referrer(referrer.as_ref(), &current_url);
            if let Some(referer) = &referer {
                if let Ok(value) = HeaderValue::from_str(referer) {
                    headers.insert(reqwest::header::REFERER, value);
                }
            }
            let request_origin = serialized_request_origin(&request, redirect_tainted);
            let accept_language = self.accept_language.read().await.clone();
            if let Ok(value) = HeaderValue::from_str(&accept_language) {
                if !accept_language.is_empty() {
                    headers.insert(reqwest::header::ACCEPT_LANGUAGE, value);
                }
            }

            let cookie_header = if request.sends_credentials_to(&current_url) {
                self.cookie_jar.get_cookie_header_in_context(
                    &current_url,
                    same_site_context(
                        &request,
                        &current_url,
                        matches!(method, Method::GET | Method::HEAD),
                    ),
                )
            } else {
                String::new()
            };
            tracing::debug!(
                "Cookie header for {}: {} cookies ({} bytes)",
                current_url.host_str().unwrap_or("?"),
                cookie_header.split("; ").filter(|s| !s.is_empty()).count(),
                cookie_header.len(),
            );
            if !cookie_header.is_empty() {
                match HeaderValue::from_str(&cookie_header) {
                    Ok(val) => {
                        headers.insert(reqwest::header::COOKIE, val);
                    }
                    Err(_) => {
                        let filtered: String = cookie_header
                            .split("; ")
                            .filter(|pair| HeaderValue::from_str(pair).is_ok())
                            .collect::<Vec<_>>()
                            .join("; ");
                        if !filtered.is_empty() {
                            if let Ok(val) = HeaderValue::from_str(&filtered) {
                                headers.insert(reqwest::header::COOKIE, val);
                            }
                        }
                        tracing::debug!(
                            "Cookie header invalid chars, filtered {} -> {} bytes",
                            cookie_header.len(), filtered.len(),
                        );
                    }
                }
            }

            let extra_headers = self.extra_headers.read().await;
            let supplied = request_headers.as_ref();
            for (k, v) in supplied.unwrap_or(&extra_headers).iter() {
                if let (Ok(name), Ok(val)) = (
                    HeaderName::from_bytes(k.as_bytes()),
                    HeaderValue::from_str(v),
                ) {
                    headers.insert(name, val);
                }
            }
            // Origin is a forbidden browser request header. Keep it derived
            // from the initiator even when callers supplied extra headers.
            if let Some(origin) = request_origin_header(&request, &current_url, &request_origin, matches!(method, Method::GET | Method::HEAD)) {
                let value = HeaderValue::from_str(origin)
                    .map_err(|error| ObscuraNetError::Network(format!("Invalid request origin: {error}")))?;
                headers.insert(reqwest::header::ORIGIN, value);
            } else {
                headers.remove(reqwest::header::ORIGIN);
            }

            drop(extra_headers);
            let default_form_type = method == Method::POST && !headers.contains_key(reqwest::header::CONTENT_TYPE);
            let mut req_builder = self.get_client().await?.request(method.clone(), current_url.clone())
                .headers(headers);

            if let Some(ref b) = body {
                if default_form_type {
                    req_builder = req_builder.header(
                        reqwest::header::CONTENT_TYPE,
                        "application/x-www-form-urlencoded",
                    );
                }
                req_builder = req_builder.body(b.clone());
            }

            let in_flight = InFlightGuard::new(&self.in_flight);
            let resp = send_request(Some(self), req_builder).await.map_err(|e| {
                request_error(&current_url, &e)
            })?;

            let status = resp.status();
            validate_reqwest_cors_response(
                &request,
                &current_url,
                &request_origin,
                resp.headers(),
            )?;

            if request.sends_credentials_to(&current_url) {
                for val in resp.headers().get_all(reqwest::header::SET_COOKIE) {
                    if let Ok(s) = val.to_str() {
                        self.cookie_jar.set_cookie(s, &current_url);
                    }
                }
            }

            self.record_accept_ch(&current_url, resp.headers()).await;

            let mut response_headers: HashMap<String, String> = HashMap::new();
            for (k, v) in resp.headers().iter() {
                merge_response_header(
                    &mut response_headers,
                    k.as_str().to_lowercase(),
                    v.to_str().unwrap_or("").to_string(),
                );
            }

            if status.is_redirection() {
                if let Some(location) = resp.headers().get(reqwest::header::LOCATION) {
                    let location_str = location.to_str().map_err(|_| {
                        ObscuraNetError::Network("Invalid redirect Location header".into())
                    })?;
                    let next_url = current_url.join(location_str).map_err(|e| {
                        ObscuraNetError::Network(format!("Invalid redirect URL: {}", e))
                    })?;
                    validate_url(&next_url, self.allow_private_network)?;
                    validate_request_mode(&request, &next_url)?;
                    referrer = referer.as_deref().map(Url::parse).transpose()
                        .map_err(|error| ObscuraNetError::Network(format!("Invalid redirect referrer: {error}")))?;
                    redirect_tainted |=
                        redirect_taints_origin(&request, &current_url, &next_url);
                    if next_url.origin() != current_url.origin() {
                        if let Some(headers) = request_headers.as_mut() {
                            headers.retain(|name, _| !name.eq_ignore_ascii_case("authorization"));
                        }
                    }
                    redirects.push(current_url.clone());
                    current_url = next_url;
                    if ((status == reqwest::StatusCode::MOVED_PERMANENTLY || status == reqwest::StatusCode::FOUND) && method == Method::POST)
                        || (status == reqwest::StatusCode::SEE_OTHER && method != Method::GET && method != Method::HEAD)
                    {
                        method = Method::GET;
                        body = None;
                        if let Some(headers) = request_headers.as_mut() {
                            headers.retain(|name, _| !matches!(name.to_ascii_lowercase().as_str(),
                                "content-type" | "content-encoding" | "content-language" | "content-location" | "content-length"));
                        }
                    }
                    continue;
                }
            }

            let response = Response {
                url: current_url,
                status: status.as_u16(),
                headers: response_headers,
                body: Vec::new(),
                redirected_from: redirects,
            };
            let mut captured = document_request.response(response, method.as_str(), referer.as_deref().unwrap_or(""));
            let read = {
                let response = captured.get_mut();
                read_reqwest_body_into(resp, &response.url, request.max_response_bytes, &mut response.body).await
            };
            if let Err(failure) = read {
                captured.failed(failure.timeout);
                return Err(failure.error);
            }
            captured.complete();
            drop(in_flight);

            if let Some(cbs) = callbacks {
                cbs.fire_response(&request_info, captured.get()).await;
            }

            return Ok(captured.finish());
        }

        Err(ObscuraNetError::TooManyRedirects(current_url.to_string()))
    }

    pub async fn set_user_agent(&self, ua: &str) {
        *self.user_agent.write().await = ua.to_string();
    }

    pub async fn set_accept_language(&self, accept_language: &str) {
        *self.accept_language.write().await = accept_language.to_string();
    }

    pub async fn set_extra_headers(&self, headers: HashMap<String, String>) {
        *self.extra_headers.write().await = headers;
    }

    async fn record_accept_ch(&self, url: &Url, resp_headers: &reqwest::header::HeaderMap) {
        if !is_trustworthy_client_hint_origin(url) {
            return;
        }
        let has_accept_ch = resp_headers.contains_key("accept-ch");
        let has_critical_ch = resp_headers.contains_key("critical-ch");
        if !has_accept_ch && !has_critical_ch {
            return;
        }
        let mut requested: Vec<String> = Vec::new();
        for header_name in ["accept-ch", "critical-ch"] {
            for val in resp_headers.get_all(header_name) {
                if let Ok(raw) = val.to_str() {
                    for token in raw.split(',') {
                        let norm = token.trim().to_ascii_lowercase();
                        if !norm.is_empty()
                            && !requested.contains(&norm)
                            && requested.len() < MAX_CLIENT_HINTS_PER_ORIGIN
                        {
                            requested.push(norm);
                        }
                    }
                }
            }
        }
        let origin = url.origin().ascii_serialization();
        let mut map = self.accepted_client_hints.write().await;
        if requested.is_empty() {
            if has_accept_ch {
                map.remove(&origin);
            }
            return;
        }
        if map.len() >= MAX_ACCEPT_CH_ORIGINS && !map.contains_key(&origin) {
            if let Some(first_key) = map.keys().next().cloned() {
                map.remove(&first_key);
            }
        }
        if has_accept_ch {
            map.insert(origin, requested);
        } else {
            let entry = map.entry(origin).or_default();
            for hint in requested {
                if !entry.contains(&hint) && entry.len() < MAX_CLIENT_HINTS_PER_ORIGIN {
                    entry.push(hint);
                }
            }
        }
    }

    async fn high_entropy_client_hint_headers(
        &self,
        url: &Url,
        ua: &str,
        sec_ch_ua: &str,
    ) -> Vec<(HeaderName, HeaderValue)> {
        if !is_trustworthy_client_hint_origin(url) {
            return Vec::new();
        }
        let origin = url.origin().ascii_serialization();
        let requested = {
            let map = self.accepted_client_hints.read().await;
            match map.get(&origin) {
                Some(list) if !list.is_empty() => list.clone(),
                _ => return Vec::new(),
            }
        };
        let platform = crate::StealthPlatform::from_user_agent(ua);
        let plat_ver = format!("\"{}\"", platform.ua_platform_version());
        let arch = match platform {
            crate::StealthPlatform::MacOS | crate::StealthPlatform::Android => "\"arm\"",
            crate::StealthPlatform::Windows | crate::StealthPlatform::Linux => "\"x86\"",
        };
        let full_ver = ua
            .split_whitespace()
            .find_map(|tok| {
                let (name, ver) = tok.split_once('/')?;
                if name.eq_ignore_ascii_case("chrome")
                    || name.eq_ignore_ascii_case("chromium")
                    || name.eq_ignore_ascii_case("headlesschrome")
                {
                    Some(ver.to_string())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| "145.0.0.0".to_string());
        let full_list: String = sec_ch_ua
            .split(',')
            .filter_map(|part| {
                let (brand, ver) = part.split_once(";v=")?;
                let b = brand.trim().trim_matches('"');
                let v = ver.trim().trim_matches('"');
                let expanded = if v.contains('.') {
                    v.to_string()
                } else if b.contains("Brand") {
                    format!("{v}.0.0.0")
                } else {
                    full_ver.clone()
                };
                Some(format!("\"{b}\";v=\"{expanded}\""))
            })
            .collect::<Vec<_>>()
            .join(", ");

        let mut out = Vec::new();
        for hint in requested {
            match hint.as_str() {
                "sec-ch-ua-platform-version" => {
                    if let Ok(val) = HeaderValue::from_str(&plat_ver) {
                        out.push((HeaderName::from_static("sec-ch-ua-platform-version"), val));
                    }
                }
                "sec-ch-ua-model" => {
                    out.push((
                        HeaderName::from_static("sec-ch-ua-model"),
                        HeaderValue::from_static("\"\""),
                    ));
                }
                "sec-ch-ua-arch" => {
                    out.push((
                        HeaderName::from_static("sec-ch-ua-arch"),
                        HeaderValue::from_static(arch),
                    ));
                }
                "sec-ch-ua-bitness" => {
                    out.push((
                        HeaderName::from_static("sec-ch-ua-bitness"),
                        HeaderValue::from_static("\"64\""),
                    ));
                }
                "sec-ch-ua-wow64" => {
                    out.push((
                        HeaderName::from_static("sec-ch-ua-wow64"),
                        HeaderValue::from_static("?0"),
                    ));
                }
                "sec-ch-ua-full-version" => {
                    if let Ok(val) = HeaderValue::from_str(&format!("\"{full_ver}\"")) {
                        out.push((HeaderName::from_static("sec-ch-ua-full-version"), val));
                    }
                }
                "sec-ch-ua-full-version-list" => {
                    if let Ok(val) = HeaderValue::from_str(&full_list) {
                        out.push((HeaderName::from_static("sec-ch-ua-full-version-list"), val));
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn active_requests(&self) -> u32 {
        self.in_flight.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn is_network_idle(&self) -> bool {
        self.active_requests() == 0
    }
}

/// Keep reqwest's pooled socket drivers responsive while either page owner
/// is synchronously restoring V8. Enter the I/O runtime for just the send
/// poll, including future construction. No Deno ops, callbacks or page state
/// run in that context. Dropping the outer future still cancels this request.
pub async fn send_request(
    owner: Option<&ObscuraHttpClient>,
    request: reqwest::RequestBuilder,
) -> reqwest::Result<reqwest::Response> {
    use std::future::Future;
    let Some(driver) = owner.and_then(|owner| owner.transport_driver.get()) else {
        return request.send().await;
    };
    let mut send = std::pin::pin!(async move { request.send().await });
    std::future::poll_fn(|cx| {
        let _scope = driver.enter();
        send.as_mut().poll(cx)
    }).await
}

impl Default for ObscuraHttpClient {
    fn default() -> Self {
        Self::new()
    }
}

/// `error` followed by the message of each error in its `source()` chain, joined
/// with ": ". reqwest and wreq only say "error sending request" at the top level;
/// the cause (expired certificate, handshake failure, refused connection, DNS)
/// is further down the chain.
pub(crate) fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        // Some layers already include their source's message in their own.
        if !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

// Keep a resolver's policy refusal typed through transport error wrappers.
pub(crate) fn request_error(url: &Url, error: &(dyn std::error::Error + 'static)) -> ObscuraNetError {
    let text = format!("{}: {}", url, error_chain(error));
    let mut cause = Some(error);
    while let Some(error) = cause {
        if matches!(error.downcast_ref::<ObscuraNetError>(), Some(ObscuraNetError::Blocked(_))) {
            return ObscuraNetError::Blocked(text);
        }
        cause = error.source();
    }
    ObscuraNetError::Network(text)
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum ObscuraNetError {
    #[error("Network error: {0}")]
    Network(String),

    #[error("Too many redirects: {0}")]
    TooManyRedirects(String),

    #[error("Request blocked: {0}")]
    Blocked(String),

    #[error("CORS error: {0}")]
    Cors(String),

    #[error("Response body exceeded {limit} byte limit: {url}")]
    ResponseTooLarge { url: String, limit: usize },

    #[error("Invalid proxy URL: {0}")]
    InvalidProxy(&'static str),
}

#[cfg(test)]
#[path = "document_progress_tests.rs"]
mod document_progress_tests;

#[cfg(test)]
mod resource_cache_tests {
    use super::{ResourceCache, ResourceCacheKey, ResourceType, RequestMode,
        RequestCredentials, Response, RESOURCE_CACHE_MAX_ENTRIES};
    use super::{lock_resource_loader, ResourceLoaderState, SharedFetchLeader, SharedFetchOutcome};
    use super::{response_cache_lifetime, response_cache_lifetime_with_clock, HEURISTIC_FRESHNESS_CAP};
    use std::collections::HashMap;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use tokio::sync::watch;
    use url::Url;

    fn cache_test_resource(name: &str) -> (ResourceCacheKey, Response) {
        let url = Url::parse(&format!("https://example.test/{name}.js")).unwrap();
        let key = ResourceCacheKey {
            url: url.to_string(),
            resource_type: ResourceType::Script,
            mode: RequestMode::NoCors,
            credentials: RequestCredentials::Omit,
            initiator: None,
            referrer: None,
            user_agent: "cache-test".into(),
            extra_headers: Vec::new(),
            max_response_bytes: 1024,
        };
        let response = Response {
            url,
            status: 200,
            headers: HashMap::new(),
            body: vec![1],
            redirected_from: Vec::new(),
        };
        (key, response)
    }

    #[test]
    fn expired_resource_cache_keys_do_not_accumulate() {
        let (key, response) = cache_test_resource("reused");
        let mut cache = ResourceCache::default();
        let expiry = Instant::now() + Duration::from_secs(60);
        for _ in 0..10_000 {
            cache.insert(key.clone(), response.clone(), expiry);
            cache.entries.get_mut(&key).unwrap().expires_at = Instant::now();
            assert!(cache.get(&key).is_none());
            assert!(cache.entries.is_empty());
            assert!(cache.insertion_order.is_empty());
            assert_eq!(cache.body_bytes, 0);
        }
        cache.insert(key.clone(), response, expiry);
        assert!(cache.get(&key).is_some());
        assert_eq!(cache.insertion_order.len(), 1);
        assert_eq!(cache.body_bytes, 1);
    }

    #[test]
    fn expired_then_reinserted_resource_keeps_its_new_eviction_position() {
        let (reused, response) = cache_test_resource("reused");
        let (oldest, oldest_response) = cache_test_resource("oldest");
        let mut cache = ResourceCache::default();
        let expiry = Instant::now() + Duration::from_secs(60);
        cache.insert(reused.clone(), response.clone(), expiry);
        cache.entries.get_mut(&reused).unwrap().expires_at = Instant::now();
        assert!(cache.get(&reused).is_none());
        cache.insert(oldest.clone(), oldest_response, expiry);
        cache.insert(reused.clone(), response, expiry);
        for index in 0..RESOURCE_CACHE_MAX_ENTRIES - 1 {
            let (key, response) = cache_test_resource(&format!("fill-{index}"));
            cache.insert(key, response, expiry);
        }
        assert!(cache.get(&oldest).is_none(), "evict the oldest live entry");
        assert!(cache.get(&reused).is_some(), "keep the refreshed entry");
        assert_eq!(cache.entries.len(), RESOURCE_CACHE_MAX_ENTRIES);
        assert_eq!(cache.insertion_order.len(), RESOURCE_CACHE_MAX_ENTRIES);
        assert_eq!(cache.body_bytes, RESOURCE_CACHE_MAX_ENTRIES);
    }

    #[test]
    fn cache_poison_during_unwind_releases_follower_and_preserves_other_fetches() {
        let loader = Mutex::new(ResourceLoaderState::default());
        let (cached, response) = cache_test_resource("cached");
        let (aborted, _) = cache_test_resource("aborted");
        let (survivor, survivor_response) = cache_test_resource("survivor");
        let expiry = Instant::now() + Duration::from_secs(60);
        let (aborted_sender, aborted_receiver) = watch::channel(None);
        let (survivor_sender, survivor_receiver) = watch::channel(None);
        {
            let mut state = loader.lock().unwrap();
            state.cache.insert(cached.clone(), response, expiry);
            state.shared_fetches.insert(aborted.clone(), aborted_sender.clone());
            state.shared_fetches.insert(survivor.clone(), survivor_sender.clone());
        }

        let unwound = catch_unwind(AssertUnwindSafe(|| {
            let _leader = SharedFetchLeader {
                loader: &loader, key: aborted.clone(), sender: aborted_sender, finished: false,
            };
            let mut state = loader.lock().unwrap();
            state.cache.insertion_order.clear();
            panic!("injected cache mutation failure");
        }));
        assert!(unwound.is_err());
        assert!(matches!(&*aborted_receiver.borrow(), Some(SharedFetchOutcome::RetryUncoalesced)));
        {
            let mut state = loader.lock().unwrap();
            assert!(state.cache.get(&cached).is_none());
            assert!(!state.shared_fetches.contains_key(&aborted));
            assert!(state.shared_fetches.contains_key(&survivor));
            state.cache.insert(survivor.clone(), survivor_response.clone(), expiry);
        }
        let leader = SharedFetchLeader {
            loader: &loader, key: survivor.clone(), sender: survivor_sender, finished: false,
        };
        leader.finish(SharedFetchOutcome::Cacheable(survivor_response));
        assert!(matches!(&*survivor_receiver.borrow(), Some(SharedFetchOutcome::Cacheable(_))));
        let mut state = lock_resource_loader(&loader);
        assert!(state.shared_fetches.is_empty());
        assert_eq!(state.cache.get(&survivor).unwrap().body, [1]);
        assert_eq!(state.cache.body_bytes, 1);
    }

    fn heuristic_test_response(status: u16, headers: &[(&str, &str)]) -> Response {
        Response {
            url: Url::parse("http://example.test/app.js").unwrap(),
            status,
            headers: headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            body: vec![1],
            redirected_from: Vec::new(),
        }
    }

    // Receive the dated unit fixtures at their Date, independent of the wall clock.
    fn cache_lifetime_at_fixture_time(response: &Response) -> Option<Duration> {
        response_cache_lifetime_with_clock(response, Duration::ZERO, || {
            crate::cookies::parse_http_date("Fri, 06 Nov 2026 08:59:06 GMT").ok()
        })
    }

    #[test]
    fn last_modified_without_explicit_expiry_gets_a_tenth_of_its_age() {
        // 3 days 21 h 1 min 46 s (334906 s) since Last-Modified: a tenth is 33490 s.
        let response = heuristic_test_response(200, &[
            ("date", "Fri, 06 Nov 2026 08:59:06 GMT"),
            ("last-modified", "Mon, 02 Nov 2026 11:57:20 GMT"),
        ]);
        assert_eq!(cache_lifetime_at_fixture_time(&response), Some(Duration::from_secs(33490)));
    }

    #[test]
    fn heuristic_lifetime_is_capped_and_respects_explicit_directives() {
        let old = [("date", "Fri, 06 Nov 2026 08:59:06 GMT"), ("last-modified", "Mon, 01 Jan 2018 00:00:00 GMT")];
        assert_eq!(cache_lifetime_at_fixture_time(&heuristic_test_response(200, &old)), Some(HEURISTIC_FRESHNESS_CAP));
        // A directive without max-age (public, private) still allows the heuristic.
        let with_public = [old[0], old[1], ("cache-control", "public")];
        assert_eq!(cache_lifetime_at_fixture_time(&heuristic_test_response(200, &with_public)), Some(HEURISTIC_FRESHNESS_CAP));
        for blocked in [
            vec![old[0], old[1], ("cache-control", "no-cache")],
            vec![old[0], old[1], ("cache-control", "no-store")],
            vec![old[0], old[1], ("cache-control", "max-age=0")],
            vec![old[0], old[1], ("expires", "Fri, 06 Nov 2026 09:00:00 GMT")],
            vec![old[0], old[1], ("set-cookie", "a=1")],
            vec![old[0], ("last-modified", "Fri, 06 Nov 2026 08:59:06 GMT")],
            vec![old[0], ("last-modified", "Sat, 07 Nov 2026 00:00:00 GMT")],
            vec![old[0], ("last-modified", "not a date")],
            vec![old[0]],
        ] {
            assert_eq!(cache_lifetime_at_fixture_time(&heuristic_test_response(200, &blocked)), None, "{blocked:?}");
        }
        assert_eq!(cache_lifetime_at_fixture_time(&heuristic_test_response(201, &old)), None);
        assert_eq!(cache_lifetime_at_fixture_time(&heuristic_test_response(404, &old)), None);
        // Explicit max-age still wins over the heuristic.
        let explicit = [old[0], old[1], ("cache-control", "max-age=60")];
        assert_eq!(cache_lifetime_at_fixture_time(&heuristic_test_response(200, &explicit)), Some(Duration::from_secs(60)));
    }

    #[test]
    fn explicit_cache_directives_do_not_fall_back_to_heuristic_freshness() {
        for directive in [
            "max-age=invalid",
            "max-age=-1",
            "max-age=18446744073709551616",
            "max-age",
            "max-age=",
            "max-age = 0",
            "max-age=\"0\"",
            "max-age=0, max-age=60",
            "max-age=60, max-age=invalid",
            "no-cache=\"X-Version\"",
            "No-Cache = \"X-Version, X-Other\"",
        ] {
            let response = heuristic_test_response(200, &[
                ("last-modified", "Mon, 01 Jan 2018 00:00:00 GMT"),
                ("cache-control", directive),
            ]);
            assert_eq!(response_cache_lifetime(&response, Duration::ZERO), None, "{directive}");
        }
    }

    #[test]
    fn already_stale_heuristic_responses_are_not_cached() {
        let old = "Mon, 01 Jan 2018 00:00:00 GMT";
        for headers in [
            vec![("last-modified", old), ("age", "86400")],
            vec![("last-modified", old), ("age", "18446744073709551616")],
            vec![
                ("date", "Tue, 02 Jan 2018 00:00:00 GMT"),
                ("last-modified", old),
            ],
            vec![
                ("date", "Tuesday, 02-Jan-18 00:00:00 GMT"),
                ("last-modified", old),
            ],
            vec![
                ("date", "Tue Jan  2 00:00:00 2018"),
                ("last-modified", old),
            ],
        ] {
            assert_eq!(
                response_cache_lifetime(&heuristic_test_response(200, &headers), Duration::ZERO),
                None,
                "{headers:?}",
            );
        }
    }

    #[test]
    fn remaining_heuristic_freshness_accounts_for_age_and_transport_delay() {
        let response = heuristic_test_response(200, &[
            ("date", "Fri, 06 Nov 2026 08:59:06 GMT"),
            ("last-modified", "Mon, 02 Nov 2026 11:57:20 GMT"),
            ("age", "1000"),
        ]);
        let now = crate::cookies::parse_http_date("Fri, 06 Nov 2026 08:59:06 GMT").unwrap();
        let delay = Duration::from_millis(200);
        assert_eq!(
            response_cache_lifetime_with_clock(&response, delay, || Some(now)),
            Some(Duration::from_secs(32490) - delay),
        );
        assert_eq!(
            response_cache_lifetime_with_clock(&response, delay, || Some(now + 2000)),
            Some(Duration::from_secs(31490)),
        );
        assert_eq!(
            response_cache_lifetime_with_clock(&response, Duration::from_secs(33490), || Some(now)),
            None,
        );
    }

}

#[cfg(test)]
mod ssrf_tests {
    use super::{
        is_forbidden_ip, merge_response_header, request_fetch_site, request_referrer, validate_url,
        CallbackRegistry, ObscuraHttpClient, ObscuraNetError, RequestCredentials, RequestMode,
        ResourceRequest, ResourceType, Response, SsrfGuardResolver,
    };
    use crate::cookies::CookieJar;
    use reqwest::dns::{Name, Resolve};
    use std::collections::HashMap;
    use std::net::IpAddr;
    use std::str::FromStr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use url::Url;

    fn ip(s: &str) -> IpAddr {
        IpAddr::from_str(s).unwrap()
    }

    // A response that repeats a header name (Link, Via, WWW-Authenticate, ...)
    // must not lose all but the last line. See #913.
    #[test]
    fn response_headers_preserve_duplicate_values() {
        let mut headers = HashMap::new();
        merge_response_header(&mut headers, "link".into(), "<a>; rel=preload".into());
        merge_response_header(&mut headers, "link".into(), "<b>; rel=preconnect".into());
        assert_eq!(
            headers.get("link").map(String::as_str),
            Some("<a>; rel=preload, <b>; rel=preconnect"),
            "duplicate header lines must be combined per RFC 9110, not dropped"
        );
    }

    // Set-Cookie must not be comma-folded (RFC 6265); the cookie jar captures
    // each line via get_all, so the map keeps it only as a presence signal.
    #[test]
    fn response_headers_do_not_fold_set_cookie() {
        let mut headers = HashMap::new();
        merge_response_header(&mut headers, "set-cookie".into(), "a=1".into());
        merge_response_header(&mut headers, "set-cookie".into(), "b=2".into());
        assert_eq!(
            headers.get("set-cookie").map(String::as_str),
            Some("b=2"),
            "Set-Cookie must stay a single (last) value, never comma-folded"
        );
    }

    #[test]
    fn ipv4_private_and_special_ranges_are_forbidden() {
        for s in [
            "127.0.0.1",
            "127.5.6.7",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254", // cloud-metadata endpoint
            "0.0.0.0",         // unspecified -> localhost (was a bypass)
            "255.255.255.255", // broadcast
            "192.0.2.1",       // documentation
        ] {
            assert!(is_forbidden_ip(ip(s)), "{s} should be forbidden");
        }
    }

    #[test]
    fn public_ipv4_is_allowed() {
        for s in ["1.1.1.1", "8.8.8.8", "93.184.216.34"] {
            assert!(!is_forbidden_ip(ip(s)), "{s} should be allowed");
        }
    }

    // SEC-401 / #810 — std's is_private() only covers RFC1918, so CGNAT and
    // other IANA special-purpose ranges (which host cloud metadata) must be
    // blocked explicitly, including their IPv4-mapped IPv6 forms.
    #[test]
    fn ipv4_cgnat_and_iana_special_ranges_are_forbidden() {
        for s in [
            "100.64.0.1",             // CGNAT / RFC 6598 start
            "100.100.100.200",        // Alibaba Cloud metadata (CGNAT)
            "100.127.255.255",        // CGNAT end
            "198.18.0.1",             // benchmarking / RFC 2544 start
            "198.19.255.255",         // benchmarking end
            "192.88.99.1",            // 6to4 relay anycast / RFC 7526
            "::ffff:100.100.100.200", // v4-mapped CGNAT
        ] {
            assert!(is_forbidden_ip(ip(s)), "{s} should be forbidden");
        }
    }

    // Addresses just outside those prefixes must stay allowed (no over-block).
    #[test]
    fn ipv4_addresses_adjacent_to_special_ranges_stay_allowed() {
        for s in [
            "100.63.255.255", // just below 100.64.0.0/10
            "100.128.0.0",    // just above 100.127.255.255
            "198.17.255.255", // just below 198.18.0.0/15
            "198.20.0.0",     // just above 198.19.255.255
            "192.88.98.255",  // just below 192.88.99.0/24
            "192.88.100.0",   // just above 192.88.99.0/24
        ] {
            assert!(!is_forbidden_ip(ip(s)), "{s} should be allowed");
        }
    }

    #[test]
    fn remaining_non_global_ipv4_ranges_are_forbidden_without_blocking_exceptions() {
        for s in [
            "0.1.2.3",
            "192.0.0.8",
            "192.0.0.192",
            "224.0.0.1",
            "239.255.255.255",
            "240.0.0.1",
            "255.255.255.254",
        ] {
            assert!(is_forbidden_ip(ip(s)), "{s} should be forbidden");
        }

        // IANA marks these specific protocol anycast addresses and these
        // special-purpose /24s globally reachable. Blocking them would be a
        // network compatibility regression, not an SSRF hardening win.
        for s in [
            "192.0.0.9",
            "192.0.0.10",
            "192.31.196.1",
            "192.52.193.1",
            "192.175.48.1",
        ] {
            assert!(!is_forbidden_ip(ip(s)), "{s} should be allowed");
        }
    }

    #[test]
    fn ipv6_loopback_ula_linklocal_and_mapped_are_forbidden() {
        for s in [
            "::1",                    // loopback
            "::",                     // unspecified
            "fc00::1",                // unique-local (was a bypass)
            "fd12:3456:789a::1",      // unique-local
            "fe80::1",                // link-local
            "::ffff:127.0.0.1",       // v4-mapped loopback (was a bypass)
            "::ffff:169.254.169.254", // v4-mapped metadata
        ] {
            assert!(is_forbidden_ip(ip(s)), "{s} should be forbidden");
        }
    }

    #[test]
    fn public_ipv6_is_allowed() {
        for s in [
            "2606:4700:4700::1111", // Cloudflare DNS
            "3ffe::1",               // below 3fff::/20
            "3fff:1000::1",          // above 3fff:fff::/20
        ] {
            assert!(!is_forbidden_ip(ip(s)), "{s} should be allowed");
        }
    }

    #[test]
    fn ipv6_translation_cannot_hide_forbidden_ipv4() {
        for s in [
            "2002:7f00:1::",       // 6to4 loopback
            "2002:a9fe:a9fe::",    // 6to4 link-local metadata
            "2002:6464:64c8::",    // 6to4 CGNAT metadata
            "64:ff9b::7f00:1",     // NAT64 loopback
            "64:ff9b::a9fe:a9fe",  // NAT64 link-local metadata
            "64:ff9b::6464:64c8",  // NAT64 CGNAT metadata
            "64:ff9b:1::1",        // local-use translation prefix
        ] {
            assert!(is_forbidden_ip(ip(s)), "{s} should be forbidden");
        }

        for s in ["2002:808:808::", "64:ff9b::808:808"] {
            assert!(!is_forbidden_ip(ip(s)), "{s} should be allowed");
        }
    }

    #[test]
    fn teredo_cannot_hide_a_forbidden_ipv4() {
        // RFC 4380: 2001:0::/32 embeds the Teredo server's IPv4 in bits
        // 32..64 and the client's public IPv4, bit-inverted, in the last 32
        // bits. Both are IPv4-in-IPv6 forms like NAT64 and 6to4.
        // Client 127.1.1.1 (inverted 80fe:fefe) behind server 65.54.227.120.
        assert!(is_forbidden_ip(ip("2001:0:4136:e378:8000:63bf:80fe:fefe")));
        // Client 10.0.0.1 (inverted f5ff:fffe).
        assert!(is_forbidden_ip(ip("2001:0:4136:e378:8000:63bf:f5ff:fffe")));
        // Server 10.0.0.1 with a public client.
        assert!(is_forbidden_ip(ip("2001:0:a00:1:8000:63bf:f7f7:f7f7")));
        // Public server and public client 8.8.8.8 (inverted f7f7:f7f7).
        assert!(!is_forbidden_ip(ip("2001:0:4136:e378:8000:63bf:f7f7:f7f7")));
    }

    #[test]
    fn native_non_global_ipv6_ranges_are_forbidden() {
        for s in [
            "100::1",       // discard-only
            "2001:db8::1",  // documentation
            "3fff::1",      // documentation
            "ff02::1",      // link-local multicast
            "ff0e::1",      // global-scope multicast
        ] {
            assert!(is_forbidden_ip(ip(s)), "{s} should be forbidden");
        }
    }

    #[test]
    fn private_network_denials_have_a_blocked_error_kind() {
        for text in ["http://127.0.0.1/", "http://localhost/", "http://[::1]/"] {
            assert!(matches!(validate_url(&Url::parse(text).unwrap(), false),
                Err(ObscuraNetError::Blocked(_))), "{text}");
        }
    }

    #[tokio::test]
    async fn typed_dns_policy_refusals_survive_transport_wrapping() {
        struct Resolver(bool);
        impl Resolve for Resolver {
            fn resolve(&self, _: Name) -> reqwest::dns::Resolving {
                let blocked = self.0;
                Box::pin(async move {
                    let error = if blocked {
                        ObscuraNetError::Blocked("test resolver denied the destination".into())
                    } else {
                        ObscuraNetError::Network("SSRF blocked: untrusted error text".into())
                    };
                    Err(error.into())
                })
            }
        }
        for blocked in [true, false] {
            let client = ObscuraHttpClient::new();
            client.client.set(reqwest::Client::builder().no_proxy()
                .dns_resolver(Arc::new(Resolver(blocked))).build().unwrap()).unwrap();
            let error = client.fetch(&Url::parse("http://policy.example.test/").unwrap()).await.unwrap_err();
            assert_eq!(matches!(error, ObscuraNetError::Blocked(_)), blocked, "{error}");
        }
    }

    #[test]
    fn validate_url_blocks_unspecified_and_allows_public() {
        // 0.0.0.0 previously slipped through validate_url's literal-host check.
        assert!(validate_url(&Url::parse("http://0.0.0.0:8080/").unwrap(), false).is_err());
        assert!(validate_url(&Url::parse("http://127.0.0.1/").unwrap(), false).is_err());
        assert!(validate_url(&Url::parse("http://example.com/").unwrap(), false).is_ok());
        assert!(
            validate_url(&Url::parse("http://[64:ff9b::7f00:1]/").unwrap(), false).is_err()
        );
        assert!(
            validate_url(&Url::parse("http://[2002:a9fe:a9fe::]/").unwrap(), false).is_err()
        );
        assert!(validate_url(&Url::parse("http://192.0.0.9/").unwrap(), false).is_ok());
        assert!(
            validate_url(&Url::parse("http://[64:ff9b::808:808]/").unwrap(), false).is_ok()
        );
        // The allow flag bypasses the guard (local-dev escape hatch).
        assert!(validate_url(&Url::parse("http://127.0.0.1/").unwrap(), true).is_ok());
    }

    #[test]
    fn resource_profiles_use_type_specific_fetch_metadata() {
        let document = Url::parse("https://app.example/page?q=1#fragment").unwrap();
        let image = ResourceRequest::subresource(ResourceType::Image, &document);
        assert_eq!(image.mode, RequestMode::NoCors);
        assert_eq!(image.credentials, RequestCredentials::Include);
        assert_eq!(image.destination(), "image");
        assert!(image.accept().starts_with("image/webp"));

        let stylesheet = ResourceRequest::subresource(ResourceType::Stylesheet, &document);
        assert_eq!(stylesheet.destination(), "style");
        assert_eq!(stylesheet.accept(), "text/css,*/*;q=0.1");

        let font = ResourceRequest::subresource(ResourceType::Font, &document);
        assert_eq!(font.mode, RequestMode::Cors);
        assert_eq!(font.credentials, RequestCredentials::SameOrigin);
        assert_eq!(font.destination(), "font");
        assert_eq!(font.accept(), "*/*");

        assert!(image.sends_credentials_to(
            &Url::parse("https://cdn.example/image.png").unwrap()
        ));
        assert!(font.sends_credentials_to(
            &Url::parse("https://app.example/font.woff2").unwrap()
        ));
        assert!(!font.sends_credentials_to(
            &Url::parse("https://cdn.example/font.woff2").unwrap()
        ));

        let module = ResourceRequest::module_script(&document, &document);
        assert_eq!(module.resource_type, ResourceType::Script);
        assert_eq!(module.mode, RequestMode::Cors);
        assert_eq!(module.credentials, RequestCredentials::SameOrigin);
        assert_eq!(module.destination(), "script");
        assert_eq!(module.accept(), "*/*");
        assert!(module.sends_credentials_to(
            &Url::parse("https://app.example/chunk.js").unwrap()
        ));
        assert!(!module.sends_credentials_to(
            &Url::parse("https://cdn.example/chunk.js").unwrap()
        ));
    }

    #[test]
    fn subresource_referrer_and_fetch_site_follow_default_browser_policy() {
        let source = Url::parse("https://user:secret@app.example/path?q=1#frag").unwrap();
        let request = ResourceRequest::subresource(ResourceType::Image, &source);
        let same_origin = Url::parse("https://app.example/image.png").unwrap();
        let cross_origin = Url::parse("https://cdn.example/image.png").unwrap();
        let downgrade = Url::parse("http://cdn.example/image.png").unwrap();

        assert_eq!(request_fetch_site(&request, &same_origin, false), "same-origin");
        assert_eq!(request_fetch_site(&request, &cross_origin, false), "cross-site");
        assert_eq!(
            request_referrer(Some(&source), &same_origin).as_deref(),
            Some("https://app.example/path?q=1")
        );
        assert_eq!(
            request_referrer(Some(&source), &cross_origin).as_deref(),
            Some("https://app.example/")
        );
        assert_eq!(request_referrer(Some(&source), &downgrade), None);
    }

    async fn http_fixture(
        responses: Vec<String>,
    ) -> (Url, tokio::sync::mpsc::UnboundedReceiver<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (request_tx, request_rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            for response in responses {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let mut request = Vec::new();
                let mut buffer = [0u8; 2048];
                loop {
                    let Ok(read) = stream.read(&mut buffer).await else {
                        return;
                    };
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..read]);
                    if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                        let length = head.lines().find_map(|line| line.strip_prefix("content-length:")
                            .map(|value| value.trim().parse::<usize>().unwrap())).unwrap_or(0);
                        if request.len() >= end + 4 + length { break; }
                    }
                }
                let _ = request_tx.send(String::from_utf8_lossy(&request).into_owned());
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });
        (
            Url::parse(&format!("http://{address}/resource")).unwrap(),
            request_rx,
        )
    }

    fn ok_response(headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn redirect_to_self() -> String {
        "HTTP/1.1 302 Found\r\nLocation: /resource\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_string()
    }

    async fn assert_image_negotiates_supported_format(stealth: bool) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = Url::parse(&format!("http://{}/image", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 2048];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).await.unwrap();
                assert_ne!(read, 0);
                request.extend_from_slice(&buffer[..read]);
            }
            let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
            let accept = request.lines().find_map(|line| line.strip_prefix("accept:")).unwrap();
            let ranges: Vec<_> = accept.split(',').map(|part| part.split(';').next().unwrap().trim()).collect();
            // This server prefers AVIF when allowed, with PNG as its supported fallback.
            let mime = if ranges.iter().any(|range| ["image/avif", "image/*", "*/*"].contains(range)) {
                "image/avif"
            } else if ranges.contains(&"image/png") {
                "image/png"
            } else {
                "application/octet-stream"
            };
            stream.write_all(ok_response(&format!("Content-Type: {mime}\r\n"), "image").as_bytes()).await.unwrap();
        });
        let request = ResourceRequest::subresource(ResourceType::Image, &target);
        let jar = Arc::new(CookieJar::new());
        #[cfg(feature = "stealth")]
        let response = if stealth {
            crate::StealthHttpClient::with_proxy(jar, None, true)
                .fetch_resource_with_callbacks(&target, request, None).await.unwrap()
        } else {
            ObscuraHttpClient::with_full_options(jar, None, true)
                .fetch_resource_with_callbacks(&target, request, None).await.unwrap()
        };
        #[cfg(not(feature = "stealth"))]
        let response = {
            assert!(!stealth);
            ObscuraHttpClient::with_full_options(jar, None, true)
                .fetch_resource_with_callbacks(&target, request, None).await.unwrap()
        };
        server.await.unwrap();
        assert_eq!(response.content_type(), Some("image/png"));
    }

    #[tokio::test]
    async fn image_request_negotiates_supported_format() {
        assert_image_negotiates_supported_format(false).await;
    }

    #[cfg(feature = "stealth")]
    #[tokio::test]
    async fn stealth_image_request_negotiates_supported_format() {
        assert_image_negotiates_supported_format(true).await;
    }

    async fn form_navigation_probe(
        stealth: bool, target: &Url, source: Option<&Url>, method: &str,
        body: Option<Vec<u8>>, jar: Arc<CookieJar>,
    ) -> Response {
        let headers = Some([("Origin".into(), "http://forged.example".into())].into());
        #[cfg(feature = "stealth")]
        if stealth {
            return crate::StealthHttpClient::with_proxy(jar, None, true)
                .fetch_navigation_request_from_document(target, method, body, headers, source, None)
                .await.unwrap();
        }
        assert!(!stealth);
        ObscuraHttpClient::with_full_options(jar, None, true)
            .fetch_navigation_request_from_document(target, method, body, headers, source, None)
            .await.unwrap()
    }

    async fn assert_form_navigation_metadata_and_redirects(stealth: bool) {
        let (target, mut received) = http_fixture(vec![ok_response("", "posted"), ok_response("", "direct")]).await;
        let source = target.join("/source?keep=1#fragment").unwrap();
        let jar = Arc::new(CookieJar::new());
        jar.set_cookie("confirm=fixture; Path=/; SameSite=Strict", &source);
        form_navigation_probe(stealth, &target, Some(&source), "POST",
            Some(b"confirm=a%2Bb&same=first&same=second".to_vec()), jar.clone()).await;
        let request = received.recv().await.unwrap();
        let (headers, body) = request.split_once("\r\n\r\n").unwrap();
        let headers = headers.to_ascii_lowercase();
        assert!(headers.starts_with("post /resource http/1.1"));
        assert!(headers.contains("sec-fetch-site: same-origin\r\n"));
        assert!(headers.contains("sec-fetch-mode: navigate\r\n"));
        assert!(headers.contains(&format!("origin: {}\r\n", source.origin().ascii_serialization())));
        assert!(headers.contains(&format!("referer: {}/source?keep=1\r\n", source.origin().ascii_serialization())));
        assert!(headers.contains("cookie: confirm=fixture\r\n"));
        assert!(headers.contains("content-type: application/x-www-form-urlencoded\r\n"));
        assert_eq!(body, "confirm=a%2Bb&same=first&same=second");
        form_navigation_probe(stealth, &target, None, "GET", None, jar).await;
        let direct = received.recv().await.unwrap().to_ascii_lowercase();
        assert!(direct.contains("sec-fetch-site: none\r\n"));
        assert!(!direct.contains("\r\norigin:"));
        assert!(!direct.contains("\r\nreferer:"));

        let (target, mut received) = http_fixture(vec![redirect_to_self(), ok_response("", "arrived")]).await;
        let source = target.join("/form").unwrap();
        form_navigation_probe(stealth, &target, Some(&source), "POST",
            Some(b"field=unchanged".to_vec()), Arc::new(CookieJar::new())).await;
        let post = received.recv().await.unwrap().to_ascii_lowercase();
        assert!(post.starts_with("post "));
        assert!(post.contains("sec-fetch-site: same-origin\r\n"));
        assert!(post.contains(&format!("origin: {}\r\n", source.origin().ascii_serialization())));
        let get = received.recv().await.unwrap().to_ascii_lowercase();
        assert!(get.starts_with("get "));
        assert!(get.contains("sec-fetch-site: same-origin\r\n"));
        assert!(!get.contains("\r\norigin:"));
        assert!(!get.contains("\r\ncontent-type:"));
    }

    async fn assert_form_navigation_downgrade_and_cross_site_cookies(stealth: bool) {
        let (target, mut received) = http_fixture(vec![
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            ok_response("", "arrived"),
        ]).await;
        let source = Url::parse("https://source.example/form?private=1").unwrap();
        let jar = Arc::new(CookieJar::new());
        jar.set_cookie("strict=private; Path=/; SameSite=Strict", &target);
        jar.set_cookie("lax=private; Path=/; SameSite=Lax", &target);
        form_navigation_probe(stealth, &target, Some(&source), "POST", Some(b"field=unchanged".to_vec()), jar).await;
        for _ in 0..2 {
            let request = received.recv().await.unwrap().to_ascii_lowercase();
            assert!(request.starts_with("post "));
            assert!(request.contains("sec-fetch-site: cross-site\r\n"));
            assert!(request.contains("origin: null\r\n"));
            assert!(!request.contains("\r\nreferer:"));
            assert!(!request.contains("\r\ncookie:"));
            assert!(request.ends_with("\r\n\r\nfield=unchanged"));
        }
    }

    async fn assert_form_navigation_cross_origin_return_taints_metadata(stealth: bool) {
        let (final_target, mut final_received) = http_fixture(vec![ok_response("", "arrived")]).await;
        let redirect = format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: {final_target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let (other_origin, mut other_received) = http_fixture(vec![redirect]).await;
        let source = final_target.join("/form?private=1#fragment").unwrap();
        form_navigation_probe(stealth, &other_origin, Some(&source), "POST",
            Some(b"field=unchanged".to_vec()), Arc::new(CookieJar::new())).await;
        let first = other_received.recv().await.unwrap().to_ascii_lowercase();
        assert!(first.contains(&format!("origin: {}\r\n", source.origin().ascii_serialization())));
        assert!(first.contains("sec-fetch-site: cross-site\r\n"));
        assert!(first.contains(&format!("referer: {}/\r\n", source.origin().ascii_serialization())));
        let returned = final_received.recv().await.unwrap().to_ascii_lowercase();
        assert!(returned.starts_with("post "));
        assert!(returned.contains("origin: null\r\n"));
        assert!(returned.contains("sec-fetch-site: cross-site\r\n"));
        assert!(returned.contains(&format!("referer: {}/\r\n", source.origin().ascii_serialization())));
        assert!(!returned.contains("private=1"));
        assert!(returned.ends_with("\r\n\r\nfield=unchanged"));
    }

    #[tokio::test]
    async fn form_navigation_metadata_and_redirects() {
        assert_form_navigation_metadata_and_redirects(false).await;
    }

    #[tokio::test]
    async fn form_navigation_downgrade_and_cross_site_cookies() {
        assert_form_navigation_downgrade_and_cross_site_cookies(false).await;
    }

    #[tokio::test]
    async fn form_navigation_cross_origin_return_taints_metadata() {
        assert_form_navigation_cross_origin_return_taints_metadata(false).await;
    }

    #[cfg(feature = "stealth")]
    #[tokio::test]
    async fn form_navigation_metadata_and_redirects_in_stealth() {
        assert_form_navigation_metadata_and_redirects(true).await;
    }

    #[cfg(feature = "stealth")]
    #[tokio::test]
    async fn form_navigation_downgrade_and_cross_site_cookies_in_stealth() {
        assert_form_navigation_downgrade_and_cross_site_cookies(true).await;
    }

    #[cfg(feature = "stealth")]
    #[tokio::test]
    async fn form_navigation_cross_origin_return_taints_metadata_in_stealth() {
        assert_form_navigation_cross_origin_return_taints_metadata(true).await;
    }

    // Browsers read a folded header line (obs-fold, RFC 9112 5.2) as part of
    // the line above. Some origins still fold long values: promodirect.com
    // sends its Content-Security-Policy over several lines, each continuation
    // after a bare LF and two spaces. httparse rejects the whole response
    // unless obs-fold is allowed.
    #[tokio::test]
    async fn navigation_accepts_a_folded_response_header() {
        let folded = "Content-Security-Policy: default-src 'self'\n  https://a.example\n  https://b.example\r\n";
        let (target, _rx) = http_fixture(vec![ok_response(folded, "folded")]).await;
        let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
        let response = client
            .fetch(&target)
            .await
            .expect("a folded header must not fail the response");
        assert_eq!(response.body, b"folded");
    }

    // WPT fetch/api/redirect/redirect-count: the 20th redirect must still be
    // followed, the 21st must fail. Guards the `0..=max_redirects` boundary in
    // fetch_with_profile_uncached; `0..max_redirects` regressed this to 19.
    #[tokio::test]
    async fn navigation_follows_twenty_redirects_but_not_twenty_one() {
        let mut pass: Vec<String> = (0..20).map(|_| redirect_to_self()).collect();
        pass.push(ok_response("", "arrived"));
        let (target, _rx) = http_fixture(pass).await;
        let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
        let response = client
            .fetch(&target)
            .await
            .expect("the 20th redirect must be followed");
        assert_eq!(response.body, b"arrived");

        let fail: Vec<String> = (0..21).map(|_| redirect_to_self()).collect();
        let (target, _rx) = http_fixture(fail).await;
        let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
        let err = client
            .fetch(&target)
            .await
            .expect_err("the 21st redirect must be too many");
        assert!(matches!(err, ObscuraNetError::TooManyRedirects(_)), "got {err:?}");
    }

    #[tokio::test]
    async fn cross_origin_font_sends_origin_and_omits_cross_origin_cookies() {
        let (target, mut received) = http_fixture(vec![ok_response(
            "Access-Control-Allow-Origin: *\r\nSet-Cookie: rejected=1; Path=/\r\n",
            "font",
        )])
        .await;
        let initiator = Url::parse("http://127.0.0.1:1/page").unwrap();
        let jar = Arc::new(CookieJar::new());
        jar.set_cookie("seed=1; Path=/", &target);
        let client = ObscuraHttpClient::with_full_options(jar.clone(), None, true);

        let response = client
            .fetch_resource_with_callbacks(
                &target,
                ResourceRequest::subresource(ResourceType::Font, &initiator),
                None,
            )
            .await
            .unwrap();
        assert_eq!(response.body, b"font");
        let request = received.recv().await.unwrap().to_ascii_lowercase();
        assert!(request.contains("origin: http://127.0.0.1:1\r\n"));
        assert!(request.contains("sec-fetch-mode: cors\r\n"));
        assert!(request.contains("sec-fetch-dest: font\r\n"));
        assert!(!request.contains("cookie:"));
        assert_eq!(jar.get_cookie_header_same_site(&target), "seed=1");
    }

    // #849 — the OBSCURA_FETCH_MAX_BODY_BYTES override #581 gave fetch()/XHR
    // must also reach the module-script cap; a large SPA bundle otherwise dies
    // silently at a hardcoded 32 MiB while fetch() of the same URL succeeds.
    // (nextest runs each test in its own process, so set_var cannot race.)
    #[test]
    fn module_script_cap_honours_the_fetch_body_env_override() {
        let u = Url::parse("https://example.com/app.mjs").unwrap();

        std::env::remove_var("OBSCURA_FETCH_MAX_BODY_BYTES");
        assert_eq!(
            ResourceRequest::module_script(&u, &u).max_response_bytes,
            32 * 1024 * 1024,
            "default module cap stays 32 MiB"
        );

        std::env::set_var("OBSCURA_FETCH_MAX_BODY_BYTES", "134217728");
        assert_eq!(
            ResourceRequest::module_script(&u, &u).max_response_bytes,
            128 * 1024 * 1024,
            "the env override must reach the module-script cap"
        );

        // Garbage stays on the default rather than panicking.
        std::env::set_var("OBSCURA_FETCH_MAX_BODY_BYTES", "not-a-number");
        assert_eq!(
            ResourceRequest::module_script(&u, &u).max_response_bytes,
            32 * 1024 * 1024,
        );
        std::env::remove_var("OBSCURA_FETCH_MAX_BODY_BYTES");
    }

    #[tokio::test]
    async fn cross_origin_module_uses_cors_script_profile_without_credentials() {
        let (target, mut received) = http_fixture(vec![ok_response(
            "Access-Control-Allow-Origin: *\r\nSet-Cookie: rejected=1; Path=/\r\n",
            "export default 1;",
        )])
        .await;
        let initiator = Url::parse("http://127.0.0.1:1/page").unwrap();
        let importing_module = target.join("/parent.js").unwrap();
        let jar = Arc::new(CookieJar::new());
        jar.set_cookie("seed=1; Path=/", &target);
        let client = ObscuraHttpClient::with_full_options(jar.clone(), None, true);

        let response = client
            .fetch_resource_with_callbacks(
                &target,
                ResourceRequest::module_script(&initiator, &importing_module),
                None,
            )
            .await
            .unwrap();
        assert_eq!(response.body, b"export default 1;");
        let request = received.recv().await.unwrap().to_ascii_lowercase();
        assert!(request.contains("origin: http://127.0.0.1:1\r\n"));
        assert!(request.contains("sec-fetch-mode: cors\r\n"));
        assert!(request.contains("sec-fetch-dest: script\r\n"));
        assert!(request.contains(&format!("referer: {}\r\n", importing_module)));
        assert!(!request.contains("cookie:"));
        assert_eq!(jar.get_cookie_header_same_site(&target), "seed=1");
    }

    #[tokio::test]
    async fn credentialed_cors_rejects_wildcard_and_accepts_exact_origin() {
        let initiator = Url::parse("http://127.0.0.1:1/page").unwrap();
        let wildcard = ok_response(
            "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Credentials: true\r\n",
            "blocked",
        );
        let exact = ok_response(
            "Access-Control-Allow-Origin: http://127.0.0.1:1\r\nAccess-Control-Allow-Credentials: true\r\nSet-Cookie: accepted=1; Path=/\r\n",
            "allowed",
        );
        let (target, mut received) = http_fixture(vec![wildcard, exact]).await;
        let jar = Arc::new(CookieJar::new());
        jar.set_cookie("seed=1; Path=/", &target);
        let client = ObscuraHttpClient::with_full_options(jar.clone(), None, true);
        let mut request = ResourceRequest::subresource(ResourceType::Image, &initiator);
        request.mode = RequestMode::Cors;
        request.credentials = RequestCredentials::Include;

        let error = client
            .fetch_resource_with_callbacks(&target, request.clone(), None)
            .await
            .unwrap_err();
        assert!(matches!(error, ObscuraNetError::Cors(_)));
        client
            .fetch_resource_with_callbacks(&target, request, None)
            .await
            .unwrap();

        let first = received.recv().await.unwrap().to_ascii_lowercase();
        let second = received.recv().await.unwrap().to_ascii_lowercase();
        assert!(first.contains("cookie: seed=1\r\n"));
        assert!(second.contains("cookie: seed=1\r\n"));
        let cookies = jar.get_cookie_header_same_site(&target);
        assert!(cookies.contains("seed=1"));
        assert!(cookies.contains("accepted=1"));
    }

    #[tokio::test]
    async fn same_origin_font_needs_no_cors_header_and_sends_cookies() {
        let (target, mut received) = http_fixture(vec![ok_response("", "same")]).await;
        let mut initiator = target.clone();
        initiator.set_path("/page");
        let jar = Arc::new(CookieJar::new());
        jar.set_cookie("same=1; Path=/", &target);
        let client = ObscuraHttpClient::with_full_options(jar, None, true);
        client
            .fetch_resource_with_callbacks(
                &target,
                ResourceRequest::subresource(ResourceType::Font, &initiator),
                None,
            )
            .await
            .unwrap();
        let request = received.recv().await.unwrap().to_ascii_lowercase();
        assert!(!request.contains("origin:"));
        assert!(request.contains("cookie: same=1\r\n"));
    }

    #[tokio::test]
    async fn accept_language_override_reaches_the_wire() {
        let (target, mut received) = http_fixture(vec![ok_response("", "ok")]).await;
        let client = ObscuraHttpClient::with_full_options(
            Arc::new(CookieJar::new()),
            None,
            true,
        );
        client.set_accept_language("de-DE,de;q=0.9").await;

        client.fetch(&target).await.unwrap();

        let request = received.recv().await.unwrap();
        assert!(
            request
                .lines()
                .any(|line| line.eq_ignore_ascii_case("accept-language: de-DE,de;q=0.9")),
            "request did not contain the configured Accept-Language header: {request}"
        );
    }

    #[tokio::test]
    async fn response_limits_reject_content_length_and_streamed_overflow() {
        let advertised = "HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n";
        let chunked = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\nabcd\r\n4\r\nefgh\r\n0\r\n\r\n";
        let (target, _) = http_fixture(vec![advertised.to_string(), chunked.to_string()]).await;
        let client = ObscuraHttpClient::with_full_options(
            Arc::new(CookieJar::new()),
            None,
            true,
        );
        let initiator = target.clone();
        let request = ResourceRequest::subresource(ResourceType::Image, &initiator)
            .with_max_response_bytes(6);

        for _ in 0..2 {
            let error = client
                .fetch_resource_with_callbacks(&target, request.clone(), None)
                .await
                .unwrap_err();
            assert!(matches!(
                error,
                ObscuraNetError::ResponseTooLarge { limit: 6, .. }
            ));
            assert_eq!(client.active_requests(), 0);
        }
    }

    async fn hanging_fixture() -> (Url, tokio::sync::oneshot::Receiver<()>) {
        use tokio::io::AsyncReadExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut buffer = [0u8; 2048];
            let _ = stream.read(&mut buffer).await;
            let _ = started_tx.send(());
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        });
        (
            Url::parse(&format!("http://{address}/hang")).unwrap(),
            started_rx,
        )
    }

    async fn cancelled_shared_fetch_fixture(
    ) -> (Url, tokio::sync::oneshot::Receiver<()>, Arc<AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let observed = requests.clone();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let mut first_stream = None;
            let mut started_tx = Some(started_tx);
            for index in 0..3 {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let mut request = [0u8; 2048];
                let _ = stream.read(&mut request).await;
                observed.fetch_add(1, Ordering::SeqCst);
                if index == 0 {
                    if let Some(started_tx) = started_tx.take() {
                        let _ = started_tx.send(());
                    }
                    // Hold the transport open until the leader task is
                    // cancelled. The next two connections prove both the
                    // waiting follower retry and a fresh cache leader work.
                    first_stream = Some(stream);
                    continue;
                }
                let body = "shared";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nCache-Control: public, max-age=3600\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len(),
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
            drop(first_stream);
        });
        (
            Url::parse(&format!("http://{address}/shared.js")).unwrap(),
            started_rx,
            requests,
        )
    }

    #[test]
    fn pooled_socket_survives_parked_owner_and_cancelled_load() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let runtime = || tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let io = runtime();
        let first = runtime();
        let second = runtime();
        let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
        // Hyper can race checkout against a new connection while its I/O task
        // returns the first socket to the pool. A second dial could succeed
        // in the listener backlog even though the fixture accepts only once.
        struct SingleDial(std::sync::Mutex<Option<std::net::SocketAddr>>);
        impl Resolve for SingleDial {
            fn resolve(&self, _: Name) -> reqwest::dns::Resolving {
                let Some(addr) = self.0.lock().unwrap().take() else {
                    return Box::pin(std::future::pending());
                };
                let addrs: reqwest::dns::Addrs = Box::new(std::iter::once(addr));
                Box::pin(std::future::ready(Ok(addrs)))
            }
        }
        let listener = io.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let addr = listener.local_addr().unwrap();
        let target = Url::parse(&format!("http://pool.test:{}/doc", addr.port())).unwrap();
        let resolver = SingleDial(std::sync::Mutex::new(Some(addr)));
        client.client.set(reqwest::Client::builder().no_proxy()
            .dns_resolver(Arc::new(resolver)).build().unwrap()).unwrap();
        client.set_transport_driver(io.handle().clone());
        let (stalled, started) = tokio::sync::oneshot::channel();
        let (stop, cancelled) = tokio::sync::oneshot::channel();
        let wait = Duration::from_secs(5);
        let driver = std::thread::spawn(move || io.block_on(async move {
            tokio::time::timeout(wait, async move {
                // Accept only once. A second TCP connection cannot satisfy the test.
                let (mut socket, _) = listener.accept().await.unwrap();
                for n in 0..3 {
                    let mut received = Vec::new();
                    while !received.ends_with(b"\r\n\r\n") {
                        received.push(socket.read_u8().await.unwrap());
                    }
                    if n == 2 { break; }
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").await.unwrap();
                }
                stalled.send(()).unwrap();
                let _ = cancelled.await;
            }).await.unwrap();
        }));
        // Runtime::block_on returns after the first request. Its driver stays
        // completely parked as the second owner tries the same pooled socket.
        for owner in [&first, &second] {
            let response = owner.block_on(async {
                tokio::time::timeout(wait, client.fetch(&target)).await.unwrap().unwrap()
            });
            assert_eq!(response.body, b"ok");
        }
        second.block_on(async {
            tokio::time::timeout(wait, async {
                tokio::select! {
                    result = client.fetch(&target) => panic!("unexpected response: {result:?}"),
                    ready = started => ready.unwrap(),
                }
            }).await.unwrap();
        });
        assert_eq!(client.active_requests(), 0);
        drop(first);
        drop(second);
        drop(client);
        stop.send(()).unwrap();
        driver.join().unwrap();
    }

    #[tokio::test]
    async fn cancellation_returns_active_requests_to_zero() {
        let (target, started) = hanging_fixture().await;
        let client = Arc::new(ObscuraHttpClient::with_full_options(
            Arc::new(CookieJar::new()),
            None,
            true,
        ));
        let task = tokio::spawn({
            let client = client.clone();
            async move { client.fetch(&target).await }
        });
        started.await.unwrap();
        assert_eq!(client.active_requests(), 1);
        task.abort();
        let _ = task.await;
        assert_eq!(client.active_requests(), 0);
    }

    #[tokio::test]
    async fn cancelled_shared_subresource_leader_wakes_follower_and_clears_slot() {
        let (target, started, network_requests) = cancelled_shared_fetch_fixture().await;
        let initiator = target.join("/page.html").unwrap();
        let request = ResourceRequest::subresource(ResourceType::Script, &initiator);
        let client = Arc::new(ObscuraHttpClient::with_full_options(
            Arc::new(CookieJar::new()),
            None,
            true,
        ));

        let leader = tokio::spawn({
            let client = client.clone();
            let target = target.clone();
            let request = request.clone();
            async move {
                client
                    .fetch_resource_with_callbacks(&target, request, None)
                    .await
            }
        });
        started.await.unwrap();

        let follower = tokio::spawn({
            let client = client.clone();
            let target = target.clone();
            let request = request.clone();
            async move {
                client
                    .fetch_resource_with_callbacks(&target, request, None)
                    .await
            }
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let follower_is_waiting = client
                    .resource_loader
                    .lock()
                    .unwrap()
                    .shared_fetches
                    .values()
                    .next()
                    .is_some_and(|sender| sender.receiver_count() > 0);
                if follower_is_waiting {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("follower did not join the shared fetch");

        leader.abort();
        let _ = leader.await;
        let response = tokio::time::timeout(Duration::from_secs(2), follower)
            .await
            .expect("follower remained blocked after leader cancellation")
            .unwrap()
            .unwrap();
        assert_eq!(response.body, b"shared");

        // The follower intentionally retried without populating the cache.
        // A subsequent request must be able to install a fresh leader, and
        // its successful response is then reusable.
        client
            .fetch_resource_with_callbacks(&target, request.clone(), None)
            .await
            .unwrap();
        client
            .fetch_resource_with_callbacks(&target, request, None)
            .await
            .unwrap();
        assert_eq!(network_requests.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn transport_timeout_returns_active_requests_to_zero() {
        let (target, started) = hanging_fixture().await;
        let mut client = ObscuraHttpClient::with_full_options(
            Arc::new(CookieJar::new()),
            None,
            true,
        );
        client.timeout = std::time::Duration::from_millis(25);
        let fetch = client.fetch(&target);
        let (_, result) = tokio::join!(started, fetch);
        assert!(result.is_err());
        assert_eq!(client.active_requests(), 0);
    }

    #[tokio::test]
    async fn callbacks_fire_once_across_redirects() {
        let redirect = "HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (target, _) = http_fixture(vec![redirect.to_string(), ok_response("", "done")]).await;
        let client = ObscuraHttpClient::with_full_options(
            Arc::new(CookieJar::new()),
            None,
            true,
        );
        let callbacks = CallbackRegistry::new();
        let requests = Arc::new(AtomicUsize::new(0));
        let responses = Arc::new(AtomicUsize::new(0));
        let request_count = requests.clone();
        callbacks.add_request(Arc::new(move |_| {
            request_count.fetch_add(1, Ordering::SeqCst);
        }));
        let response_count = responses.clone();
        callbacks.add_response(Arc::new(move |_, _| {
            response_count.fetch_add(1, Ordering::SeqCst);
        }));

        client
            .fetch_with_callbacks(&target, Some(&callbacks))
            .await
            .unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        assert_eq!(responses.load(Ordering::SeqCst), 1);
    }

    async fn cacheable_resource_fixture(
        status: u16,
        headers: &'static str,
    ) -> (Url, Arc<AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let observed = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let observed = observed.clone();
                tokio::spawn(async move {
                    let mut request = [0u8; 2048];
                    let _ = stream.read(&mut request).await;
                    observed.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    let body = "globalThis.__sharedRuns=(globalThis.__sharedRuns||0)+1;";
                    let response = format!(
                        "HTTP/1.1 {status} Test\r\nContent-Type: application/javascript\r\nContent-Length: {}\r\n{headers}Connection: close\r\n\r\n{body}",
                        body.len(),
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        (
            Url::parse(&format!("http://{address}/shared.js")).unwrap(),
            requests,
        )
    }

    #[tokio::test]
    async fn cacheable_identical_subresources_share_one_in_flight_request() {
        let (url, network_requests) = cacheable_resource_fixture(
            200,
            "Cache-Control: public, max-age=3600\r\nVary: Accept-Language\r\n",
        )
        .await;
        let initiator = url.join("/page.html").unwrap();
        let client = Arc::new(ObscuraHttpClient::with_full_options(
            Arc::new(CookieJar::new()),
            None,
            true,
        ));
        let callbacks = Arc::new(CallbackRegistry::new());
        let callback_requests = Arc::new(AtomicUsize::new(0));
        let callback_responses = Arc::new(AtomicUsize::new(0));
        let observed_requests = callback_requests.clone();
        callbacks.add_request(Arc::new(move |_| {
            observed_requests.fetch_add(1, Ordering::SeqCst);
        }));
        let observed_responses = callback_responses.clone();
        callbacks.add_response(Arc::new(move |_, _| {
            observed_responses.fetch_add(1, Ordering::SeqCst);
        }));

        let mut fetches = tokio::task::JoinSet::new();
        for _ in 0..32 {
            let client = client.clone();
            let callbacks = callbacks.clone();
            let url = url.clone();
            let request = ResourceRequest::subresource(ResourceType::Script, &initiator);
            fetches.spawn(async move {
                client
                    .fetch_resource_with_callbacks(&url, request, Some(&callbacks))
                    .await
                    .unwrap()
            });
        }
        let mut responses = Vec::new();
        while let Some(response) = fetches.join_next().await {
            responses.push(response.unwrap());
        }

        assert_eq!(responses.len(), 32);
        assert!(responses.iter().all(|response| response.status == 200));
        assert_eq!(network_requests.load(Ordering::SeqCst), 1);
        assert_eq!(callback_requests.load(Ordering::SeqCst), 32);
        assert_eq!(callback_responses.load(Ordering::SeqCst), 32);
    }

    #[tokio::test]
    async fn cacheable_identical_module_scripts_share_one_in_flight_request() {
        let (url, network_requests) = cacheable_resource_fixture(
            200,
            "Cache-Control: public, max-age=3600\r\n",
        )
        .await;
        let initiator = url.join("/app.js").unwrap();
        let client = Arc::new(ObscuraHttpClient::with_full_options(
            Arc::new(CookieJar::new()),
            None,
            true,
        ));

        let mut fetches = tokio::task::JoinSet::new();
        for _ in 0..16 {
            let client = client.clone();
            let url = url.clone();
            let request = ResourceRequest::module_script(&initiator, &initiator);
            fetches.spawn(async move {
                client
                    .fetch_resource_with_callbacks(&url, request, None)
                    .await
                    .unwrap()
            });
        }
        let mut responses = Vec::new();
        while let Some(response) = fetches.join_next().await {
            responses.push(response.unwrap());
        }

        assert_eq!(responses.len(), 16);
        assert!(responses.iter().all(|response| response.status == 200));
        assert_eq!(network_requests.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn distinct_subresource_urls_do_not_coalesce() {
        let (url, network_requests) =
            cacheable_resource_fixture(200, "Cache-Control: public, max-age=3600\r\n").await;
        let initiator = url.join("/page.html").unwrap();
        let client = Arc::new(ObscuraHttpClient::with_full_options(
            Arc::new(CookieJar::new()),
            None,
            true,
        ));

        let mut fetches = tokio::task::JoinSet::new();
        for index in 0..24 {
            let client = client.clone();
            let url = url.join(&format!("/distinct/{index}.js")).unwrap();
            let request = ResourceRequest::subresource(ResourceType::Script, &initiator);
            fetches.spawn(async move {
                client
                    .fetch_resource_with_callbacks(&url, request, None)
                    .await
                    .unwrap()
            });
        }
        let mut responses = Vec::new();
        while let Some(response) = fetches.join_next().await {
            responses.push(response.unwrap());
        }

        assert_eq!(responses.len(), 24);
        assert_eq!(network_requests.load(Ordering::SeqCst), 24);
    }

    #[tokio::test]
    async fn last_modified_only_subresource_is_reused_on_the_next_load() {
        let (url, network_requests) = cacheable_resource_fixture(
            200,
            "Last-Modified: Mon, 01 Jan 2018 00:00:00 GMT\r\n",
        )
        .await;
        let initiator = url.join("/page.html").unwrap();
        let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
        let request = ResourceRequest::subresource(ResourceType::Script, &initiator);
        for _ in 0..3 {
            let response = client
                .fetch_resource_with_callbacks(&url, request.clone(), None)
                .await
                .unwrap();
            assert_eq!(response.status, 200);
        }
        assert_eq!(network_requests.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn stale_last_modified_subresources_are_not_reused() {
        for headers in [
            "Last-Modified: Mon, 01 Jan 2018 00:00:00 GMT\r\nAge: 86400\r\n",
            "Date: Tue, 02 Jan 2018 00:00:00 GMT\r\nLast-Modified: Mon, 01 Jan 2018 00:00:00 GMT\r\n",
            "Date: Tue Jan  2 00:00:00 2018\r\nLast-Modified: Mon, 01 Jan 2018 00:00:00 GMT\r\n",
        ] {
            let (url, network_requests) = cacheable_resource_fixture(200, headers).await;
            let initiator = url.join("/page.html").unwrap();
            let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
            let request = ResourceRequest::subresource(ResourceType::Script, &initiator);
            for _ in 0..2 {
                let response = client
                    .fetch_resource_with_callbacks(&url, request.clone(), None)
                    .await
                    .unwrap();
                assert_eq!(response.status, 200);
            }
            assert_eq!(
                network_requests.load(Ordering::SeqCst),
                2,
                "{headers}",
            );
        }
    }

    #[tokio::test]
    async fn no_store_vary_star_and_error_responses_are_not_reused() {
        for (status, headers) in [
            (200, "Cache-Control: no-store\r\n"),
            (200, "Cache-Control: public, max-age=3600\r\nVary: *\r\n"),
            (500, "Cache-Control: public, max-age=3600\r\n"),
        ] {
            let (url, network_requests) = cacheable_resource_fixture(status, headers).await;
            let initiator = url.join("/page.html").unwrap();
            let client =
                ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
            let request = ResourceRequest::subresource(ResourceType::Script, &initiator);
            client
                .fetch_resource_with_callbacks(&url, request.clone(), None)
                .await
                .unwrap();
            client
                .fetch_resource_with_callbacks(&url, request, None)
                .await
                .unwrap();
            assert_eq!(
                network_requests.load(Ordering::SeqCst),
                2,
                "status={status} headers={headers:?}",
            );
        }
    }

    #[tokio::test]
    async fn authorization_and_cookie_bearing_requests_bypass_resource_cache() {
        for header in [
            ("Authorization", "Bearer secret"),
            ("Cookie", "session=secret"),
        ] {
            let (url, network_requests) =
                cacheable_resource_fixture(200, "Cache-Control: public, max-age=3600\r\n").await;
            let initiator = url.join("/page.html").unwrap();
            let client =
                ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
            client
                .set_extra_headers(HashMap::from([(
                    header.0.to_string(),
                    header.1.to_string(),
                )]))
                .await;
            let request = ResourceRequest::subresource(ResourceType::Script, &initiator);
            client
                .fetch_resource_with_callbacks(&url, request.clone(), None)
                .await
                .unwrap();
            client
                .fetch_resource_with_callbacks(&url, request, None)
                .await
                .unwrap();
            assert_eq!(
                network_requests.load(Ordering::SeqCst),
                2,
                "header={header:?}"
            );
        }
    }

    #[tokio::test]
    async fn resolver_blocks_hostname_that_resolves_to_loopback() {
        // localtest.me is a public DNS name that resolves to 127.0.0.1 — the
        // canonical DNS-rebinding test. The guard must reject it. If DNS is
        // unavailable the lookup itself errors (also Err), so the assertion
        // holds either way.
        let r = SsrfGuardResolver::new(false);
        let res = r.resolve(Name::from_str("localtest.me").unwrap()).await;
        assert!(res.is_err(), "localtest.me -> 127.0.0.1 must be blocked");
    }

    #[tokio::test]
    async fn resolver_does_not_ssrf_block_public_host() {
        // A public host must not be SSRF-blocked. Tolerate a no-network sandbox
        // by only failing on an actual SSRF rejection, not a lookup failure.
        let r = SsrfGuardResolver::new(false);
        match r.resolve(Name::from_str("example.com").unwrap()).await {
            Ok(_) => {}
            Err(e) => assert!(
                !e.to_string().contains("SSRF blocked"),
                "example.com wrongly SSRF-blocked: {e}"
            ),
        }
    }

    /// Mint a throwaway CA plus a 127.0.0.1 leaf it signed, and serve one
    /// canned HTTPS response with the leaf on an ephemeral port. Returns the
    /// port and the CA certificate as PEM.
    async fn https_fixture_with_private_ca() -> (u16, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();

        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf_params =
            rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
        let leaf_cert = leaf_params.signed_by(&leaf_key, &ca_cert, &ca_key).unwrap();

        let certs = vec![tokio_rustls::rustls::pki_types::CertificateDer::from(
            leaf_cert.der().to_vec(),
        )];
        let key = tokio_rustls::rustls::pki_types::PrivateKeyDer::Pkcs8(
            tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer::from(
                leaf_key.serialize_der(),
            ),
        );
        let config = tokio_rustls::rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(stream).await else {
                        return; // Handshake rejection is the point of one test.
                    };
                    let mut buf = [0u8; 1024];
                    let _ = tls.read(&mut buf).await;
                    let body = "private ca ok";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = tls.write_all(resp.as_bytes()).await;
                    let _ = tls.shutdown().await;
                });
            }
        });

        (port, ca_cert.pem())
    }

    // The two configured-roots tests set/rely on SSL_CERT_FILE, which is
    // cached once per process at client build. They are only correct under
    // `cargo nextest` (one process per test), the same constraint the whole
    // workspace already has.

    #[tokio::test]
    async fn configured_roots_trust_a_private_ca_via_ssl_cert_file() {
        let (port, ca_pem) = https_fixture_with_private_ca().await;
        let ca_file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(ca_file.path(), ca_pem).unwrap();
        std::env::set_var("SSL_CERT_FILE", ca_file.path());

        let client =
            ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
        let url = Url::parse(&format!("https://127.0.0.1:{port}/")).unwrap();
        let resp = client.fetch(&url).await.expect("private CA in SSL_CERT_FILE must be trusted");
        assert_eq!(resp.status, 200);
        assert_eq!(resp.text(), "private ca ok");
    }

    #[tokio::test]
    async fn configured_roots_trust_a_private_ca_via_ssl_cert_dir() {
        let (port, ca_pem) = https_fixture_with_private_ca().await;
        let ca_dir = tempfile::tempdir().unwrap();
        std::fs::write(ca_dir.path().join("private-ca.pem"), ca_pem).unwrap();
        std::env::set_var("SSL_CERT_DIR", ca_dir.path());

        let client =
            ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
        let url = Url::parse(&format!("https://127.0.0.1:{port}/")).unwrap();
        let resp = client
            .fetch(&url)
            .await
            .expect("private CA in SSL_CERT_DIR must be trusted");
        assert_eq!(resp.status, 200);
        assert_eq!(resp.text(), "private ca ok");
    }

    #[tokio::test]
    async fn private_ca_is_still_rejected_without_ssl_cert_file() {
        // The same fixture that the SSL_CERT_FILE test trusts must fail here. The
        // listener is reachable (same setup), so an Err can only be TLS.
        let (port, _ca_pem) = https_fixture_with_private_ca().await;
        let client =
            ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
        let url = Url::parse(&format!("https://127.0.0.1:{port}/")).unwrap();
        let error = client.fetch(&url).await.expect_err("unknown CA must be rejected");
        // The message must carry the TLS cause, not only "error sending request".
        let message = error.to_string();
        assert!(message.contains("invalid peer certificate"), "{message}");
    }

    #[test]
    fn error_chain_appends_each_source_once() {
        use std::fmt;

        #[derive(Debug)]
        struct Layer(&'static str, Option<Box<Layer>>);
        impl fmt::Display for Layer {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for Layer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                self.1.as_deref().map(|e| e as _)
            }
        }

        let leaf = Layer("certificate expired", None);
        // The middle layer already quotes the leaf, so the leaf is not repeated.
        let middle = Layer("tls: certificate expired", Some(Box::new(leaf)));
        let top = Layer("error sending request", Some(Box::new(middle)));
        assert_eq!(
            super::error_chain(&top),
            "error sending request: tls: certificate expired"
        );
        assert_eq!(super::error_chain(&Layer("alone", None)), "alone");
    }
}

#[cfg(test)]
mod cert_env_tests {
    use super::custom_cert_store_requested;
    use std::ffi::OsStr;

    #[test]
    fn empty_ssl_cert_env_is_treated_as_unset() {
        // Set-but-empty must NOT request a custom store: for the stealth client
        // that would replace the webpki roots with a near-empty default-paths
        // store and break all HTTPS.
        assert!(!custom_cert_store_requested(Some(OsStr::new("")), None));
        assert!(!custom_cert_store_requested(None, Some(OsStr::new(""))));
        assert!(!custom_cert_store_requested(
            Some(OsStr::new("")),
            Some(OsStr::new(""))
        ));
        // Genuinely unset: no custom store.
        assert!(!custom_cert_store_requested(None, None));
        // Set and non-empty: build the custom store (behavior unchanged).
        assert!(custom_cert_store_requested(
            Some(OsStr::new("/etc/corp/ca.pem")),
            None
        ));
        assert!(custom_cert_store_requested(
            None,
            Some(OsStr::new("/etc/ssl/certs"))
        ));
    }
}

#[cfg(test)]
mod file_access_tests {
    use super::{fetch_file_url, ObscuraHttpClient};
    use crate::cookies::CookieJar;
    use std::sync::Arc;
    use url::Url;

    fn fixture() -> (tempfile::TempDir, Url) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.html");
        std::fs::write(&path, "local-secret").unwrap();
        let url = Url::from_file_path(&path).unwrap();
        (dir, url)
    }

    // The gate lives in the loader, so a caller that never checks the flag
    // still cannot read a local file.
    #[tokio::test]
    async fn loader_refuses_file_urls_without_the_opt_in() {
        let (_dir, url) = fixture();
        let error = fetch_file_url(&url, 1024, false)
            .await
            .expect_err("file:// must be refused without allow_file_access")
            .to_string();
        assert!(error.contains("allow-file-access"), "{error}");
    }

    #[tokio::test]
    async fn loader_reads_file_urls_with_the_opt_in() {
        let (_dir, url) = fixture();
        let response = fetch_file_url(&url, 1024, true).await.expect("opted in");
        assert_eq!(response.body, b"local-secret");
        assert_eq!(response.headers.get("content-type").unwrap(), "text/html");
    }

    #[tokio::test]
    async fn client_fetch_follows_its_file_access_setting() {
        let (_dir, url) = fixture();
        let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, false);
        assert!(client.fetch(&url).await.is_err());
        client.set_allow_file_access(true);
        assert_eq!(client.fetch(&url).await.unwrap().body, b"local-secret");
        client.set_allow_file_access(false);
        assert!(client.fetch(&url).await.is_err());
    }
}

#[cfg(test)]
mod proxy_validation_tests {
    use super::*;

    #[test]
    fn proxy_validation_accepts_explicit_and_schemeless_addresses() {
        for proxy in [
            "http://proxy.example:8080",
            "https://user:pass@[::1]:8443",
            "socks5://127.0.0.1:1080",
            "socks5h://user:p@ss@127.0.0.1",
            "proxy.example:8080",
            "user:pass@proxy.example:8080",
        ] {
            validate_proxy_url(proxy).unwrap_or_else(|err| panic!("{proxy}: {err}"));
        }
    }

    #[test]
    fn proxy_validation_never_echoes_malformed_input() {
        for bad in [
            "",
            "   ",
            "http://",
            "http://user:topsecret@:badport",
            "http://topsecret:badport",
            "ftp://user:topsecret@proxy.example:21",
            &format!("http://topsecret:{}@proxy.example:8080", "a".repeat(70_000)),
        ] {
            let err = validate_proxy_url(bad).expect_err("must reject invalid proxy");
            assert!(matches!(err, ObscuraNetError::InvalidProxy(_)), "got {err:?}");
            assert!(!err.to_string().contains("topsecret"), "{err}");
        }
    }

    #[tokio::test]
    async fn invalid_proxy_never_connects_to_origin() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        for proxy in ["http://[broken", "ftp://proxy.example:21"] {
            let jar = Arc::new(CookieJar::new());
            let client = ObscuraHttpClient::with_full_options(jar.clone(), Some(proxy), true);
            let requests = async {
                assert!(matches!(client.request_client().await, Err(ObscuraNetError::InvalidProxy(_))));
                assert!(matches!(client.fetch(&url).await, Err(ObscuraNetError::InvalidProxy(_))));

                #[cfg(feature = "stealth")]
                {
                    let client = crate::StealthHttpClient::with_proxy(jar, Some(proxy), true);
                    assert!(matches!(client.fetch(&url).await, Err(ObscuraNetError::InvalidProxy(_))));
                    let result = client.send_single("GET", &url, &HashMap::new(), &[], false, false).await;
                    assert!(matches!(result, Err(ObscuraNetError::InvalidProxy(_))));
                }
            };
            tokio::select! {
                _ = listener.accept() => panic!("origin was contacted despite invalid proxy"),
                result = tokio::time::timeout(Duration::from_secs(2), requests) => result.unwrap(),
            }
        }
    }

    #[tokio::test]
    async fn accept_ch_ignores_non_trustworthy_plain_http_origins() {
        let client = ObscuraHttpClient::new();
        let plain_http = Url::parse("http://example.com/page").unwrap();
        let mut resp_headers = reqwest::header::HeaderMap::new();
        resp_headers.insert(
            HeaderName::from_static("accept-ch"),
            HeaderValue::from_static("Sec-CH-UA-Platform-Version, Sec-CH-UA-Arch"),
        );
        client.record_accept_ch(&plain_http, &resp_headers).await;
        let ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0.0.0 Safari/537.36";
        let headers = client
            .high_entropy_client_hint_headers(
                &plain_http,
                ua,
                "\"Not:A-Brand\";v=\"99\", \"Chromium\";v=\"145\"",
            )
            .await;
        assert!(headers.is_empty(), "plain HTTP non-loopback must not emit high-entropy hints");
    }
}
