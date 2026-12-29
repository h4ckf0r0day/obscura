//! Synchronous XMLHttpRequest, adapted from @shahzadaliofficial's Obscura PR #1437.
//! The page runs on a current-thread runtime. Use a separate lazy I/O runtime
//! and isolate-local pool, so a blocked send never depends on the page polling
//! sockets. Limit this path to same-origin HTTP(S) reads. Intercepted requests
//! must fail closed because their resolver can need the blocked page thread.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, Weak, atomic::Ordering};
use std::time::Duration;
use std::{cell::RefCell, rc::Rc};

use base64::Engine as _;
use deno_core::{OpState, op2, v8};
use obscura_net::{
    CallbackRegistry, CookieJar, ObscuraHttpClient, RequestInfo, ResourceType, Response,
    SameSiteContext,
};
use url::Url;

use super::{
    BASE64, CachedNetworkResponseBody, FETCH_REDIRECT_LIMIT, FetchCredentials, JsNetworkEvent,
    MAX_FETCHED_URLS, PageInFlightGuard, RealmStates, SharedState, fetch_max_body_bytes,
    fetch_timeout, glob_match, next_fetch_request_id, push_capped, push_js_network_event,
    read_body_capped, realm_state, record_network_completion, should_intercept_url, storage_origin,
    url_matches_cdp_pattern, validate_fetch_url, visible_response_headers,
};

struct Pool {
    owner: Weak<ObscuraHttpClient>,
    client: Arc<ObscuraHttpClient>,
}

fn sync_client(state: &mut OpState, owner: &Arc<ObscuraHttpClient>) -> Arc<ObscuraHttpClient> {
    let key = Arc::downgrade(owner);
    if let Some(pool) = state.try_borrow::<Pool>().filter(|p| p.owner.ptr_eq(&key)) {
        return pool.client.clone();
    }
    // Use the regular transport builder, including proxy, trust roots, guarded
    // DNS and manual redirects. Never reuse connections across contexts.
    let client = Arc::new(ObscuraHttpClient::with_full_options(
        owner.cookie_jar.clone(),
        owner.proxy_url(),
        owner.allow_private_network,
    ));
    state.put(Pool {
        owner: key,
        client: client.clone(),
    });
    client
}

struct SyncRequest {
    worker_script: bool,
    url: Url,
    origin: String,
    method: reqwest::Method,
    headers: HashMap<String, String>,
    owner: Arc<ObscuraHttpClient>,
    client: Arc<ObscuraHttpClient>,
    cookie_jar: Option<Arc<CookieJar>>,
    callbacks: Option<Arc<CallbackRegistry>>,
    blocked: Vec<String>,
    intercepted: Option<Vec<String>>,
}

impl SyncRequest {
    fn allowed(&self, url: &Url) -> bool {
        let target = url.as_str();
        url.username().is_empty()
            && url.password().is_none()
            && url.origin().ascii_serialization() == self.origin
            && validate_fetch_url(url, self.owner.allow_private_network).is_ok()
            && !(self.owner.block_trackers
                && url
                    .host_str()
                    .is_some_and(obscura_net::blocklist::is_blocked))
            && !self.blocked.iter().any(|pattern| {
                target.contains(pattern.as_str())
                    || glob_match(pattern, target)
                    || url_matches_cdp_pattern(pattern, target)
            })
            && !self
                .intercepted
                .as_ref()
                .is_some_and(|patterns| should_intercept_url(true, patterns, target))
    }

    async fn transport(self) -> Option<Response> {
        let client = self.client.request_client().await.ok()?;
        let mut current = self.url.clone();
        let mut redirected_from = Vec::new();
        let mut info = RequestInfo {
            url: current.clone(),
            method: self.method.to_string(),
            headers: self.headers.clone(),
            resource_type: if self.worker_script { ResourceType::Script } else { ResourceType::Xhr },
        };
        let user_agent = self.owner.user_agent.read().await.clone();
        loop {
            if !self.allowed(&current) || self.owner.interceptor.read().await.is_some() {
                return None;
            }
            if redirected_from.is_empty() {
                if let Some(callbacks) = &self.callbacks {
                    callbacks.fire_request(&info).await;
                }
            }
            let mut request = client
                .request(self.method.clone(), current.clone())
                .header(reqwest::header::USER_AGENT, &user_agent);
            for (key, value) in &self.headers {
                request = request.header(key.as_str(), value.as_str());
            }
            if let Some(jar) = &self.cookie_jar {
                let cookie = jar.get_cookie_header_in_context(&current, SameSiteContext::SameSite);
                if !cookie.is_empty() {
                    request = request.header(reqwest::header::COOKIE, cookie);
                }
            }
            let response = request.send().await.ok()?;
            if let Some(jar) = &self.cookie_jar {
                for value in response.headers().get_all(reqwest::header::SET_COOKIE) {
                    if let Ok(cookie) = value.to_str() {
                        jar.set_cookie(cookie, &current);
                    }
                }
            }
            let status = response.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if let Some(location) = response.headers().get(reqwest::header::LOCATION) {
                    if redirected_from.len() >= FETCH_REDIRECT_LIMIT {
                        return None;
                    }
                    let mut next = current.join(location.to_str().ok()?).ok()?;
                    next.set_fragment(None);
                    redirected_from.push(current);
                    current = next;
                    continue;
                }
            }
            let headers = response
                .headers()
                .iter()
                .map(|(key, value)| {
                    (
                        key.to_string(),
                        value.to_str().unwrap_or_default().to_string(),
                    )
                })
                .collect();
            let body = read_body_capped(response, fetch_max_body_bytes())
                .await
                .ok()?;
            info.url = current.clone();
            let result = Response {
                url: current,
                status,
                headers,
                body,
                redirected_from,
            };
            if let Some(callbacks) = &self.callbacks {
                callbacks.fire_response(&info, &result).await;
            }
            return Some(result);
        }
    }
}

