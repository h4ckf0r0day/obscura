#[cfg(feature = "stealth")]
use std::collections::HashMap;
use std::sync::Arc;

use obscura_net::{CookieJar, ObscuraHttpClient};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn read_http_request(socket: &mut tokio::net::TcpStream) -> (String, Vec<u8>) {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = socket.read(&mut chunk).await.unwrap();
        assert!(n > 0);
        data.extend_from_slice(&chunk[..n]);
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8(data[..end].to_vec()).unwrap();
            let size = head
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                .unwrap_or(0);
            if data.len() >= end + 4 + size {
                return (head, data[end + 4..end + 4 + size].to_vec());
            }
        }
    }
}

fn content_length_header(head: &str) -> Option<String> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.trim().to_string())
}

async fn verify_empty_body_methods(stealth: bool) {
    let cases: [(&str, Option<Vec<u8>>, Option<&str>); 6] = [
        ("POST", None, Some("0")),
        ("POST", Some(Vec::new()), Some("0")),
        ("PUT", None, Some("0")),
        ("PATCH", None, Some("0")),
        ("GET", None, None),
        ("POST", Some(b"hello".to_vec()), Some("5")),
    ];

    for (method, body, expected_cl) in cases {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = url::Url::parse(&format!("http://{}/endpoint", listener.local_addr().unwrap()))
            .unwrap();
        let expected_body = body.clone().unwrap_or_default();
        let expected_cl_owned = expected_cl.map(str::to_owned);
        let method_owned = method.to_owned();

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (head, recv_body) = read_http_request(&mut stream).await;
            assert!(
                head.starts_with(&format!("{method_owned} /endpoint ")),
                "unexpected request line: {head}"
            );
            let actual_cl = content_length_header(&head);
            assert_eq!(
                actual_cl, expected_cl_owned,
                "method={method_owned} stealth={stealth} head={head}"
            );
            assert_eq!(recv_body, expected_body);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await
                .unwrap();
        });

        #[cfg(feature = "stealth")]
        let resp = if stealth {
            obscura_net::StealthHttpClient::with_proxy(Arc::new(CookieJar::new()), None, true)
                .fetch_navigation_request(&url, method, body, None, None)
                .await
                .unwrap()
        } else {
            ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true)
                .fetch_navigation_request(&url, method, body, None, None)
                .await
                .unwrap()
        };
        #[cfg(not(feature = "stealth"))]
        let resp = {
            assert!(!stealth);
            ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true)
                .fetch_navigation_request(&url, method, body, None, None)
                .await
                .unwrap()
        };

        assert_eq!(resp.status, 200);
        server.await.unwrap();
    }
}

#[tokio::test]
async fn empty_post_put_patch_send_content_length_zero() {
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        verify_empty_body_methods(false),
    )
    .await
    .unwrap();
}

#[cfg(feature = "stealth")]
#[tokio::test]
async fn empty_post_put_patch_send_content_length_zero_in_stealth() {
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        verify_empty_body_methods(true),
    )
    .await
    .unwrap();

    // Also verify StealthHttpClient::send_single_headers_with_context (used by JS fetch()).
    for (method, body, expected_cl) in [
        ("POST", &b""[..], Some("0")),
        ("PUT", &b""[..], Some("0")),
        ("PATCH", &b""[..], Some("0")),
        ("GET", &b""[..], None),
        ("POST", &b"ping"[..], Some("4")),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url =
            url::Url::parse(&format!("http://{}/fetch", listener.local_addr().unwrap())).unwrap();
        let expected_cl_owned = expected_cl.map(str::to_owned);
        let expected_body = body.to_vec();
        let method_owned = method.to_owned();

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (head, recv_body) = read_http_request(&mut stream).await;
            assert!(head.starts_with(&format!("{method_owned} /fetch ")));
            assert_eq!(content_length_header(&head), expected_cl_owned, "{head}");
            assert_eq!(recv_body, expected_body);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await
                .unwrap();
        });

        let client =
            obscura_net::StealthHttpClient::with_proxy(Arc::new(CookieJar::new()), None, true);
        let resp = client
            .send_single_headers_with_context(
                method,
                &url,
                &HashMap::new(),
                body,
                None,
                false,
                1024,
            )
            .await
            .unwrap();
        assert_eq!(resp.status, 200);
        let _ = resp.body.await.unwrap();
        server.await.unwrap();
    }
}
