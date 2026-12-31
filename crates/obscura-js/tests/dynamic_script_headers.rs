//! Regression tests for issue #40, defect 3: a dynamically injected script must
//! be fetched with the headers a browser sends for a script subresource.
//!
//! The server below records the raw request head of every response, so the
//! test checks the browser script headers that actually reached the wire.

use std::io::{Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use obscura_js::runtime::ObscuraJsRuntime;
use obscura_net::{CookieJar, ObscuraHttpClient};

const SCRIPT_BODY: &str = "globalThis.dynamicScriptLoaded = 1;";
const NAVIGATION_USER_AGENT: &str = "ObscuraScriptHeaderTest/1.0";

/// A local HTTP server that records the raw request head of every request it
/// answers. `respond` builds the whole response for each request.
fn spawn_recording_server_on(
    host: &str,
    respond: impl Fn() -> String + Send + 'static,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind(format!("{host}:0")).expect("bind local test server");
    let origin = format!("http://{}", listener.local_addr().expect("local address"));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let head = read_request_head(&mut stream);
            if head.is_empty() {
                continue;
            }
            captured.lock().expect("request log").push(head);
            let _ = stream.write_all(respond().as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Write);
        }
    });
    (origin, requests)
}

fn spawn_recording_server(
    respond: impl Fn() -> String + Send + 'static,
) -> (String, Arc<Mutex<Vec<String>>>) {
    spawn_recording_server_on("127.0.0.1", respond)
}

fn read_request_head(stream: &mut TcpStream) -> String {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buffer).into_owned()
}

fn script_response() -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        SCRIPT_BODY.len(),
        SCRIPT_BODY
    )
}

/// Value of a header in a recorded request head, if the request sent it.
fn header_value(request: &str, name: &str) -> Option<String> {
    request
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim().to_string())
}

/// How many times a header was sent in a recorded request head.
fn header_count(request: &str, name: &str) -> usize {
    request
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .filter(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .count()
}

fn header_names(request: &str) -> Vec<String> {
    request
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .map(|(key, _)| key.trim().to_ascii_lowercase())
        .collect()
}

async fn runtime_for(document_url: &str) -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(
        "<!doctype html><html><head></head><body></body></html>",
    ));
    runtime.set_url(document_url);
    let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
    client.set_user_agent(NAVIGATION_USER_AGENT).await;
    runtime.set_http_client(Arc::new(client));
    runtime.run_page_init();
    runtime
}

/// Injects a classic script element and resolves once it has loaded.
async fn inject_script(runtime: &mut ObscuraJsRuntime, src: &str) {
    let source = format!(
        r#"(async () => {{
            await new Promise((resolve, reject) => {{
                const script = document.createElement('script');
                script.src = {src:?};
                script.onload = () => resolve(true);
                script.onerror = () => reject(new Error('dynamic script failed to load'));
                document.head.appendChild(script);
            }});
            return globalThis.dynamicScriptLoaded === 1;
        }})()"#
    );
    let value = runtime
        .evaluate_for_cdp(&source, true, true)
        .await
        .expect("dynamic script evaluation")
        .value
        .expect("dynamic script value");
    assert_eq!(
        value,
        serde_json::json!(true),
        "the injected script must run"
    );
}

fn only_request(requests: &Arc<Mutex<Vec<String>>>) -> String {
    let logged = requests.lock().expect("request log").clone();
    assert_eq!(
        logged.len(),
        1,
        "expected exactly one request, got {logged:?}"
    );
    logged.into_iter().next().expect("recorded request")
}

