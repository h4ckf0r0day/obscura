// Regression for issue #406: requests initiated by page JS (fetch/XHR/dynamic
// resource) must emit Network.requestWillBeSent / responseReceived so
// Puppeteer/Playwright `page.on('request'|'response')` observe them. On main
// only the static navigation subresources surfaced; a `fetch()` fired from the
// page produced no CDP Network event, so clients captured zero XHR/JSON
// responses (this is also the root cause of the Aviasales half of #394).

use obscura_cdp::dispatch::{dispatch, CdpContext};
use obscura_cdp::types::CdpRequest;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

// Serves an HTML page that fetches /api/start.json, which redirects to the
// JSON response at /api/data.json.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..24 {
            let (mut socket, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..]);
                if req.starts_with("GET /api/start.json") {
                    let resp = "HTTP/1.1 302 Found\r\nLocation: /api/data.json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = socket.write_all(resp.as_bytes()).await;
                    return;
                }
                if req.starts_with("POST /api/see-other") || req.starts_with("POST /api/preserve") {
                    let status = if req.contains("see-other") { "303 See Other" } else { "307 Temporary Redirect" };
                    let resp = format!("HTTP/1.1 {status}\r\nLocation: /api/data.json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    let _ = socket.write_all(resp.as_bytes()).await;
                    return;
                }
                if req.starts_with("GET /api/missing.json") {
                    let body = r#"{"error":"missing"}"#;
                    let response = format!("HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = socket.write_all(response.as_bytes()).await;
                    return;
                }
                let (ct, body) = if req.starts_with("GET /api/data.json") {
                    ("application/json", "{\"value\":42}")
                } else {
                    (
                        "text/html",
                        r#"<html><head></head><body>
<div id="r">stage1</div>
<script>
window.__done = new Promise(function (resolve) {
  fetch("/api/start.json")
    .then(function (r) { return r.json(); })
    .then(function (d) { document.getElementById("r").textContent = "got:" + d.value; resolve("ok"); })
    .catch(function (e) { resolve("err:" + e); });
});
</script>
</body></html>"#,
                    )
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/")
}

async fn serve_binary_fetch() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..16 {
            let (mut socket, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]);
                let (content_type, body): (Option<&str>, Vec<u8>) = if request.starts_with("GET /bytes.bin") {
                    (Some("application/octet-stream"), (0u8..=255).collect())
                } else if request.starts_with("GET /ascii.bin") {
                    (Some("application/octet-stream"), b"ABC".to_vec())
                } else if request.starts_with("GET /invalid.txt") {
                    (Some("text/plain"), vec![0xff])
                } else if request.starts_with("GET /win1252.txt") {
                    (Some("text/plain; charset=windows-1252"), vec![0x80])
                } else if request.starts_with("GET /legacy-euro.txt") {
                    (Some("text/plain; charset=windows-1252"), "€".as_bytes().to_vec())
                } else if request.starts_with("GET /gbk.txt") {
                    (Some("text/plain; charset=gbk"), vec![0xd6, 0xd0, 0xce, 0xc4])
                } else if request.starts_with("GET /invalid.json") {
                    (Some("application/json"), vec![0xff])
                } else if request.starts_with("GET /legacy-module.js") {
                    (Some("application/javascript; charset=windows-1252"), b"export const value='caf\xe9';".to_vec())
                } else if request.starts_with("GET /legacy.js") {
                    (Some("application/x-javascript"), b"legacy()".to_vec())
                } else if request.starts_with("GET /legacy.css") {
                    (Some("text/css"), vec![0xff])
                } else if request.starts_with("GET /no-type") {
                    (None, vec![0x81, 0x8d])
                } else if request.starts_with("GET /empty.json") {
                    (Some("application/json"), Vec::new())
                } else if request.starts_with("GET /empty-no-type") {
                    (None, Vec::new())
                } else {
                    (
                        Some("text/html"),
                        br#"<script>Promise.all([
                          fetch('/bytes.bin').then(r => r.arrayBuffer()),
                          fetch('/ascii.bin').then(r => r.arrayBuffer()),
                          fetch('/invalid.txt').then(r => r.text()),
                          fetch('/win1252.txt').then(r => r.text()),
                          fetch('/legacy-euro.txt').then(r => r.arrayBuffer()),
                          fetch('/gbk.txt').then(r => r.text()),
                          fetch('/invalid.json').then(r => r.arrayBuffer()),
                          fetch('/legacy.js').then(r => r.text()),
                          fetch('/legacy.css').then(r => r.text()),
                          fetch('/no-type').then(r => r.arrayBuffer()),
                          fetch('/empty.json').then(r => r.text()),
                          fetch('/empty-no-type').then(r => r.text())
                        ]).then(() => { globalThis.__done = true; });</script>"#.to_vec(),
                    )
                };
                let content_type = content_type
                    .map(|value| format!("Content-Type: {value}\r\n"))
                    .unwrap_or_default();
                let header = format!(
                    "HTTP/1.1 200 OK\r\n{content_type}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len(),
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&body).await;
            });
        }
    });
    format!("http://{addr}/")
}

