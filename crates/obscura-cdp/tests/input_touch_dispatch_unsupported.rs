//! #1086: Input.dispatchTouchEvent answered with an empty success while no
//! touch event was dispatched. Obscura has no touch contact tracking or
//! gesture semantics yet, so the honest reply is an explicit protocol error.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_tungstenite::{connect_async, tungstenite::Message};

type Ws = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn reply(ws: &mut Ws, id: u64) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let frame = tokio::time::timeout_at(deadline, ws.next()).await
            .expect("timed out waiting for response").expect("connection closed").unwrap();
        let Message::Text(text) = frame else { panic!("closed before response: {frame:?}") };
        let response: Value = serde_json::from_str(&text).unwrap();
        if response["id"].as_u64() == Some(id) { return response; }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn dispatch_touch_event_reports_unsupported_instead_of_false_success() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    tokio::task::LocalSet::new().run_until(async {
        let server = tokio::task::spawn_local(async move {
            obscura_cdp::server::start_with_host_and_security(
                port, "127.0.0.1", None, false, None, false, None).await.unwrap();
        });
        let endpoint = format!("ws://127.0.0.1:{port}/devtools/browser");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let (mut ws, _) = loop {
            match connect_async(&endpoint).await {
                Ok(connection) => break connection,
                Err(error) => {
                    assert!(tokio::time::Instant::now() < deadline, "server did not start: {error}");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        };
        ws.send(Message::Text(json!({
            "id": 1,
            "method": "Input.dispatchTouchEvent",
            "params": {"type": "touchStart", "touchPoints": [{"x": 10, "y": 10}]}
        }).to_string().into())).await.unwrap();
        let response = reply(&mut ws, 1).await;
        assert!(response.get("result").is_none(),
            "dispatchTouchEvent must not report success before it dispatches anything: {response}");
        let error = response.get("error").expect("an unsupported method must answer with a protocol error");
        assert_eq!(error["code"].as_i64(), Some(-32601), "{error}");
        assert!(error["message"].as_str().unwrap_or_default().contains("dispatchTouchEvent"), "{error}");
        ws.close(None).await.unwrap();
        server.abort();
    }).await;
}