/// A script loaded from the document's own origin carries the full browser
/// script subresource header set.
#[tokio::test(flavor = "current_thread")]
async fn a_same_origin_dynamic_script_is_fetched_with_browser_script_headers() {
    let (origin, requests) = spawn_recording_server(script_response);
    let document_url = format!("{origin}/page");
    let mut runtime = runtime_for(&document_url).await;

    inject_script(&mut runtime, &format!("{origin}/dynamic.js")).await;

    let request = only_request(&requests);
    assert_eq!(
        header_value(&request, "accept").as_deref(),
        Some("*/*"),
        "a script subresource is requested with `Accept: */*`: {request}"
    );
    assert_eq!(
        header_value(&request, "referer").as_deref(),
        Some(document_url.as_str()),
        "a same-origin script subresource carries the document URL as Referer: {request}"
    );
    assert_eq!(
        header_value(&request, "sec-fetch-dest").as_deref(),
        Some("script"),
        "a script subresource declares `Sec-Fetch-Dest: script`: {request}"
    );
    assert_eq!(
        header_value(&request, "sec-fetch-mode").as_deref(),
        Some("no-cors"),
        "a script subresource declares `Sec-Fetch-Mode: no-cors`: {request}"
    );
    assert_eq!(
        header_value(&request, "sec-fetch-site").as_deref(),
        Some("same-origin"),
        "a script served by the document's own origin is `same-origin`: {request}"
    );
    assert_eq!(
        header_value(&request, "user-agent").as_deref(),
        Some(NAVIGATION_USER_AGENT),
        "a script subresource uses the navigation's User-Agent: {request}"
    );
    for name in [
        "accept",
        "referer",
        "sec-fetch-dest",
        "sec-fetch-mode",
        "sec-fetch-site",
    ] {
        assert_eq!(
            header_count(&request, name),
            1,
            "`{name}` must be sent exactly once: {request}"
        );
    }
}

/// A script on another origin of the same site is `same-site`, and the
/// Referer is trimmed to the document origin exactly as a browser's default
/// referrer policy does.
#[tokio::test(flavor = "current_thread")]
async fn a_same_site_dynamic_script_reports_same_site_and_trims_the_referer() {
    let (document_origin, _document_requests) = spawn_recording_server(script_response);
    let (script_origin, script_requests) = spawn_recording_server(script_response);
    let document_url = format!("{document_origin}/page");
    let mut runtime = runtime_for(&document_url).await;

    inject_script(&mut runtime, &format!("{script_origin}/dynamic.js")).await;

    let request = only_request(&script_requests);
    assert_eq!(
        header_value(&request, "sec-fetch-site").as_deref(),
        Some("same-site"),
        "another origin of the same site is `same-site`: {request}"
    );
    assert_eq!(
        header_value(&request, "referer").as_deref(),
        Some(format!("{document_origin}/").as_str()),
        "a cross-origin script subresource carries only the document origin: {request}"
    );
    assert_eq!(
        header_value(&request, "sec-fetch-dest").as_deref(),
        Some("script"),
        "a script subresource declares `Sec-Fetch-Dest: script`: {request}"
    );
    assert_eq!(
        header_value(&request, "sec-fetch-mode").as_deref(),
        Some("no-cors"),
        "a script subresource declares `Sec-Fetch-Mode: no-cors`: {request}"
    );
    assert_eq!(
        header_value(&request, "accept").as_deref(),
        Some("*/*"),
        "a script subresource is requested with `Accept: */*`: {request}"
    );
}

/// A script on another site is `cross-site`.
#[tokio::test(flavor = "current_thread")]
async fn a_cross_site_dynamic_script_reports_cross_site() {
    let (document_origin, _document_requests) = spawn_recording_server(script_response);
    let (script_origin, script_requests) = spawn_recording_server_on("127.0.0.2", script_response);
    let document_url = format!("{document_origin}/page");
    let mut runtime = runtime_for(&document_url).await;

    inject_script(&mut runtime, &format!("{script_origin}/dynamic.js")).await;

    let request = only_request(&script_requests);
    assert_eq!(
        header_value(&request, "sec-fetch-site").as_deref(),
        Some("cross-site"),
        "another site is `cross-site`: {request}"
    );
    assert_eq!(
        header_value(&request, "referer").as_deref(),
        Some(format!("{document_origin}/").as_str()),
        "a cross-site script subresource carries only the document origin: {request}"
    );
    assert_eq!(
        header_value(&request, "sec-fetch-dest").as_deref(),
        Some("script"),
        "a script subresource declares `Sec-Fetch-Dest: script`: {request}"
    );
}