async fn cdp(ctx: &mut CdpContext, id: u64, method: &str, params: Value, session_id: &str) -> Value {
    let resp = dispatch(
        &CdpRequest {
            id,
            method: method.to_string(),
            params,
            session_id: Some(session_id.to_string()),
        },
        ctx,
    )
    .await;
    assert!(resp.error.is_none(), "CDP {method} failed: {:?}", resp.error);
    resp.result.unwrap_or_else(|| json!({}))
}

// Collect the request URLs from every Network.requestWillBeSent currently
// queued in ctx.pending_events, then clear the queue.
fn drain_request_urls(ctx: &mut CdpContext) -> Vec<String> {
    let urls = ctx
        .pending_events
        .iter()
        .filter(|e| e.method == "Network.requestWillBeSent")
        .filter_map(|e| e.params.get("request").and_then(|r| r.get("url")).and_then(|u| u.as_str()).map(str::to_string))
        .collect();
    ctx.pending_events.clear();
    urls
}

// The requestId that Network.responseReceived reported for the given URL.
fn response_request_id(ctx: &CdpContext, url_needle: &str) -> Option<String> {
    ctx.pending_events
        .iter()
        .find(|e| {
            e.method == "Network.responseReceived"
                && e.params
                    .get("response")
                    .and_then(|r| r.get("url"))
                    .and_then(|u| u.as_str())
                    .map(|u| u.contains(url_needle))
                    .unwrap_or(false)
        })
        .and_then(|e| e.params.get("requestId").and_then(|v| v.as_str()).map(str::to_string))
}

#[tokio::test(flavor = "current_thread")]
async fn js_fetch_emits_network_request_and_response() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = serve().await;
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session_id = "session-1";
    ctx.sessions.insert(session_id.to_string(), page_id.clone());

    // An ordinary fetch() is not load-delaying in Chromium: `load` may fire
    // while its response is still pending. Ask for networkidle0 explicitly so
    // this output-level assertion observes the completed request without
    // turning every load navigation into an implicit global settle.
    cdp(
        &mut ctx,
        1,
        "Page.navigate",
        json!({"url": base, "waitUntil": "networkidle0"}),
        session_id,
    )
    .await;

    // The final fetched JSON URL must appear as a requestWillBeSent event.
    let request_urls = ctx
        .pending_events
        .iter()
        .filter(|e| e.method == "Network.requestWillBeSent")
        .filter_map(|e| e.params.get("request").and_then(|r| r.get("url")).and_then(|u| u.as_str()).map(str::to_string))
        .collect::<Vec<_>>();
    assert!(
        request_urls.iter().any(|u| u.contains("/api/data.json")),
        "script-initiated fetch must emit Network.requestWillBeSent; saw {request_urls:?}"
    );
    // And its response body must be resolvable via the same requestId, so a
    // client can read the captured JSON.
    let request_id = response_request_id(&ctx, "/api/data.json")
        .expect("fetch must emit Network.responseReceived with a requestId");
    let body = cdp(
        &mut ctx,
        2,
        "Network.getResponseBody",
        json!({"requestId": request_id}),
        session_id,
    )
    .await;
    assert_eq!(
        body.get("body").and_then(|b| b.as_str()),
        Some("{\"value\":42}"),
        "Network.getResponseBody must return the script-fetched JSON"
    );
    assert_eq!(body.get("base64Encoded"), Some(&json!(false)));
}