fn run_blocking(request: SyncRequest) -> Option<Response> {
    static RUNTIME: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    let runtime = RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("obscura-sync-xhr")
                .enable_all()
                .build()
                .ok()
        })
        .as_ref()?;
    let deadline = fetch_timeout().min(request.owner.timeout);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let task = runtime.spawn(async move {
        let result = tokio::time::timeout(deadline, request.transport())
            .await
            .ok()
            .flatten();
        let _ = tx.send(result);
    });
    rx.recv_timeout(deadline + Duration::from_millis(100))
        .unwrap_or_else(|_| {
            task.abort();
            None
        })
}

#[op2]
#[string]
pub(super) fn op_fetch_url_sync(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    #[string] url: String,
    #[string] method: String,
    #[string] headers_json: String,
    frame_id: u32,
    worker_script: bool,
) -> String {
    let failed = String::new;
    if !matches!(method.as_str(), "GET" | "HEAD") {
        return failed();
    }
    // A retained realm may outlive its document. Recheck the whole frame
    // ownership chain when send() runs, not just at open().
    if frame_id != 0
        && state
            .try_borrow::<Rc<RefCell<RealmStates>>>()
            .and_then(|registry| registry.borrow().frame_timers_active(frame_id))
            != Some(true)
    {
        return failed();
    }
    let Ok(mut url) = Url::parse(&url) else {
        return failed();
    };
    url.set_fragment(None);
    let Ok(mut headers) = serde_json::from_str::<HashMap<String, String>>(&headers_json) else {
        return failed();
    };
    headers.retain(|key, _| {
        let k = key.to_ascii_lowercase();
        !k.starts_with("sec-")
            && !k.starts_with("proxy-")
            && !matches!(
                k.as_str(),
                "cookie"
                    | "cookie2"
                    | "origin"
                    | "referer"
                    | "host"
                    | "user-agent"
                    | "connection"
                    | "content-length"
                    | "transfer-encoding"
                    | "upgrade"
                    | "trailer"
                    | "te"
                    | "expect"
                    | "x-http-method"
                    | "x-http-method-override"
                    | "x-method-override"
            )
    });
    let origin = {
        let realm = realm_state(scope, state);
        let realm = realm.borrow();
        if realm.frame_id != frame_id || realm.sandbox_opaque_origin {
            return failed();
        }
        let origin = storage_origin(&realm).to_string();
        origin
    };
    let page = state.borrow::<SharedState>().clone();
    let request = {
        let mut gs = page.borrow_mut();
        #[cfg(feature = "stealth")]
        if gs.stealth_client.is_some() {
            return failed();
        }
        let Some(owner) = gs.http_client.clone() else {
            return failed();
        };
        let request = SyncRequest {
            worker_script,
            origin,
            url: url.clone(),
            headers,
            method: if method == "GET" {
                reqwest::Method::GET
            } else {
                reqwest::Method::HEAD
            },
            client: sync_client(state, &owner),
            owner,
            cookie_jar: gs.cookie_jar.clone(),
            callbacks: gs.callbacks.clone(),
            blocked: gs.blocked_urls.clone(),
            intercepted: gs
                .intercept_enabled
                .then(|| gs.intercept_url_patterns.clone()),
        };
        if !request.allowed(&url) {
            return failed();
        }
        push_capped(&mut gs.fetched_urls, url.to_string(), MAX_FETCHED_URLS);
        request
    };
    let mut event = JsNetworkEvent {
        request_id: next_fetch_request_id(),
        intercepted: false,
        url: url.to_string(),
        method,
        resource_type: if worker_script { "Script" } else { "XHR" }.into(),
        status: 0,
        response_headers: HashMap::new(),
        body_size: 0,
        timestamp: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64(),
        error_text: Some("net::ERR_FAILED".into()),
    };
    let in_flight = |counter: Arc<std::sync::atomic::AtomicU32>| {
        counter.fetch_add(1, Ordering::Relaxed);
        PageInFlightGuard(counter)
    };
    let _page = in_flight(page.borrow().page_in_flight.clone());
    let _context = in_flight(request.owner.in_flight.clone());
    let Some(response) = run_blocking(request) else {
        push_js_network_event(&mut page.borrow_mut(), event);
        return failed();
    };
    event.url = response.url.to_string();
    event.status = response.status;
    event.body_size = response.body.len();
    event.response_headers = response.headers;
    event.error_text = None;
    let result = if worker_script {
        // Classic script imports always decode UTF-8. Keep the original bytes
        // for CDP, but avoid a Base64 round trip through the worker realm.
        #[derive(serde::Serialize)]
        struct Script<'a> {
            status: u16,
            mime: Option<&'a str>,
            source: &'a str,
        }
        let bytes = response.body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&response.body);
        let source = String::from_utf8_lossy(bytes);
        serde_json::to_string(&Script {
            status: event.status,
            mime: event.response_headers.get("content-type").map(String::as_str),
            source: &source,
        }).unwrap_or_default()
    } else {
        serde_json::json!({
            "status": event.status,
            "statusText": reqwest::StatusCode::from_u16(event.status).ok()
                .and_then(|status| status.canonical_reason()).unwrap_or(""),
            "url": event.url,
            "headers": visible_response_headers(&event.response_headers, false, FetchCredentials::SameOrigin),
            "bodyBase64": BASE64.encode(&response.body),
        }).to_string()
    };
    record_network_completion(&mut page.borrow_mut(), event, |event| {
        CachedNetworkResponseBody::Raw {
            bytes: response.body,
            content_type: event.response_headers.get("content-type").cloned(),
        }
    });
    result
}
