use std::collections::HashMap;
use std::sync::Arc;

use obscura_net::{CookieJar, ObscuraHttpClient};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

fn parse_request_headers(raw: &[u8]) -> HashMap<String, String> {
    let text = String::from_utf8_lossy(raw);
    let mut headers = HashMap::new();
    for line in text.split("\r\n").skip(1) {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    headers
}

async fn read_one_http_request(socket: &mut tokio::net::TcpStream) -> HashMap<String, String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = socket.read(&mut chunk).await.unwrap();
        assert!(n > 0, "unexpected EOF while reading HTTP request");
        buf.extend_from_slice(&chunk[..n]);
    }
    parse_request_headers(&buf)
}

#[tokio::test]
async fn accept_ch_persists_across_same_origin_redirect_isolates_origins_and_clears() {
    let origin_a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_a = origin_a.local_addr().unwrap();
    let origin_b = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_b = origin_b.local_addr().unwrap();

    let server_a = tokio::spawn(async move {
        let mut captured = Vec::new();

        // 1. Initial navigation: respond with 302 + Accept-CH opt-in.
        let (mut s1, _) = origin_a.accept().await.unwrap();
        captured.push(read_one_http_request(&mut s1).await);
        s1.write_all(
            b"HTTP/1.1 302 Found\r\n\
              Location: /after-opt-in\r\n\
              Accept-CH: Sec-CH-UA-Platform-Version, Sec-CH-UA-Arch, Sec-CH-UA-Bitness, Sec-CH-UA-Model, Sec-CH-UA-WoW64, Sec-CH-UA-Full-Version-List\r\n\
              Content-Length: 0\r\n\
              Connection: close\r\n\r\n",
        )
        .await
        .unwrap();
        s1.shutdown().await.unwrap();

        // 2. Redirect target on same origin: expect high-entropy hints, then clear via empty Accept-CH.
        let (mut s2, _) = origin_a.accept().await.unwrap();
        captured.push(read_one_http_request(&mut s2).await);
        s2.write_all(
            b"HTTP/1.1 200 OK\r\n\
              Accept-CH: \r\n\
              Content-Type: text/plain\r\n\
              Content-Length: 2\r\n\
              Connection: close\r\n\r\n\
              ok",
        )
        .await
        .unwrap();
        s2.shutdown().await.unwrap();

        // 3. Follow-up request after empty Accept-CH: high-entropy hints must be cleared.
        let (mut s3, _) = origin_a.accept().await.unwrap();
        captured.push(read_one_http_request(&mut s3).await);
        s3.write_all(
            b"HTTP/1.1 200 OK\r\n\
              Content-Type: text/plain\r\n\
              Content-Length: 4\r\n\
              Connection: close\r\n\r\n\
              done",
        )
        .await
        .unwrap();
        s3.shutdown().await.unwrap();

        captured
    });

    let server_b = tokio::spawn(async move {
        let (mut s, _) = origin_b.accept().await.unwrap();
        let headers = read_one_http_request(&mut s).await;
        s.write_all(
            b"HTTP/1.1 200 OK\r\n\
              Content-Type: text/plain\r\n\
              Content-Length: 1\r\n\
              Connection: close\r\n\r\n\
              b",
        )
        .await
        .unwrap();
        s.shutdown().await.unwrap();
        headers
    });

    let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
    client
        .set_user_agent(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0.0.0 Safari/537.36",
        )
        .await;

    let url_a = Url::parse(&format!("http://{addr_a}/start")).unwrap();
    let resp1 = client.fetch(&url_a).await.unwrap();
    assert_eq!(resp1.status, 200);
    assert_eq!(resp1.text(), "ok");

    // Different origin (different port) must not receive origin A's hints.
    let url_b = Url::parse(&format!("http://{addr_b}/check")).unwrap();
    let resp_b = client.fetch(&url_b).await.unwrap();
    assert_eq!(resp_b.status, 200);

    // Follow-up to origin A after empty Accept-CH must omit high-entropy hints.
    let url_a2 = Url::parse(&format!("http://{addr_a}/after-clear")).unwrap();
    let resp2 = client.fetch(&url_a2).await.unwrap();
    assert_eq!(resp2.status, 200);
    assert_eq!(resp2.text(), "done");

    let captured_a = server_a.await.unwrap();
    let captured_b = server_b.await.unwrap();

    // Request 1: no high-entropy hints before opt-in.
    assert!(!captured_a[0].contains_key("sec-ch-ua-platform-version"));
    assert!(!captured_a[0].contains_key("sec-ch-ua-arch"));

    // Request 2 (same-origin redirect after Accept-CH): all 6 requested hints match macOS StealthPlatform.
    assert_eq!(
        captured_a[1].get("sec-ch-ua-platform-version").map(String::as_str),
        Some("\"14.5.0\"")
    );
    assert_eq!(
        captured_a[1].get("sec-ch-ua-arch").map(String::as_str),
        Some("\"arm\"")
    );
    assert_eq!(
        captured_a[1].get("sec-ch-ua-bitness").map(String::as_str),
        Some("\"64\"")
    );
    assert_eq!(
        captured_a[1].get("sec-ch-ua-model").map(String::as_str),
        Some("\"\"")
    );
    assert_eq!(
        captured_a[1].get("sec-ch-ua-wow64").map(String::as_str),
        Some("?0")
    );
    assert!(
        captured_a[1]
            .get("sec-ch-ua-full-version-list")
            .is_some_and(|v| v.contains("145.0.0.0")),
        "expected full version list with 145.0.0.0, got {:?}",
        captured_a[1].get("sec-ch-ua-full-version-list")
    );

    // Origin B never opted in: zero high-entropy hints leaked across origins.
    assert!(!captured_b.contains_key("sec-ch-ua-platform-version"));
    assert!(!captured_b.contains_key("sec-ch-ua-arch"));

    // Request 3 on Origin A after empty Accept-CH: cleared cleanly.
    assert!(!captured_a[2].contains_key("sec-ch-ua-platform-version"));
    assert!(!captured_a[2].contains_key("sec-ch-ua-arch"));
}