/// Every hop of a redirected script fetch is re-evaluated against the document
/// URL, and a hop that left the document's origin never claims `same-origin`.
#[tokio::test(flavor = "current_thread")]
async fn a_redirected_dynamic_script_recomputes_the_site_per_hop() {
    let (final_origin, final_requests) = spawn_recording_server(script_response);
    let location = format!("{final_origin}/final.js");
    let (redirect_origin, redirect_requests) = spawn_recording_server(move || {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    });
    let document_url = format!("{redirect_origin}/page");
    let mut runtime = runtime_for(&document_url).await;

    inject_script(&mut runtime, &format!("{redirect_origin}/dynamic.js")).await;

    let first = only_request(&redirect_requests);
    assert_eq!(
        header_value(&first, "sec-fetch-site").as_deref(),
        Some("same-origin"),
        "the first hop is served by the document's own origin: {first}"
    );
    let second = only_request(&final_requests);
    assert_eq!(
        header_value(&second, "sec-fetch-site").as_deref(),
        Some("same-site"),
        "a redirected hop is classified against the document, never upgraded to same-origin: {second}"
    );
    assert_eq!(
        header_value(&second, "referer").as_deref(),
        Some(format!("{redirect_origin}/").as_str()),
        "the Referer stays the document across a redirect: {second}"
    );
    assert_eq!(
        header_value(&second, "sec-fetch-dest").as_deref(),
        Some("script"),
        "a script subresource declares `Sec-Fetch-Dest: script`: {second}"
    );
}

async fn assert_script_redirect_back_to_document(host: &str, expected_site: &str) {
    let (document_origin, document_requests) = spawn_recording_server(script_response);
    let location = format!("{document_origin}/script.js");
    let (redirect_origin, redirect_requests) = spawn_recording_server(move || {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    });
    let redirect_url = redirect_origin.replace("127.0.0.1", host);
    let mut runtime = runtime_for(&format!("{document_origin}/page?private=1")).await;
    inject_script(&mut runtime, &format!("{redirect_url}/redirect.js")).await;

    let first = only_request(&redirect_requests);
    assert_eq!(header_value(&first, "sec-fetch-site").as_deref(), Some(expected_site));
    let final_request = only_request(&document_requests);
    assert_eq!(header_value(&final_request, "sec-fetch-site").as_deref(), Some(expected_site));
    assert_eq!(
        header_value(&final_request, "referer").as_deref(),
        Some(format!("{document_origin}/").as_str()),
        "a redirect through another origin must not reveal the document path: {final_request}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_same_site_redirect_back_to_the_document_keeps_its_site_and_referrer() {
    assert_script_redirect_back_to_document("127.0.0.1", "same-site").await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_cross_site_redirect_back_to_the_document_keeps_its_site_and_referrer() {
    assert_script_redirect_back_to_document("localhost", "cross-site").await;
}

/// A destination that is not a script keeps sending exactly what it sent
/// before: the script subresource headers belong to script requests only.
#[tokio::test(flavor = "current_thread")]
async fn a_plain_fetch_does_not_gain_script_headers() {
    let (origin, requests) = spawn_recording_server(script_response);
    let document_url = format!("{origin}/page");
    let mut runtime = runtime_for(&document_url).await;

    let value = runtime
        .evaluate_for_cdp(
            r#"(async () => (await fetch("/data.js")).text())()"#,
            true,
            true,
        )
        .await
        .expect("fetch evaluation")
        .value
        .expect("fetch value");
    assert_eq!(value, serde_json::json!(SCRIPT_BODY));

    let request = only_request(&requests);
    for name in [
        "referer",
        "sec-fetch-dest",
        "sec-fetch-mode",
        "sec-fetch-site",
    ] {
        assert!(
            !header_names(&request).iter().any(|sent| sent == name),
            "a non-script destination must not send `{name}`: {request}"
        );
    }
    // The transport already sends its own `Accept: */*` for every request;
    // a non-script destination must keep exactly that one header.
    assert_eq!(
        header_count(&request, "accept"),
        1,
        "a non-script destination must keep the single transport `Accept`: {request}"
    );
    assert_eq!(
        header_value(&request, "accept").as_deref(),
        Some("*/*"),
        "a non-script destination must not change the transport `Accept`: {request}"
    );
}

async fn runtime_with_jar(document_url: &str, jar: Arc<CookieJar>) -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(
        "<!doctype html><html><head></head><body></body></html>",
    ));
    runtime.set_url(document_url);
    runtime.set_cookie_jar(Arc::clone(&jar));
    let client = ObscuraHttpClient::with_full_options(jar, None, true);
    client.set_user_agent(NAVIGATION_USER_AGENT).await;
    runtime.set_http_client(Arc::new(client));
    runtime.run_page_init();
    runtime
}

