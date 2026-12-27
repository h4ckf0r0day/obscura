use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{connect_async, tungstenite::Message};

#[tokio::test(flavor = "current_thread")]
async fn browser_version_matches_the_configured_page_identity() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let ua = "Mozilla/5.0 (Test OS) AppleWebKit/537.36 Chrome/149.0.0.0 Safari/537.36";

    tokio::task::LocalSet::new().run_until(async {
        let server = tokio::task::spawn_local(async move {
            obscura_cdp::server::start_with_host_and_security(
                port, "127.0.0.1", None, false, Some(ua.to_string()), false, None,
            ).await.unwrap();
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

        let mut http = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        http.write_all(format!("GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), http.read_to_end(&mut bytes)).await.unwrap().unwrap();
        let response = String::from_utf8(bytes).unwrap();
        let http_version: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(http_version["User-Agent"], ua);
        assert_eq!(http_version["Browser"], "Chrome/149.0.0.0");

        ws.send(Message::Text(json!({"id":1,"method":"Browser.getVersion"}).to_string().into())).await.unwrap();
        let version = response_for(&mut ws, 1).await;
        assert_eq!(version["result"]["userAgent"], ua);
        assert_eq!(version["result"]["product"], "Chrome/149.0.0.0");

        ws.send(Message::Text(json!({"id":2,"method":"Target.createTarget","params":{"url":"about:blank"}}).to_string().into())).await.unwrap();
        let target = response_for(&mut ws, 2).await["result"]["targetId"].as_str().unwrap().to_string();
        ws.send(Message::Text(json!({"id":20,"method":"Target.attachToTarget","params":{"targetId":target,"flatten":true}}).to_string().into())).await.unwrap();
        let session = response_for(&mut ws, 20).await["result"]["sessionId"].as_str().unwrap().to_string();
        ws.send(Message::Text(json!({"id":3,"sessionId":session,"method":"Runtime.evaluate","params":{"expression":"navigator.userAgent","returnByValue":true}}).to_string().into())).await.unwrap();
        let page_ua = response_for(&mut ws, 3).await;
        assert_eq!(page_ua["result"]["result"]["value"], ua);
        ws.close(None).await.unwrap();
        server.abort();
    }).await;
}

async fn response_for(ws: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>, id: u64) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let frame = tokio::time::timeout_at(deadline, ws.next()).await.unwrap().unwrap().unwrap();
        let Message::Text(text) = frame else { continue };
        let response: Value = serde_json::from_str(&text).unwrap();
        if response["id"].as_u64() == Some(id) { return response; }
    }
}
