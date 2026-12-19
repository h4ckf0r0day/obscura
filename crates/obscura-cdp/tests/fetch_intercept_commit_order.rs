use std::collections::HashSet;
use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::{connect_async, tungstenite::Message};

type WsStream = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

async fn pick_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

async fn start_fixture_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::task::spawn_local(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::task::spawn_local(async move {
                let mut buf = [0u8; 4096];
                let read = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..read]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, ctype, body) = match path {
                    "/spa" => (
                        "200 OK",
                        "text/html; charset=utf-8",
                        "<!doctype html><html><head>\
                         <script src=\"/s1.js\"></script>\
                         <script src=\"/s2.js\"></script>\
                         <script src=\"/s3.js\"></script>\
                         </head><body><div id=\"out\">init</div>\
                         <script>fetch('/api/data').then(r=>r.json()).then(d=>{document.getElementById('out').textContent=(window.__n||0)+':'+d.ok;});</script>\
                         </body></html>",
                    ),
                    "/s1.js" | "/s2.js" | "/s3.js" => (
                        "200 OK",
                        "application/javascript",
                        "window.__n = (window.__n || 0) + 1;",
                    ),
                    "/api/data" => ("200 OK", "application/json", "{\"ok\":true}"),
                    "/mixed" => (
                        "200 OK",
                        "text/html",
                        "<!doctype html><html><head>\
                         <script src=\"/ok.js\"></script>\
                         <script src=\"/blocked.js\"></script>\
                         <script src=\"/mock.js\"></script>\
                         </head><body>mixed</body></html>",
                    ),
                    "/ok.js" => ("200 OK", "application/javascript", "window.__ok = true;"),
                    "/redir1" => (
                        "200 OK",
                        "text/html",
                        "<!doctype html><html><head><script>location.replace('/redir2');</script></head><body>r1</body></html>",
                    ),
                    "/redir2" => (
                        "200 OK",
                        "text/html",
                        "<!doctype html><html><head><script src=\"/ok.js\"></script></head><body>r2</body></html>",
                    ),
                    "/flushed-to-blank" => (
                        "200 OK",
                        "text/html",
                        "<!doctype html><html><head><script src=\"/go-blank.js\"></script></head><body>b1</body></html>",
                    ),
                    "/go-blank.js" => (
                        "200 OK",
                        "application/javascript",
                        "location.replace('about:blank');",
                    ),
                    "/flushed-to-fail" => (
                        "200 OK",
                        "text/html",
                        "<!doctype html><html><head><script src=\"/go-fail.js\"></script></head><body>f1</body></html>",
                    ),
                    "/go-fail.js" => (
                        "200 OK",
                        "application/javascript",
                        "location.replace('/fail-target');",
                    ),
                    "/flushed-to-plain" => (
                        "200 OK",
                        "text/html",
                        "<!doctype html><html><head><script src=\"/go-plain.js\"></script></head><body>p1</body></html>",
                    ),
                    "/go-plain.js" => (
                        "200 OK",
                        "application/javascript",
                        "location.replace('/plain-final');",
                    ),
                    "/plain-final" => (
                        "200 OK",
                        "text/html",
                        "<!doctype html><html><body>final-plain</body></html>",
                    ),
                    "/with-iframe" => (
                        "200 OK",
                        "text/html",
                        "<!doctype html><html><body><iframe src=\"/child\"></iframe></body></html>",
                    ),
                    "/child" => (
                        "200 OK",
                        "text/html",
                        "<!doctype html><html><body>child-frame</body></html>",
                    ),
                    _ => ("404 Not Found", "text/plain", "not found"),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

async fn start_cdp_server() -> u16 {
    let port = pick_port().await;
    tokio::task::spawn_local(async move {
        let _ = obscura_cdp::server::start_with_full_serve_options(
            port,
            "127.0.0.1",
            None,
            false,
            None,
            false,
            None,
            true,
        )
        .await;
    });
    for _ in 0..40 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return port;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("CDP server did not start on port {port}");
}

struct CdpTestClient {
    ws: WsStream,
    session_id: String,
    base_url: String,
    next_id: u64,
}

impl CdpTestClient {
    async fn connect(fetch_patterns: Value) -> Self {
        let base_url = start_fixture_server().await;
        let cdp_port = start_cdp_server().await;
        let (ws, _) = connect_async(format!("ws://127.0.0.1:{cdp_port}/devtools/browser"))
            .await
            .unwrap();
        let mut client = Self {
            ws,
            session_id: String::new(),
            base_url,
            next_id: 1,
        };
        let created = client
            .call(None, "Target.createTarget", json!({"url": "about:blank"}))
            .await;
        let target_id = created["result"]["targetId"].as_str().unwrap().to_string();
        let attached = client
            .call(
                None,
                "Target.attachToTarget",
                json!({"targetId": target_id, "flatten": true}),
            )
            .await;
        client.session_id = attached["result"]["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        let sid = client.session_id.clone();
        client.call(Some(&sid), "Page.enable", json!({})).await;
        client.call(Some(&sid), "Network.enable", json!({})).await;
        client.call(Some(&sid), "Runtime.enable", json!({})).await;
        client
            .call(
                Some(&sid),
                "Fetch.enable",
                json!({"patterns": fetch_patterns}),
            )
            .await;
        client
    }

    async fn send(&mut self, session_id: Option<&str>, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let mut payload = json!({"id": id, "method": method, "params": params});
        if let Some(sid) = session_id {
            payload["sessionId"] = json!(sid);
        }
        self.ws
            .send(Message::Text(payload.to_string().into()))
            .await
            .unwrap();
        id
    }

    async fn call(&mut self, session_id: Option<&str>, method: &str, params: Value) -> Value {
        let id = self.send(session_id, method, params).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let msg = tokio::time::timeout_at(deadline, self.ws.next())
                .await
                .expect("timeout waiting for CDP reply")
                .expect("ws closed")
                .expect("ws error");
            let Message::Text(text) = msg else { continue };
            let value: Value = serde_json::from_str(&text).unwrap();
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                return value;
            }
        }
    }

    async fn navigate_intercepted<F>(
        &mut self,
        path: &str,
        wait_until: &str,
        mut on_paused: F,
    ) -> (Vec<Value>, Value, String)
    where
        F: FnMut(&Value) -> (&'static str, Value),
    {
        let nav_url = format!("{}{}", self.base_url, path);
        let sid = self.session_id.clone();
        let nav_id = self
            .send(
                Some(&sid),
                "Page.navigate",
                json!({"url": nav_url, "waitUntil": wait_until}),
            )
            .await;

        let mut events = Vec::new();
        let mut nav_reply = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let wait = if nav_reply.is_some() {
                Duration::from_millis(250)
            } else {
                deadline.saturating_duration_since(tokio::time::Instant::now())
            };
            let msg = match tokio::time::timeout(wait, self.ws.next()).await {
                Ok(Some(Ok(msg))) => msg,
                Ok(None) | Err(_) if nav_reply.is_some() => break,
                other => panic!("unexpected ws state while navigating {path}: {other:?}"),
            };
            let Message::Text(text) = msg else { continue };
            let value: Value = serde_json::from_str(&text).unwrap();
            if value.get("id").and_then(Value::as_u64) == Some(nav_id) {
                nav_reply = Some(value);
                continue;
            }
            if value.get("method").and_then(Value::as_str) == Some("Fetch.requestPaused")
                && value.get("sessionId").and_then(Value::as_str) == Some(sid.as_str())
            {
                let (method, params) = on_paused(&value);
                self.send(Some(&sid), method, params).await;
            }
            if value.get("method").is_some()
                && value.get("sessionId").and_then(Value::as_str) == Some(sid.as_str())
            {
                events.push(value);
            }
        }
        (events, nav_reply.expect("Page.navigate reply"), nav_url)
    }

    async fn evaluate(&mut self, expression: &str) -> Value {
        let sid = self.session_id.clone();
        let reply = self
            .call(
                Some(&sid),
                "Runtime.evaluate",
                json!({"expression": expression, "returnByValue": true}),
            )
            .await;
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"]["result"]["value"].clone()
    }
}

fn continue_all(paused: &Value) -> (&'static str, Value) {
    let req_id = paused["params"]["requestId"].as_str().unwrap();
    ("Fetch.continueRequest", json!({"requestId": req_id}))
}

#[tokio::test(flavor = "current_thread")]
async fn intercepted_parser_scripts_and_fetch_arrive_after_frame_navigated() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut client = CdpTestClient::connect(json!([{"urlPattern": "*"}])).await;
            let (events, nav_reply, nav_url) = client
                .navigate_intercepted("/spa", "load", continue_all)
                .await;

            assert!(nav_reply.get("error").is_none(), "{nav_reply}");
            let doc_loader = nav_reply["result"]["loaderId"].as_str().unwrap();

            let doc_req_idx = events
                .iter()
                .position(|e| {
                    e["method"] == "Network.requestWillBeSent"
                        && e["params"]["type"] == "Document"
                })
                .expect("Document requestWillBeSent");
            let frame_nav_idx = events
                .iter()
                .position(|e| e["method"] == "Page.frameNavigated")
                .expect("Page.frameNavigated");
            let doc_resp_idx = events
                .iter()
                .position(|e| {
                    e["method"] == "Network.responseReceived"
                        && e["params"]["requestId"] == doc_loader
                })
                .expect("Document responseReceived");
            let doc_fin_idx = events
                .iter()
                .position(|e| {
                    e["method"] == "Network.loadingFinished"
                        && e["params"]["requestId"] == doc_loader
                })
                .expect("Document loadingFinished");
            let dcl_idx = events
                .iter()
                .position(|e| {
                    e["method"] == "Page.lifecycleEvent"
                        && e["params"]["name"] == "DOMContentLoaded"
                })
                .expect("DOMContentLoaded");
            let load_idx = events
                .iter()
                .position(|e| {
                    e["method"] == "Page.lifecycleEvent" && e["params"]["name"] == "load"
                })
                .expect("load");

            assert_eq!(
                events[frame_nav_idx]["params"]["frame"]["loaderId"],
                doc_loader
            );
            assert!(doc_req_idx < frame_nav_idx);
            assert!(frame_nav_idx < doc_resp_idx);
            assert!(doc_resp_idx < doc_fin_idx);
            assert!(doc_fin_idx < dcl_idx);
            assert!(dcl_idx < load_idx);

            let mut seen_scripts = HashSet::new();
            let mut saw_api_fetch = false;
            for (idx, event) in events.iter().enumerate() {
                if event["method"] == "Network.requestWillBeSent"
                    && event["params"]["type"] != "Document"
                {
                    assert!(
                        idx > doc_fin_idx,
                        "subresource requestWillBeSent must follow document commit: {event}"
                    );
                    let url = event["params"]["request"]["url"].as_str().unwrap();
                    if event["params"]["type"] == "Script" {
                        assert!(idx < dcl_idx, "parser script must precede DCL: {event}");
                        assert_eq!(event["params"]["loaderId"], doc_loader, "{event}");
                        assert_eq!(event["params"]["documentURL"], nav_url, "{event}");
                        seen_scripts.insert(url.to_string());
                    } else if url.ends_with("/api/data") {
                        saw_api_fetch = true;
                    }
                }
            }
            assert_eq!(seen_scripts.len(), 3, "expected 3 parser scripts");
            assert!(saw_api_fetch, "expected /api/data fetch interception");

            assert_eq!(
                events
                    .iter()
                    .filter(|e| e["method"] == "Network.loadingFailed")
                    .count(),
                0,
                "expected 0 loadingFailed events: {events:?}"
            );

            let request_ids: Vec<&str> = events
                .iter()
                .filter(|e| e["method"] == "Network.requestWillBeSent")
                .map(|e| e["params"]["requestId"].as_str().unwrap())
                .collect();
            for rid in request_ids {
                let responses = events
                    .iter()
                    .filter(|e| {
                        e["method"] == "Network.responseReceived"
                            && e["params"]["requestId"] == rid
                    })
                    .count();
                let finishes = events
                    .iter()
                    .filter(|e| {
                        e["method"] == "Network.loadingFinished"
                            && e["params"]["requestId"] == rid
                    })
                    .count();
                assert_eq!(responses, 1, "request {rid} must emit responseReceived once");
                assert_eq!(finishes, 1, "request {rid} must finish once");
            }
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn pattern_filtered_js_interception_commits_non_intercepted_document_and_aliases_body() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut client = CdpTestClient::connect(json!([{"urlPattern": "*.js"}])).await;
            let (events, nav_reply, nav_url) = client
                .navigate_intercepted("/spa", "domcontentloaded", continue_all)
                .await;

            assert!(nav_reply.get("error").is_none(), "{nav_reply}");
            let doc_loader = nav_reply["result"]["loaderId"]
                .as_str()
                .unwrap()
                .to_string();

            let doc_req_idx = events
                .iter()
                .position(|e| {
                    e["method"] == "Network.requestWillBeSent"
                        && e["params"]["type"] == "Document"
                })
                .expect("non-intercepted Document must emit requestWillBeSent");
            let frame_nav_idx = events
                .iter()
                .position(|e| e["method"] == "Page.frameNavigated")
                .expect("Page.frameNavigated");
            assert!(doc_req_idx < frame_nav_idx);

            assert_eq!(
                events
                    .iter()
                    .filter(|e| {
                        e["method"] == "Network.responseReceived"
                            && e["params"]["requestId"] == doc_loader
                    })
                    .count(),
                1
            );
            assert_eq!(
                events
                    .iter()
                    .filter(|e| {
                        e["method"] == "Network.loadingFinished"
                            && e["params"]["requestId"] == doc_loader
                    })
                    .count(),
                1
            );

            let script_requests: Vec<(usize, &Value)> = events
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    e["method"] == "Network.requestWillBeSent" && e["params"]["type"] == "Script"
                })
                .collect();
            assert_eq!(script_requests.len(), 3);
            for (idx, event) in script_requests {
                assert!(idx > frame_nav_idx, "script arrived before commit: {event}");
                assert_eq!(event["params"]["loaderId"], doc_loader);
                assert_eq!(event["params"]["documentURL"], nav_url);
            }

            let sid = client.session_id.clone();
            let body_reply = client
                .call(
                    Some(&sid),
                    "Network.getResponseBody",
                    json!({"requestId": doc_loader}),
                )
                .await;
            assert!(body_reply.get("error").is_none(), "{body_reply}");
            assert!(body_reply["result"]["body"]
                .as_str()
                .unwrap()
                .contains("/s3.js"));
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn mixed_continue_abort_fulfill_on_parser_scripts_preserves_commit_order() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut client = CdpTestClient::connect(json!([{"urlPattern": "*"}])).await;
            let (events, nav_reply, _) = client
                .navigate_intercepted("/mixed", "load", |paused| {
                    let req_id = paused["params"]["requestId"].as_str().unwrap();
                    let url = paused["params"]["request"]["url"].as_str().unwrap();
                    if url.ends_with("/blocked.js") {
                        (
                            "Fetch.failRequest",
                            json!({"requestId": req_id, "errorReason": "BlockedByClient"}),
                        )
                    } else if url.ends_with("/mock.js") {
                        let body =
                            base64::engine::general_purpose::STANDARD.encode("window.__mock = 42;");
                        (
                            "Fetch.fulfillRequest",
                            json!({
                                "requestId": req_id,
                                "responseCode": 200,
                                "responseHeaders": [{"name": "Content-Type", "value": "application/javascript"}],
                                "body": body,
                            }),
                        )
                    } else {
                        ("Fetch.continueRequest", json!({"requestId": req_id}))
                    }
                })
                .await;

            assert!(nav_reply.get("error").is_none(), "{nav_reply}");
            let doc_loader = nav_reply["result"]["loaderId"].as_str().unwrap();
            let frame_nav_idx = events
                .iter()
                .position(|e| e["method"] == "Page.frameNavigated")
                .expect("Page.frameNavigated");

            let mut blocked_id = None;
            let mut ok_id = None;
            let mut mock_id = None;
            for (idx, event) in events.iter().enumerate() {
                if event["method"] == "Network.requestWillBeSent"
                    && event["params"]["type"] == "Script"
                {
                    assert!(idx > frame_nav_idx);
                    assert_eq!(event["params"]["loaderId"], doc_loader);
                    let url = event["params"]["request"]["url"].as_str().unwrap();
                    let rid = event["params"]["requestId"].as_str().unwrap().to_string();
                    if url.ends_with("/blocked.js") {
                        blocked_id = Some(rid);
                    } else if url.ends_with("/ok.js") {
                        ok_id = Some(rid);
                    } else if url.ends_with("/mock.js") {
                        mock_id = Some(rid);
                    }
                }
            }
            let blocked_id = blocked_id.expect("blocked.js");
            let ok_id = ok_id.expect("ok.js");
            let mock_id = mock_id.expect("mock.js");

            let failed: Vec<&Value> = events
                .iter()
                .filter(|e| e["method"] == "Network.loadingFailed")
                .collect();
            assert_eq!(failed.len(), 1, "only blocked.js should fail: {failed:?}");
            assert_eq!(failed[0]["params"]["requestId"], blocked_id);

            for rid in [&ok_id, &mock_id] {
                assert_eq!(
                    events
                        .iter()
                        .filter(|e| e["method"] == "Network.responseReceived"
                            && e["params"]["requestId"] == *rid)
                        .count(),
                    1
                );
                assert_eq!(
                    events
                        .iter()
                        .filter(|e| e["method"] == "Network.loadingFinished"
                            && e["params"]["requestId"] == *rid)
                        .count(),
                    1
                );
            }
            assert_eq!(client.evaluate("window.__ok === true && window.__mock === 42").await, json!(true));
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn js_redirect_chain_completes_prior_document_before_final_frame_navigated() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut client = CdpTestClient::connect(json!([{"urlPattern": "*"}])).await;
            let (events, nav_reply, _) = client
                .navigate_intercepted("/redir1", "load", continue_all)
                .await;

            assert!(nav_reply.get("error").is_none(), "{nav_reply}");
            let final_loader = nav_reply["result"]["loaderId"].as_str().unwrap();
            let nav_events: Vec<(usize, &Value)> = events
                .iter()
                .enumerate()
                .filter(|(_, e)| e["method"] == "Page.frameNavigated")
                .collect();
            assert_eq!(nav_events.len(), 1);
            let (frame_nav_idx, frame_nav) = nav_events[0];
            assert_eq!(frame_nav["params"]["frame"]["loaderId"], final_loader);
            assert!(frame_nav["params"]["frame"]["url"]
                .as_str()
                .unwrap()
                .ends_with("/redir2"));

            let redir1_req_id = events
                .iter()
                .find(|e| {
                    e["method"] == "Network.requestWillBeSent"
                        && e["params"]["request"]["url"]
                            .as_str()
                            .unwrap()
                            .ends_with("/redir1")
                })
                .expect("/redir1 requestWillBeSent")["params"]["requestId"]
                .as_str()
                .unwrap();
            let redir1_fin_idx = events
                .iter()
                .position(|e| {
                    e["method"] == "Network.loadingFinished"
                        && e["params"]["requestId"] == redir1_req_id
                })
                .expect("/redir1 loadingFinished");
            assert!(redir1_fin_idx < frame_nav_idx);

            let ok_req_idx = events
                .iter()
                .position(|e| {
                    e["method"] == "Network.requestWillBeSent"
                        && e["params"]["request"]["url"]
                            .as_str()
                            .unwrap()
                            .ends_with("/ok.js")
                })
                .expect("/ok.js requestWillBeSent");
            assert!(ok_req_idx > frame_nav_idx);
            assert_eq!(events[ok_req_idx]["params"]["loaderId"], final_loader);
            assert_eq!(
                events
                    .iter()
                    .filter(|e| e["method"] == "Network.loadingFailed")
                    .count(),
                0
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn flushed_document_redirecting_to_about_blank_commits_blank_frame() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut client = CdpTestClient::connect(json!([{"urlPattern": "*"}])).await;
            let (events, nav_reply, _) = client
                .navigate_intercepted("/flushed-to-blank", "load", continue_all)
                .await;

            assert!(nav_reply.get("error").is_none(), "{nav_reply}");
            let final_loader = nav_reply["result"]["loaderId"].as_str().unwrap();
            let nav_events: Vec<&Value> = events
                .iter()
                .filter(|e| e["method"] == "Page.frameNavigated")
                .collect();
            assert_eq!(nav_events.len(), 2, "expected initial commit + about:blank commit: {nav_events:?}");
            assert!(nav_events[0]["params"]["frame"]["url"]
                .as_str()
                .unwrap()
                .ends_with("/flushed-to-blank"));
            assert_eq!(nav_events[1]["params"]["frame"]["url"], "about:blank");
            assert_eq!(nav_events[1]["params"]["frame"]["loaderId"], final_loader);
            assert_ne!(
                nav_events[0]["params"]["frame"]["loaderId"],
                nav_events[1]["params"]["frame"]["loaderId"]
            );
            assert_eq!(client.evaluate("location.href").await, json!("about:blank"));
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn flushed_document_redirecting_to_scriptless_document_commits_final_target() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut client = CdpTestClient::connect(json!([{"urlPattern": "*"}])).await;
            let (events, nav_reply, _) = client
                .navigate_intercepted("/flushed-to-plain", "load", continue_all)
                .await;

            assert!(nav_reply.get("error").is_none(), "{nav_reply}");
            let final_loader = nav_reply["result"]["loaderId"].as_str().unwrap();
            let nav_events: Vec<&Value> = events
                .iter()
                .filter(|e| e["method"] == "Page.frameNavigated")
                .collect();
            assert_eq!(nav_events.len(), 2, "{nav_events:?}");
            assert!(nav_events[1]["params"]["frame"]["url"]
                .as_str()
                .unwrap()
                .ends_with("/plain-final"));
            assert_eq!(nav_events[1]["params"]["frame"]["loaderId"], final_loader);
            assert_eq!(client.evaluate("document.body.textContent").await, json!("final-plain"));
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn flushed_document_redirecting_to_failed_target_emits_single_failure_without_duplicate_completion() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut client = CdpTestClient::connect(json!([{"urlPattern": "*"}])).await;
            let (events, nav_reply, _) = client
                .navigate_intercepted("/flushed-to-fail", "load", |paused| {
                    let req_id = paused["params"]["requestId"].as_str().unwrap();
                    let url = paused["params"]["request"]["url"].as_str().unwrap();
                    if url.ends_with("/fail-target") {
                        (
                            "Fetch.failRequest",
                            json!({"requestId": req_id, "errorReason": "Aborted"}),
                        )
                    } else {
                        ("Fetch.continueRequest", json!({"requestId": req_id}))
                    }
                })
                .await;

            assert!(nav_reply.get("error").is_some(), "failed redirect target should error: {nav_reply}");
            let first_doc_id = events
                .iter()
                .find(|e| {
                    e["method"] == "Network.requestWillBeSent"
                        && e["params"]["request"]["url"]
                            .as_str()
                            .unwrap()
                            .ends_with("/flushed-to-fail")
                })
                .expect("first doc request")["params"]["requestId"]
                .as_str()
                .unwrap();
            let fail_target_id = events
                .iter()
                .find(|e| {
                    e["method"] == "Network.requestWillBeSent"
                        && e["params"]["request"]["url"]
                            .as_str()
                            .unwrap()
                            .ends_with("/fail-target")
                })
                .expect("fail target request")["params"]["requestId"]
                .as_str()
                .unwrap();

            assert_eq!(
                events
                    .iter()
                    .filter(|e| e["method"] == "Network.loadingFinished"
                        && e["params"]["requestId"] == first_doc_id)
                    .count(),
                1,
                "first committed document must finish exactly once"
            );
            let failed: Vec<&Value> = events
                .iter()
                .filter(|e| e["method"] == "Network.loadingFailed")
                .collect();
            assert_eq!(failed.len(), 1, "{failed:?}");
            assert_eq!(failed[0]["params"]["requestId"], fail_target_id);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn iframe_subresource_flushes_parent_commit_without_borrowing_parent_loader_id() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut client = CdpTestClient::connect(json!([{"urlPattern": "*"}])).await;
            let (events, nav_reply, _) = client
                .navigate_intercepted("/with-iframe", "load", continue_all)
                .await;

            assert!(nav_reply.get("error").is_none(), "{nav_reply}");
            let frame_nav_idx = events
                .iter()
                .position(|e| e["method"] == "Page.frameNavigated")
                .expect("parent Page.frameNavigated");
            let child_req_idx = events
                .iter()
                .position(|e| {
                    e["method"] == "Network.requestWillBeSent"
                        && e["params"]["request"]["url"]
                            .as_str()
                            .unwrap()
                            .ends_with("/child")
                })
                .expect("iframe /child requestWillBeSent");
            assert!(
                child_req_idx > frame_nav_idx,
                "iframe request must arrive after parent Page.frameNavigated"
            );
            assert_eq!(
                events[child_req_idx]["params"]["loaderId"], "",
                "iframe Document fetch must not borrow the top-level document loaderId"
            );
        })
        .await;
}