// Issue #2030: requestWillBeSent does not carry the body, so this method is the
// way for a client to read what a request sent.
#[tokio::test(flavor = "current_thread")]
async fn get_request_post_data_returns_the_sent_body() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = serve().await;
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session_id = "session-1";
    ctx.sessions.insert(session_id.to_string(), page_id.clone());
    let session = Some(session_id.to_string());
    cdp(&mut ctx, 1, "Page.navigate", json!({"url": base, "waitUntil": "networkidle0"}), session_id).await;

    let sent = cdp(&mut ctx, 2, "Runtime.evaluate", json!({
        "expression": r#"(async () => {
            const post = (url, body) => fetch(url, { method: "POST", body }).then((r) => r.text());
            await post("/text", "hello=1");
            await post("/utf8", "h\u00e9");
            await post("/binary", new Uint8Array([0, 255, 128]));
            await post("/none");
            await post("/api/preserve", "kept");
            await post("/api/see-other", "dropped");
            return "sent";
        })()"#,
        "awaitPromise": true, "returnByValue": true,
    }), session_id).await;
    assert_eq!(sent["result"]["value"], "sent");
    // dispatch() does not run the WebSocket server's post-command drain.
    let page = ctx.get_session_page_mut(&session).unwrap();
    page.sync_js_network_events();
    let ids: Vec<String> = page.network_events.drain(..).map(|event| event.request_id).collect();
    assert_eq!(ids.len(), 6);

    let expected = [
        Some(json!({"postData": "hello=1", "base64Encoded": false})),
        Some(json!({"postData": "h\u{e9}", "base64Encoded": false})),
        Some(json!({"postData": "AP+A", "base64Encoded": true})),
        None,
        Some(json!({"postData": "kept", "base64Encoded": false})),
        None,
    ];
    let mut id = 2;
    // The second round reads the bodies after the page gave up its JS runtime.
    for _ in 0..2 {
        for (request_id, expected) in ids.iter().zip(&expected) {
            id += 1;
            let response = dispatch(&CdpRequest { id, method: "Network.getRequestPostData".into(),
                params: json!({"requestId": request_id}), session_id: session.clone() }, &mut ctx).await;
            assert_eq!(&response.result, expected, "{:?}", response.error);
        }
        ctx.get_session_page_mut(&session).unwrap().suspend_js();
    }

    cdp(&mut ctx, 100, "Network.disable", json!({}), session_id).await;
    let cleared = dispatch(&CdpRequest { id: 101, method: "Network.getRequestPostData".into(),
        params: json!({"requestId": ids[0]}), session_id: session.clone() }, &mut ctx).await;
    assert!(cleared.error.unwrap().message.contains("No post data available"));
}

