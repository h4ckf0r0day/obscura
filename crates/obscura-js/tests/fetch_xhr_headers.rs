//! Regression tests: fetch() and XMLHttpRequest must send browser script
//! request headers on the wire, on both the regular reqwest client and the
//! stealth wreq client (without the emulation profile's navigation defaults).

use std::io::{Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use obscura_js::runtime::ObscuraJsRuntime;
use obscura_net::{CookieJar, ObscuraHttpClient};

const USER_AGENT: &str = "ObscuraFetchHeaderTest/1.0";

fn spawn_recording_server(
    respond: impl Fn() -> String + Send + 'static,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local test server");
    let origin = format!("http://{}", listener.local_addr().expect("local address"));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let head = read_request_with_body(&mut stream);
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

fn read_request_with_body(stream: &mut TcpStream) -> String {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    let head_end = loop {
        if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break Some(pos + 4);
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break None,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    };
    if let Some(end) = head_end {
        let headers = String::from_utf8_lossy(&buffer[..end]).to_lowercase();
        let content_length = headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(k, _)| k.trim() == "content-length")
            .and_then(|(_, v)| v.trim().parse::<usize>().ok())
            .unwrap_or(0);
        let mut remaining = content_length.saturating_sub(buffer.len() - end);
        while remaining > 0 {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    remaining = remaining.saturating_sub(read);
                    buffer.extend_from_slice(&chunk[..read]);
                }
            }
        }
    }
    String::from_utf8_lossy(&buffer).into_owned()
}

fn json_response(extra_headers: &str) -> String {
    let body = "{\"ok\":true}";
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n{body}",
        body.len()
    )
}

fn header_value(request: &str, name: &str) -> Option<String> {
    request
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim().to_string())
}

fn header_count(request: &str, name: &str) -> usize {
    request
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .filter(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .count()
}

async fn runtime_for(document_url: &str) -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(
        "<!doctype html><html><head></head><body></body></html>",
    ));
    runtime.set_url(document_url);
    let jar = Arc::new(CookieJar::new());
    let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
    client.set_user_agent(USER_AGENT).await;
    runtime.set_http_client(Arc::new(client));
    #[cfg(feature = "stealth")]
    {
        let stealth = obscura_net::StealthHttpClient::with_proxy(jar, None, true);
        runtime.set_stealth_client(Arc::new(stealth));
    }
    runtime.run_page_init();
    runtime
}

async fn run_js(runtime: &mut ObscuraJsRuntime, source: &str) {
    let result = runtime
        .evaluate_for_cdp(source, true, true)
        .await
        .expect("evaluate fetch/xhr script");
    assert!(
        !result.thrown,
        "fetch/xhr script threw: {:?}",
        result.description
    );
}

fn only_request(requests: &Arc<Mutex<Vec<String>>>) -> String {
    let logged = requests.lock().expect("request log").clone();
    assert_eq!(logged.len(), 1, "expected one request, got {logged:?}");
    logged.into_iter().next().expect("recorded request")
}

fn assert_fetch_metadata(request: &str, site: &str, mode: &str, referer: &str) {
    assert_eq!(
        header_value(request, "sec-fetch-site").as_deref(),
        Some(site),
        "Sec-Fetch-Site mismatch: {request}"
    );
    assert_eq!(
        header_value(request, "sec-fetch-mode").as_deref(),
        Some(mode),
        "Sec-Fetch-Mode mismatch: {request}"
    );
    assert_eq!(
        header_value(request, "sec-fetch-dest").as_deref(),
        Some("empty"),
        "Sec-Fetch-Dest must be empty for fetch/XHR: {request}"
    );
    assert_eq!(
        header_count(request, "sec-fetch-mode"),
        1,
        "Sec-Fetch-Mode must be sent once, not duplicated: {request}"
    );
    assert_eq!(
        header_count(request, "sec-fetch-site"),
        1,
        "Sec-Fetch-Site must be sent once, not duplicated: {request}"
    );
    assert_eq!(
        header_value(request, "accept").as_deref(),
        Some("*/*"),
        "Accept must default to */*: {request}"
    );
    assert_eq!(
        header_value(request, "referer").as_deref(),
        Some(referer),
        "Referer mismatch: {request}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn same_origin_fetch_post_sends_cors_fetch_metadata_on_wire() {
    let (origin, requests) = spawn_recording_server(|| json_response(""));
    let document_url = format!("{origin}/next/transactions?view=1#top");
    let expected_referer = format!("{origin}/next/transactions?view=1");
    let mut runtime = runtime_for(&document_url).await;

    run_js(
        &mut runtime,
        &format!(
            r#"fetch({url:?}, {{
                method: 'POST',
                headers: {{'content-type': 'application/json', 'X-XSRF-TOKEN': 'tok'}},
                body: '{{"a":1}}'
            }}).then(r => r.text())"#,
            url = format!("{origin}/api/v4/order/list")
        ),
    )
    .await;

    let request = only_request(&requests);
    assert_fetch_metadata(&request, "same-origin", "cors", &expected_referer);
    assert_eq!(
        header_value(&request, "x-xsrf-token").as_deref(),
        Some("tok"),
        "caller custom header preserved: {request}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn same_origin_xhr_post_sends_cors_fetch_metadata_on_wire() {
    let (origin, requests) = spawn_recording_server(|| json_response(""));
    let document_url = format!("{origin}/next/transactions");
    let mut runtime = runtime_for(&document_url).await;

    run_js(
        &mut runtime,
        &format!(
            r#"new Promise((resolve, reject) => {{
                const x = new XMLHttpRequest();
                x.open('POST', {url:?});
                x.setRequestHeader('content-type', 'application/json');
                x.onload = () => resolve(x.status);
                x.onerror = () => reject(new Error('xhr failed'));
                x.send('{{}}');
            }})"#,
            url = format!("{origin}/api/v4/order/list")
        ),
    )
    .await;

    let request = only_request(&requests);
    assert_fetch_metadata(&request, "same-origin", "cors", &document_url);
}

