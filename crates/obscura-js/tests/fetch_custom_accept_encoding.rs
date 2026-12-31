use std::sync::Arc;

use obscura_js::runtime::ObscuraJsRuntime;
use obscura_net::{CookieJar, ObscuraHttpClient};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn read_header_value(socket: &mut tokio::net::TcpStream, target: &str) -> Option<String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = socket.read(&mut chunk).await.unwrap();
        assert!(n > 0);
        buf.extend_from_slice(&chunk[..n]);
    }
    let text = String::from_utf8_lossy(&buf);
    text.split("\r\n").skip(1).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if name.trim().eq_ignore_ascii_case(target) {
            Some(value.trim().to_string())
        } else {
            None
        }
    })
}

#[tokio::test]
async fn js_fetch_forwards_client_custom_accept_encoding() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let ae = read_header_value(&mut socket, "accept-encoding").await;
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
            )
            .await
            .unwrap();
        socket.shutdown().await.unwrap();
        ae
    });

    let client = Arc::new(ObscuraHttpClient::with_full_options(
        Arc::new(CookieJar::new()),
        None,
        true,
    ));
    client
        .set_custom_accept_encoding(Some("gzip, deflate, br".to_string()))
        .await;

    let mut rt = ObscuraJsRuntime::new();
    rt.set_http_client(client);
    rt.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    rt.set_url(&format!("http://{addr}/"));
    rt.run_page_init();

    let script = format!(
        r#"fetch("http://{addr}/api").then(r => r.text()).then(t => {{ globalThis.__out = t; }});"#
    );
    rt.execute_script("test.js", &script).unwrap();
    rt.run_event_loop().await.unwrap();
    let out = rt.evaluate("globalThis.__out").unwrap();
    assert_eq!(out, serde_json::json!("ok"));

    let seen_ae = server.await.unwrap();
    assert_eq!(seen_ae.as_deref(), Some("gzip, deflate, br"));
}
