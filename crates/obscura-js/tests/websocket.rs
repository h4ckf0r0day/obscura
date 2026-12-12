use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::{SinkExt, StreamExt};
use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, tungstenite::Message};

fn private_runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_http_client(Arc::new(obscura_net::ObscuraHttpClient::with_full_options(
        Arc::new(obscura_net::CookieJar::new()),
        None,
        true,
    )));
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

fn default_runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

async fn evaluate(runtime: &mut ObscuraJsRuntime, source: &str) -> Value {
    let evaluated = runtime.evaluate_for_cdp(source, true, true).await.unwrap();
    evaluated.value.clone().expect(&format!("evaluation returned no value: {evaluated:?}"))
}

#[tokio::test(flavor = "current_thread")]
async fn websocket_delivers_text_binary_and_pong_and_echoes_text() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let saw_text = Arc::new(AtomicBool::new(false));
    let saw_pong = Arc::new(AtomicBool::new(false));
    let saw_page_text = saw_text.clone();
    let saw_page_pong = saw_pong.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        socket.send(Message::Text("hello".into())).await.unwrap();
        socket.send(Message::Binary(vec![1, 2, 3].into())).await.unwrap();
        socket.send(Message::Ping(vec![7].into())).await.unwrap();
        while let Some(Ok(message)) = socket.next().await {
            match message {
                Message::Text(text) if text == "from-page" => saw_page_text.store(true, Ordering::SeqCst),
                Message::Pong(payload) if payload[..] == [7] => saw_page_pong.store(true, Ordering::SeqCst),
                _ => {}
            }
            if saw_page_text.load(Ordering::SeqCst) && saw_page_pong.load(Ordering::SeqCst) { break; }
        }
        let _ = socket.close(None).await;
    });

    let mut runtime = private_runtime();
    let source = format!(
        r#"(async () => {{
            const ws = new WebSocket("ws://127.0.0.1:{port}/");
            ws.binaryType = "arraybuffer";
            const events = [];
            const errors = [];
            let close = null;
            ws.onopen = () => events.push("open");
            ws.onerror = (event) => errors.push(event.message || "error");
            ws.onmessage = (event) => {{
                if (typeof event.data === "string") {{
                    events.push(event.data);
                }} else {{
                    events.push([...new Uint8Array(event.data)].join(","));
                }}
            }};
            ws.onclose = (event) => {{
                close = {{ code: event.code, reason: event.reason, wasClean: event.wasClean }};
            }};
            for (let i = 0; i < 150 && events.length < 3; i++) {{
                await new Promise((resolve) => setTimeout(resolve, 10));
            }}
            if (ws.readyState === 1) {{
                ws.send("from-page");
                for (let i = 0; i < 80 && close === null; i++) {{
                    await new Promise((resolve) => setTimeout(resolve, 10));
                }}
            }}
            return {{ readyState: ws.readyState, rid: ws._rid, events, errors, close }};
        }})()"#
    );
    let value = evaluate(&mut runtime, &source).await;

    assert_eq!(value, json!({
        "readyState": 3,
        "rid": -1,
        "events": ["open", "hello", "1,2,3"],
        "errors": [],
        "close": { "code": 1000, "reason": "", "wasClean": true },
    }));
    assert!(saw_text.load(Ordering::SeqCst), "page text did not reach the server");
    assert!(saw_pong.load(Ordering::SeqCst), "page did not answer the server ping");
    server.abort();
}

#[tokio::test(flavor = "current_thread")]
async fn websocket_supports_blob_and_binary_send_and_client_close() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let saw_binary = Arc::new(AtomicBool::new(false));
    let saw_close = Arc::new(AtomicBool::new(false));
    let saw_page_binary = saw_binary.clone();
    let saw_page_close = saw_close.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        socket.send(Message::Binary(vec![4, 5].into())).await.unwrap();
        while let Some(Ok(message)) = socket.next().await {
            match message {
                Message::Binary(bytes) if bytes[..] == [9, 8] => saw_page_binary.store(true, Ordering::SeqCst),
                Message::Close(_) => saw_page_close.store(true, Ordering::SeqCst),
                _ => {}
            }
            if saw_page_binary.load(Ordering::SeqCst) && saw_page_close.load(Ordering::SeqCst) { break; }
        }
        let _ = socket.flush().await;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    });

    let mut runtime = private_runtime();
    let source = format!(
        r#"(async () => {{
            const ws = new WebSocket("ws://127.0.0.1:{port}/");
            const events = [];
            const errors = [];
            let close = null;
            ws.onopen = () => events.push("open");
            ws.onerror = (event) => errors.push(event.message || "error");
            ws.onmessage = async (event) => {{
                const buffer = await event.data.arrayBuffer();
                events.push([...new Uint8Array(buffer)].join(","));
                ws.send(new Uint8Array([9, 8]));
                setTimeout(() => ws.close(1000, "bye"), 100);
            }};
            ws.onclose = (event) => {{
                close = {{ code: event.code, reason: event.reason, wasClean: event.wasClean }};
            }};
            for (let i = 0; i < 150 && close === null; i++) {{
                await new Promise((resolve) => setTimeout(resolve, 10));
            }}
            return {{ readyState: ws.readyState, rid: ws._rid, events, errors, close }};
        }})()"#
    );
    let value = evaluate(&mut runtime, &source).await;

    assert_eq!(value, json!({
        "readyState": 3,
        "rid": -1,
        "events": ["open", "4,5"],
        "errors": [],
        "close": { "code": 1000, "reason": "bye", "wasClean": true },
    }));
    assert!(saw_binary.load(Ordering::SeqCst), "page binary did not reach the server");
    assert!(saw_close.load(Ordering::SeqCst), "client close frame did not reach the server");
    server.abort();
}

#[tokio::test(flavor = "current_thread")]
async fn websocket_private_network_is_blocked_without_opt_in() {
    let mut runtime = default_runtime();
    let source = r#"(async () => {
        const ws = new WebSocket("ws://127.0.0.1:9/");
        const errors = [];
        let closed = false;
        ws.onerror = (event) => errors.push(event.message || "error");
        ws.onclose = () => { closed = true; };
        await new Promise((resolve) => setTimeout(resolve, 500));
        return { readyState: ws.readyState, rid: ws._rid, errors, closed };
    })()"#;
    let value = evaluate(&mut runtime, source).await;

    assert_eq!(value["readyState"], json!(3));
    assert_eq!(value["rid"], json!(-1));
    assert_eq!(value["closed"], json!(true));
    let errors = value["errors"].as_array().expect("errors must be an array");
    assert!(errors.iter().any(|error| error.as_str().is_some_and(|text| text.contains("private/internal"))),
        "expected an SSRF error, got {errors:?}");
}