/// Cross-origin, same-site classic dynamic scripts (e.g. JSONP against an API
/// subdomain) must include same-site cookies and persist Set-Cookie headers
/// into the shared jar per HTML/Fetch specs.
#[tokio::test(flavor = "current_thread")]
async fn a_same_site_dynamic_script_sends_and_stores_cookies() {
    let (document_origin, _document_requests) = spawn_recording_server(script_response);
    let (api_origin, api_requests) = spawn_recording_server(|| {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nSet-Cookie: jsonp_tk=fresh_token; Path=/; Max-Age=3600\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            SCRIPT_BODY.len(),
            SCRIPT_BODY
        )
    });
    let document_url = format!("{document_origin}/page");
    let jar = Arc::new(CookieJar::new());
    jar.set_cookie(
        "sid=existing_session; Path=/; SameSite=Lax",
        &url::Url::parse(&document_url).expect("parse document url"),
    );
    let mut runtime = runtime_with_jar(&document_url, Arc::clone(&jar)).await;

    inject_script(&mut runtime, &format!("{api_origin}/jsonp.js?v=1")).await;
    let doc_cookie = runtime
        .evaluate_for_cdp("document.cookie", true, true)
        .await
        .expect("document.cookie eval")
        .value
        .expect("document.cookie value");
    let doc_cookie_str = doc_cookie.as_str().expect("document.cookie string");
    assert!(
        doc_cookie_str.contains("jsonp_tk=fresh_token"),
        "Set-Cookie from cross-origin same-site dynamic script must be persisted to document.cookie: {doc_cookie_str}"
    );

    inject_script(&mut runtime, &format!("{api_origin}/jsonp.js?v=2")).await;
    let logged = api_requests.lock().expect("request log").clone();
    assert_eq!(logged.len(), 2, "expected two JSONP script requests");
    let first_cookie = header_value(&logged[0], "cookie").unwrap_or_default();
    assert!(
        first_cookie.contains("sid=existing_session"),
        "first same-site dynamic script request must carry existing same-site cookie: {}",
        logged[0]
    );
    let second_cookie = header_value(&logged[1], "cookie").unwrap_or_default();
    assert!(
        second_cookie.contains("jsonp_tk=fresh_token") && second_cookie.contains("sid=existing_session"),
        "second same-site dynamic script request must carry cookie persisted from first response: {}",
        logged[1]
    );
}

