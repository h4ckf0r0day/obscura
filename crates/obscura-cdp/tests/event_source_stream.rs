// Regression for issue #1629: EventSource fired `open` without ever sending a
// request or delivering a message. It now runs over a streaming fetch, so the
// server sees the connection and each `data:` block reaches the page.

use obscura_cdp::dispatch::{dispatch, CdpContext};
use obscura_cdp::types::CdpRequest;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn serve() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let sse_requests = Arc::new(AtomicUsize::new(0));
    let counter = sse_requests.clone();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let counter = counter.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let read = socket.read(&mut buf).await.unwrap();
                let request = String::from_utf8_lossy(&buf[..read]);
                if request.starts_with("GET /sse") {
                    counter.fetch_add(1, Ordering::SeqCst);
                    // A close-delimited event stream: the headers commit the
                    // response, then each event is written as it happens.
                    let _ = socket
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                              Cache-Control: no-store\r\nConnection: close\r\n\r\n\
                              retry: 60000\n\n: comment\nid: 7\ndata: hello\ndata: world\n\n",
                        )
                        .await;
                    let _ = socket.flush().await;
                    // Keep the stream open long enough to prove the message is
                    // delivered while the response is still streaming.
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                } else {
                    let body = "<!doctype html><title>sse</title><body>sse</body>";
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                }
            });
        }
    });
    (format!("http://{addr}/"), sse_requests)
}

async fn cdp(
    ctx: &mut CdpContext,
    id: u64,
    method: &str,
    params: Value,
    session_id: Option<&str>,
) -> Value {
    let response = dispatch(
        &CdpRequest {
            id,
            method: method.to_string(),
            params,
            session_id: session_id.map(str::to_string),
        },
        ctx,
    )
    .await;
    assert!(
        response.error.is_none(),
        "CDP {method} failed: {:?}",
        response.error
    );
    response.result.unwrap_or_else(|| json!({}))
}

#[tokio::test(flavor = "current_thread")]
async fn event_source_receives_streamed_messages() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let (base, sse_requests) = serve().await;
    let mut ctx = CdpContext::new();
    let created = cdp(
        &mut ctx,
        1,
        "Target.createTarget",
        json!({ "url": base }),
        None,
    )
    .await;
    let target = created["targetId"].as_str().unwrap().to_string();
    let attached = cdp(
        &mut ctx,
        2,
        "Target.attachToTarget",
        json!({ "targetId": target, "flatten": true }),
        None,
    )
    .await;
    let session = attached["sessionId"].as_str().unwrap().to_string();

    let evaluated = cdp(
        &mut ctx,
        3,
        "Runtime.evaluate",
        json!({
            "expression": "(function(){return new Promise(function(resolve, reject){\
                var es = new EventSource('/sse');\
                var timer = setTimeout(function(){ es.close(); reject(new Error('timeout')); }, 5000);\
                es.onmessage = function(event){ clearTimeout(timer); es.close(); resolve([event.data, event.lastEventId]); };\
                es.onerror = function(){ clearTimeout(timer); es.close(); reject(new Error('error')); };\
            });})()",
            "awaitPromise": true,
            "returnByValue": true,
        }),
        Some(&session),
    )
    .await;

    assert_eq!(
        evaluated["result"]["value"],
        json!(["hello\nworld", "7"]),
        "EventSource message: {evaluated}"
    );
    assert_eq!(
        sse_requests.load(Ordering::SeqCst),
        1,
        "the EventSource request must reach the server"
    );
}