#[tokio::test(flavor = "current_thread")]
async fn get_request_post_data_resolves_a_form_navigation_by_its_loader_id() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = serve().await;
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session_id = "session-1";
    ctx.sessions.insert(session_id.to_string(), page_id.clone());
    cdp(&mut ctx, 1, "Page.navigate", json!({"url": base, "waitUntil": "networkidle0"}), session_id).await;

    // A 303 turns the POST into a GET.
    let sent = json!({"postData": "user=a+b", "base64Encoded": false});
    for (action, expected) in [("/login", Some(sent)), ("/api/see-other", None)] {
        ctx.pending_events.clear();
        cdp(&mut ctx, 2, "Runtime.evaluate", json!({"expression": format!(r#"(() => {{
            document.body.innerHTML = '<form method="post" action="{action}"><input name="user" value="a b"></form>';
            document.forms[0].submit();
        }})()"#)}), session_id).await;
        let request = ctx.pending_events.iter()
            .find(|e| e.method == "Network.requestWillBeSent" && e.params["type"] == "Document")
            .expect("form navigation request").params.clone();
        assert_eq!(request["requestId"], request["loaderId"]);
        assert_eq!(request["request"]["method"], "POST");
        let response = dispatch(&CdpRequest { id: 3, method: "Network.getRequestPostData".into(),
            params: json!({"requestId": request["requestId"]}), session_id: Some(session_id.into()) }, &mut ctx).await;
        assert_eq!(response.result, expected, "{action}: {:?}", response.error);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn js_fetch_get_response_body_preserves_binary_bytes() {
    check_binary_fetch_response_body(false).await;
}

#[cfg(feature = "stealth")]
#[tokio::test(flavor = "current_thread")]
async fn native_stealth_fetch_response_body_preserves_binary_bytes() {
    check_binary_fetch_response_body(true).await;
}

async fn check_binary_fetch_response_body(stealth: bool) {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = serve_binary_fetch().await;
    let mut ctx = CdpContext::new_with_options(None, stealth);
    let page_id = ctx.create_page();
    let session_id = "session-1";
    ctx.sessions.insert(session_id.to_string(), page_id);

    cdp(
        &mut ctx,
        1,
        "Page.navigate",
        json!({"url": base, "waitUntil": "networkidle0"}),
        session_id,
    )
    .await;

    let request_id = response_request_id(&ctx, "/bytes.bin")
        .expect("binary fetch must emit a response with a requestId");
    let body = cdp(
        &mut ctx,
        2,
        "Network.getResponseBody",
        json!({"requestId": request_id}),
        session_id,
    )
    .await;
    assert_eq!(body.get("base64Encoded"), Some(&json!(true)));
    let encoded = body.get("body").and_then(Value::as_str).expect("response body");
    assert_eq!(BASE64.decode(encoded).unwrap(), (0u8..=255).collect::<Vec<_>>());
}

#[tokio::test(flavor = "current_thread")]
async fn network_get_response_body_uses_chromium_mime_encoding_rules() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = serve_binary_fetch().await;
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session_id = "session-1";
    ctx.sessions.insert(session_id.to_string(), page_id);

    cdp(
        &mut ctx,
        1,
        "Page.navigate",
        json!({"url": base, "waitUntil": "networkidle0"}),
        session_id,
    )
    .await;

    let ascii_id = response_request_id(&ctx, "/ascii.bin").expect("ASCII binary response");
    let ascii = cdp(
        &mut ctx,
        2,
        "Network.getResponseBody",
        json!({"requestId": ascii_id}),
        session_id,
    )
    .await;
    assert_eq!(ascii, json!({"body": "QUJD", "base64Encoded": true}));

    let text_id = response_request_id(&ctx, "/invalid.txt").expect("invalid text response");
    let text = cdp(
        &mut ctx,
        3,
        "Network.getResponseBody",
        json!({"requestId": text_id}),
        session_id,
    )
    .await;
    assert_eq!(text, json!({"body": "ÿ", "base64Encoded": false}));

    let windows_id = response_request_id(&ctx, "/win1252.txt").expect("windows-1252 response");
    let windows = cdp(
        &mut ctx,
        4,
        "Network.getResponseBody",
        json!({"requestId": windows_id}),
        session_id,
    )
    .await;
    assert_eq!(windows, json!({"body": "€", "base64Encoded": false}));

    let invalid_json_id = response_request_id(&ctx, "/invalid.json").expect("invalid JSON");
    let invalid_json = cdp(
        &mut ctx,
        5,
        "Network.getResponseBody",
        json!({"requestId": invalid_json_id}),
        session_id,
    )
    .await;
    assert_eq!(invalid_json, json!({"body": "/w==", "base64Encoded": true}));

    let legacy_id = response_request_id(&ctx, "/legacy.js").expect("legacy JavaScript MIME");
    let legacy = cdp(
        &mut ctx,
        6,
        "Network.getResponseBody",
        json!({"requestId": legacy_id}),
        session_id,
    )
    .await;
    assert_eq!(legacy, json!({"body": "legacy()", "base64Encoded": false}));

    let missing_id = response_request_id(&ctx, "/no-type").expect("missing MIME response");
    let missing = cdp(
        &mut ctx,
        7,
        "Network.getResponseBody",
        json!({"requestId": missing_id}),
        session_id,
    )
    .await;
    assert_eq!(missing, json!({"body": "gY0=", "base64Encoded": true}));

    let empty_id = response_request_id(&ctx, "/empty.json").expect("empty JSON response");
    let empty = cdp(
        &mut ctx,
        8,
        "Network.getResponseBody",
        json!({"requestId": empty_id}),
        session_id,
    )
    .await;
    assert_eq!(empty, json!({"body": "", "base64Encoded": false}));

    let empty_no_type_id = response_request_id(&ctx, "/empty-no-type")
        .expect("empty response without MIME type");
    let empty_no_type = cdp(
        &mut ctx,
        9,
        "Network.getResponseBody",
        json!({"requestId": empty_no_type_id}),
        session_id,
    )
    .await;
    assert_eq!(empty_no_type, json!({"body": "", "base64Encoded": false}));

    let legacy_css_id = response_request_id(&ctx, "/legacy.css").expect("legacy CSS text MIME");
    let legacy_css = cdp(
        &mut ctx,
        10,
        "Network.getResponseBody",
        json!({"requestId": legacy_css_id}),
        session_id,
    )
    .await;
    assert_eq!(legacy_css, json!({"body": "ÿ", "base64Encoded": false}));

    let gbk_id = response_request_id(&ctx, "/gbk.txt").expect("GBK text response");
    let gbk = cdp(
        &mut ctx,
        11,
        "Network.getResponseBody",
        json!({"requestId": gbk_id}),
        session_id,
    )
    .await;
    assert_eq!(gbk, json!({"body": "中文", "base64Encoded": false}));

    let navigated = cdp(
        &mut ctx,
        12,
        "Page.navigate",
        json!({"url": format!("{base}gbk.txt")}),
        session_id,
    )
    .await;
    let loader_id = navigated["loaderId"].as_str().unwrap();
    let document_gbk = cdp(
        &mut ctx,
        13,
        "Network.getResponseBody",
        json!({"requestId": loader_id}),
        session_id,
    )
    .await;
    assert_eq!(
        document_gbk,
        json!({"body": "中文", "base64Encoded": false}),
    );
    assert_eq!(ctx.get_session_page(&Some(session_id.to_string())).unwrap()
        .get_response_body(loader_id).unwrap().body, [0xd6, 0xd0, 0xce, 0xc4]);
    assert!(!ctx.get_session_page(&Some(session_id.to_string())).unwrap()
        .get_response_body(loader_id).unwrap().base64_encoded);

    let navigated = cdp(
        &mut ctx,
        14,
        "Page.navigate",
        json!({"url": format!("{base}bytes.bin")}),
        session_id,
    )
    .await;
    let loader_id = navigated["loaderId"].as_str().unwrap();
    let document_binary = cdp(
        &mut ctx,
        15,
        "Network.getResponseBody",
        json!({"requestId": loader_id}),
        session_id,
    )
    .await;
    assert_eq!(document_binary["base64Encoded"], true);
    assert_eq!(
        BASE64.decode(document_binary["body"].as_str().unwrap()).unwrap(),
        (0u8..=255).collect::<Vec<_>>(),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn binary_fetch_response_stream_preserves_original_bytes() {
    check_response_stream_bytes(false).await;
}

#[cfg(feature = "stealth")]
#[tokio::test(flavor = "current_thread")]
async fn native_stealth_response_stream_preserves_original_bytes() {
    check_response_stream_bytes(true).await;
}

async fn check_response_stream_bytes(stealth: bool) {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = serve_binary_fetch().await;
    let mut ctx = CdpContext::new_with_options(None, stealth);
    let page_id = ctx.create_page();
    let session_id = "session-1";
    ctx.sessions.insert(session_id.to_string(), page_id);

    cdp(
        &mut ctx,
        1,
        "Page.navigate",
        json!({"url": base, "waitUntil": "networkidle0"}),
        session_id,
    )
    .await;
    for (path, expected) in [
        ("/bytes.bin", (0u8..=255).collect::<Vec<_>>()),
        ("/legacy-euro.txt", "€".as_bytes().to_vec()),
        ("/win1252.txt", vec![0x80]),
    ] {
        let request_id = response_request_id(&ctx, path).expect("response");
        let stream = cdp(
            &mut ctx,
            2,
            "Fetch.takeResponseBodyAsStream",
            json!({"requestId": request_id}),
            session_id,
        )
        .await;
        let handle = stream.get("stream").and_then(Value::as_str).expect("stream handle");
        let read = cdp(
            &mut ctx,
            3,
            "IO.read",
            json!({"handle": handle, "size": 512}),
            session_id,
        )
        .await;
        assert_eq!(read.get("eof"), Some(&json!(true)));
        assert_eq!(read.get("base64Encoded"), Some(&json!(true)));
        let encoded = read.get("data").and_then(Value::as_str).expect("stream data");
        assert_eq!(BASE64.decode(encoded).unwrap(), expected, "{path}");
        cdp(&mut ctx, 4, "IO.close", json!({"handle": handle}), session_id).await;
        assert!(ctx.get_session_page_mut(&Some(session_id.to_string())).unwrap()
            .get_response_body(&request_id).is_none(), "streamed body must leave the cache");
        // The remaining responses must retain their original bytes across teardown.
        ctx.get_session_page_mut(&Some(session_id.to_string())).unwrap().suspend_js();
    }

    let navigated = cdp(&mut ctx, 4, "Page.navigate", json!({
        "url": format!("{base}legacy-euro.txt")
    }), session_id).await;
    let stream = cdp(&mut ctx, 5, "Fetch.takeResponseBodyAsStream", json!({
        "requestId": navigated["loaderId"]
    }), session_id).await;
    let read = cdp(&mut ctx, 6, "IO.read", json!({"handle": stream["stream"]}), session_id).await;
    assert_eq!(BASE64.decode(read["data"].as_str().unwrap()).unwrap(), "€".as_bytes());
}

#[tokio::test(flavor = "current_thread")]
async fn legacy_module_response_stream_keeps_transport_bytes_after_suspension() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = serve_binary_fetch().await;
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session = "retained-module";
    ctx.sessions.insert(session.into(), page_id);
    cdp(&mut ctx, 1, "Page.navigate", json!({"url": base, "waitUntil": "networkidle0"}), session).await;
    let result = cdp(&mut ctx, 2, "Runtime.evaluate", json!({
        "expression": "import('/legacy-module.js').then(m=>m.value)",
        "awaitPromise": true, "returnByValue": true,
    }), session).await;
    assert_eq!(result["result"]["value"], "café");
    let page = ctx.get_session_page_mut(&Some(session.into())).unwrap();
    page.sync_js_network_events();
    let id = page.network_events.iter().find(|event| event.url.ends_with("/legacy-module.js"))
        .expect("module response").request_id.clone();
    assert_eq!(page.get_response_body_for_cdp(&id).unwrap().body, BASE64.encode(b"export const value='caf\xe9';"));
    assert_eq!(page.get_response_body(&id).unwrap().body, b"export const value='caf\xe9';");
    assert!(page.get_response_body(&id).unwrap().base64_encoded);
    page.suspend_js();
    assert_eq!(page.get_response_body_for_cdp(&id).unwrap().body, BASE64.encode(b"export const value='caf\xe9';"));
    assert_eq!(page.get_response_body(&id).unwrap().body, b"export const value='caf\xe9';");
    assert!(page.get_response_body(&id).unwrap().base64_encoded);
    assert_eq!(page.take_response_body_raw(&id).unwrap(), b"export const value='caf\xe9';");
    assert!(page.take_response_body_raw(&id).is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn network_disable_clears_raw_response_bodies_after_suspension() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = serve_binary_fetch().await;
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session = "retained-body-clear";
    ctx.sessions.insert(session.into(), page_id);
    cdp(&mut ctx, 1, "Page.navigate", json!({"url": base, "waitUntil": "networkidle0"}), session).await;
    let request_id = response_request_id(&ctx, "/bytes.bin").unwrap();
    let page = ctx.get_session_page_mut(&Some(session.into())).unwrap();
    assert!(page.get_response_body(&request_id).is_some());
    page.suspend_js();
    assert!(page.get_response_body(&request_id).is_some());
    cdp(&mut ctx, 2, "Network.disable", json!({}), session).await;
    let page = ctx.get_session_page_mut(&Some(session.into())).unwrap();
    assert!(page.get_response_body(&request_id).is_none());
    assert!(page.take_response_body_raw(&request_id).is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn navigation_without_script_fetch_is_unaffected() {
    // A page that issues no script fetch must still emit exactly its document
    // request, proving the #406 change adds nothing spurious.
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 1024];
        let _ = socket.read(&mut buf).await.unwrap();
        let body = "<html><body>plain</body></html>";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(resp.as_bytes()).await;
    });
    let base = format!("http://{addr}/");

    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session_id = "session-1";
    ctx.sessions.insert(session_id.to_string(), page_id.clone());

    cdp(&mut ctx, 1, "Page.navigate", json!({"url": base, "waitUntil": "load"}), session_id).await;

    let urls = drain_request_urls(&mut ctx);
    assert!(
        urls.iter().any(|u| u == &base || u.starts_with(&base)),
        "the document request must still be emitted; saw {urls:?}"
    );
    assert!(
        !urls.iter().any(|u| u.contains("/api/")),
        "no spurious script-fetch events for a page that makes none; saw {urls:?}"
    );
}

#[cfg(feature = "stealth")]
async fn stealth_context() -> (CdpContext, String, String) {
    let mut ctx = CdpContext::new();
    ctx.default_context = std::sync::Arc::new(obscura_browser::BrowserContext::with_storage_and_network(
        "stealth-events".into(), None, true, None, None, true,
    ));
    let page = ctx.create_page();
    let session = "stealth-session".to_string();
    ctx.sessions.insert(session.clone(), page);
    let base = serve().await;
    cdp(&mut ctx, 1, "Page.navigate", json!({"url":base,"waitUntil":"networkidle0"}), &session).await;
    (ctx, session, base)
}

#[cfg(feature = "stealth")]
fn recorded_live_request_id(ctx: &mut CdpContext, session: &str) -> String {
    // dispatch() does not run the WebSocket server's post-command drain.
    let page = ctx.get_session_page_mut(&Some(session.to_string())).unwrap();
    page.sync_js_network_events();
    let event = page.network_events.pop().expect("scripted request recorded by the transport");
    assert!(event.url.ends_with("/api/data.json"));
    assert_eq!(event.status, 200);
    assert_eq!(event.method, "GET");
    assert_eq!(event.body_size, 12);
    event.request_id
}

#[cfg(feature = "stealth")]
#[tokio::test(flavor = "current_thread")]
async fn stealth_fetch_records_redirect_identity_and_readable_response_body() {
    let (mut ctx, session, _base) = stealth_context().await;
    let request_id = response_request_id(&ctx, "/api/data.json").expect("stealth response event");
    let events = ctx.pending_events.iter().filter(|event|
        event.method.starts_with("Network.") && event.params["requestId"] == request_id
    ).collect::<Vec<_>>();
    assert_eq!(events.iter().map(|event| event.method.as_str()).collect::<Vec<_>>(),
        ["Network.requestWillBeSent", "Network.responseReceived", "Network.loadingFinished"]);
    assert_eq!(events[1].params["response"]["status"], 200);
    assert_eq!(events[2].params["encodedDataLength"], 12);
    let body = cdp(&mut ctx, 2, "Network.getResponseBody", json!({"requestId":request_id}), &session).await;
    assert_eq!(body["body"], r#"{"value":42}"#);
    assert_eq!(body["base64Encoded"], false);
}

#[cfg(feature = "stealth")]
#[tokio::test(flavor = "current_thread")]
async fn stealth_xhr_records_events_after_navigation() {
    let (mut ctx, session, _base) = stealth_context().await;
    ctx.pending_events.clear();
    let response = cdp(&mut ctx, 2, "Runtime.evaluate", json!({
        "expression":"new Promise((resolve,reject)=>{let xhr=new XMLHttpRequest();xhr.open('GET','/api/data.json');xhr.onload=()=>resolve(xhr.responseText);xhr.onerror=reject;xhr.send()})",
        "awaitPromise":true,"returnByValue":true
    }), &session).await;
    assert_eq!(response["result"]["value"], r#"{"value":42}"#);
    let request_id = recorded_live_request_id(&mut ctx, &session);
    let body = cdp(&mut ctx, 3, "Network.getResponseBody", json!({"requestId":request_id}), &session).await;
    assert_eq!(body["body"], r#"{"value":42}"#);
}

#[cfg(feature = "stealth")]
#[tokio::test(flavor = "current_thread")]
async fn stealth_events_survive_disabled_response_body_retention() {
    std::env::set_var("OBSCURA_NETWORK_BODY_BUFFER_ENTRIES", "0");
    let (mut ctx, session, _base) = stealth_context().await;
    let request_id = response_request_id(&ctx, "/api/data.json").expect("retention opt-out must not disable observation");
    let response = dispatch(&CdpRequest { id: 2, method: "Network.getResponseBody".into(),
        params: json!({"requestId":request_id}), session_id: Some(session) }, &mut ctx).await;
    assert!(response.error.is_some(), "opt-out must not retain the body");
}

#[cfg(feature = "stealth")]
#[tokio::test(flavor = "current_thread")]
async fn stealth_response_body_buffer_evicts_old_requests() {
    std::env::set_var("OBSCURA_NETWORK_BODY_BUFFER_ENTRIES", "2");
    let (mut ctx, session, _base) = stealth_context().await;
    let oldest = response_request_id(&ctx, "/api/data.json").expect("first response");
    let mut latest = String::new();
    for id in 2..6 {
        ctx.pending_events.clear();
        let response = cdp(&mut ctx, id, "Runtime.evaluate", json!({"expression":"fetch('/api/data.json').then(r=>r.text())", "awaitPromise":true, "returnByValue":true}), &session).await;
        assert_eq!(response["result"]["value"], r#"{"value":42}"#);
        latest = recorded_live_request_id(&mut ctx, &session);
    }
    let evicted = dispatch(&CdpRequest { id: 6, method: "Network.getResponseBody".into(),
        params: json!({"requestId":oldest}), session_id: Some(session.clone()) }, &mut ctx).await;
    assert!(evicted.error.is_some(), "bounded cache must evict old responses");
    assert_eq!(cdp(&mut ctx, 7, "Network.getResponseBody", json!({"requestId":latest}), &session).await["body"], r#"{"value":42}"#);
}

#[cfg(feature = "stealth")]
#[tokio::test(flavor = "current_thread")]
async fn stealth_http_error_response_keeps_status_and_body() {
    let (mut ctx, session, _base) = stealth_context().await;
    let response = cdp(&mut ctx, 2, "Runtime.evaluate", json!({"expression":"fetch('/api/missing.json').then(async r=>{await r.text();return r.status})","awaitPromise":true,"returnByValue":true}), &session).await;
    assert_eq!(response["result"]["value"].as_f64(), Some(404.0));
    let page = ctx.get_session_page_mut(&Some(session.clone())).unwrap();
    page.sync_js_network_events();
    let event = page.network_events.pop().expect("HTTP error response must be recorded");
    assert_eq!(event.status, 404);
    assert!(event.url.ends_with("/api/missing.json"));
    assert_eq!(cdp(&mut ctx, 3, "Network.getResponseBody", json!({"requestId":event.request_id}), &session).await["body"], r#"{"error":"missing"}"#);
}