/// Cross-site classic dynamic scripts remain bound by SameSite filtering and
/// must not leak SameSite=Lax cookies across sites.
#[tokio::test(flavor = "current_thread")]
async fn a_cross_site_dynamic_script_respects_samesite_lax() {
    let (document_origin, _document_requests) = spawn_recording_server(script_response);
    let (third_party_origin, third_party_requests) = spawn_recording_server(script_response);
    let cross_site_origin = third_party_origin.replace("127.0.0.1", "localhost");
    let document_url = format!("{document_origin}/page");
    let jar = Arc::new(CookieJar::new());
    jar.set_cookie(
        "third_lax=must_not_send; Path=/; SameSite=Lax",
        &url::Url::parse(&format!("{cross_site_origin}/")).expect("parse cross-site url"),
    );
    let mut runtime = runtime_with_jar(&document_url, jar).await;

    inject_script(&mut runtime, &format!("{cross_site_origin}/third.js")).await;
    let request = only_request(&third_party_requests);
    let cookie_header = header_value(&request, "cookie").unwrap_or_default();
    assert!(
        !cookie_header.contains("third_lax=must_not_send"),
        "cross-site dynamic script must not leak SameSite=Lax cookie: {request}"
    );
}

/// Dynamic classic scripts honor the `crossorigin` attribute per HTML spec:
/// `anonymous` uses CORS + same-origin credentials (omitting cross-origin cookies),
/// while `use-credentials` uses CORS + include credentials.
#[tokio::test(flavor = "current_thread")]
async fn a_dynamic_script_honors_crossorigin_attribute_credentials_and_mode() {
    let (document_origin, _document_requests) = spawn_recording_server(script_response);
    let doc_origin_for_anon = document_origin.clone();
    let (anon_origin, anon_requests) = spawn_recording_server(move || {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nAccess-Control-Allow-Origin: {doc_origin_for_anon}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            SCRIPT_BODY.len(),
            SCRIPT_BODY
        )
    });
    let doc_origin_for_cred = document_origin.clone();
    let (cred_origin, cred_requests) = spawn_recording_server(move || {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nAccess-Control-Allow-Origin: {doc_origin_for_cred}\r\nAccess-Control-Allow-Credentials: true\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            SCRIPT_BODY.len(),
            SCRIPT_BODY
        )
    });

    let document_url = format!("{document_origin}/page");
    let jar = Arc::new(CookieJar::new());
    jar.set_cookie(
        "sid=cors_session; Path=/; SameSite=Lax",
        &url::Url::parse(&document_url).expect("parse document url"),
    );
    let mut runtime = runtime_with_jar(&document_url, jar).await;

    let anon_url = format!("{anon_origin}/anon.js");
    let cred_url = format!("{cred_origin}/cred.js");
    let source = format!(
        r#"(async () => {{
            const load = (src, co) => new Promise((resolve, reject) => {{
                const s = document.createElement('script');
                s.crossOrigin = co;
                s.src = src;
                s.onload = () => resolve(true);
                s.onerror = () => reject(new Error('failed: ' + src));
                document.head.appendChild(s);
            }});
            await load({anon_url:?}, 'anonymous');
            await load({cred_url:?}, 'use-credentials');
            return true;
        }})()"#
    );
    let value = runtime
        .evaluate_for_cdp(&source, true, true)
        .await
        .expect("crossorigin script eval")
        .value
        .expect("crossorigin script value");
    assert_eq!(value, serde_json::json!(true));

    let anon_req = only_request(&anon_requests);
    assert_eq!(header_value(&anon_req, "sec-fetch-mode").as_deref(), Some("cors"));
    assert!(
        header_value(&anon_req, "cookie").is_none(),
        "crossorigin=anonymous must not send cookies to a different origin: {anon_req}"
    );

    let cred_req = only_request(&cred_requests);
    assert_eq!(header_value(&cred_req, "sec-fetch-mode").as_deref(), Some("cors"));
    let cred_cookie = header_value(&cred_req, "cookie").unwrap_or_default();
    assert!(
        cred_cookie.contains("sid=cors_session"),
        "crossorigin=use-credentials must send same-site cookies: {cred_req}"
    );
}