#[tokio::test(flavor = "current_thread")]
async fn explicit_accept_header_wins_over_default_and_is_not_duplicated() {
    let (origin, requests) = spawn_recording_server(|| json_response(""));
    let document_url = format!("{origin}/page");
    let mut runtime = runtime_for(&document_url).await;

    run_js(
        &mut runtime,
        &format!(
            r#"fetch({url:?}, {{headers: {{'Accept': 'application/json'}}}}).then(r => r.text())"#,
            url = format!("{origin}/api/list")
        ),
    )
    .await;

    let request = only_request(&requests);
    assert_eq!(
        header_value(&request, "accept").as_deref(),
        Some("application/json"),
        "explicit Accept must win: {request}"
    );
    assert_eq!(header_count(&request, "accept"), 1, "Accept sent once: {request}");
}

#[tokio::test(flavor = "current_thread")]
async fn cross_origin_port_fetch_uses_same_site_and_origin_referer() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local test server");
    let origin = format!("http://{}", listener.local_addr().expect("local address"));
    let doc_origin = "http://127.0.0.1:1".to_string();
    let doc_url = format!("{doc_origin}/dashboard/page?secret=1");
    let allow_origin = doc_origin.clone();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let head = read_request_with_body(&mut stream);
            if head.is_empty() {
                continue;
            }
            captured.lock().expect("request log").push(head);
            let body = "{\"ok\":true}";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: {allow_origin}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Write);
        }
    });

    let mut runtime = runtime_for(&doc_url).await;
    run_js(
        &mut runtime,
        &format!("fetch({url:?}, {{method: 'GET'}}).then(r => r.text())", url = format!("{origin}/api/data")),
    )
    .await;

    let request = only_request(&requests);
    assert_eq!(
        header_value(&request, "sec-fetch-site").as_deref(),
        Some("same-site"),
        "same IP, different port is same-site: {request}"
    );
    assert_eq!(
        header_value(&request, "sec-fetch-mode").as_deref(),
        Some("cors")
    );
    assert_eq!(
        header_value(&request, "referer").as_deref(),
        Some("http://127.0.0.1:1/"),
        "cross-origin referrer is trimmed to document origin: {request}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn no_cors_fetch_sets_sec_fetch_mode_no_cors() {
    let (origin, requests) = spawn_recording_server(|| json_response(""));
    let document_url = format!("{origin}/page");
    let mut runtime = runtime_for(&document_url).await;

    run_js(
        &mut runtime,
        &format!(
            r#"fetch({url:?}, {{mode: 'no-cors'}}).then(r => r.text()).catch(e => 'cors-err')"#,
            url = format!("{origin}/api/no-cors")
        ),
    )
    .await;

    let request = only_request(&requests);
    assert_eq!(
        header_value(&request, "sec-fetch-mode").as_deref(),
        Some("no-cors"),
        "no-cors mode reflected in Sec-Fetch-Mode: {request}"
    );
    assert_eq!(
        header_value(&request, "sec-fetch-dest").as_deref(),
        Some("empty")
    );
}


#[tokio::test(flavor = "current_thread")]
async fn multiple_fetch_and_xhr_methods_all_carry_script_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind methods server");
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let head = read_request_with_body(&mut stream);
            if head.is_empty() {
                continue;
            }
            let is_head = head.starts_with("HEAD ");
            captured.lock().expect("log").push(head);
            let body = if is_head { "" } else { "{\"ok\":true}" };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Write);
        }
    });

    let document_url = format!("{origin}/dashboard/page");
    let mut runtime = runtime_for(&document_url).await;

    for method in ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"] {
        let extra = if method == "GET" || method == "HEAD" {
            String::new()
        } else {
            ", body: '{\"a\":1}'".to_string()
        };
        let fetch_js = format!(
            "fetch({url}, {{method: {m:?}, headers: {{'content-type': 'application/json', 'X-Test-Csrf': 'abc'}}{extra}}}).then(r => r.text())",
            url = serde_json::to_string(&format!("{origin}/api/methods")).unwrap(),
            m = method,
        );
        run_js(&mut runtime, &fetch_js).await;

        let xhr_body = if method == "GET" || method == "HEAD" { "null" } else { "'{}'" };
        let xhr_js = format!(
            "new Promise((resolve, reject) => {{ const x = new XMLHttpRequest(); x.open({m:?}, {url}); x.onload = () => resolve(x.status); x.onerror = () => reject(new Error('xhr failed')); x.send({b}); }})",
            m = method,
            url = serde_json::to_string(&format!("{origin}/api/methods")).unwrap(),
            b = xhr_body,
        );
        run_js(&mut runtime, &xhr_js).await;
    }

    let logged = requests.lock().expect("log").clone();
    // 12 requests: 6 fetch + 6 XHR (no CORS preflight for same-origin).
    assert_eq!(logged.len(), 12, "expected 12 method requests, got {}", logged.len());
    for req in &logged {
        assert_fetch_metadata(req, "same-origin", "cors", &document_url);
        assert_eq!(header_count(req, "accept"), 1, "Accept once: {req}");
    }
}
