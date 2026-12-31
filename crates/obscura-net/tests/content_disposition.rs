use std::io::{Read, Write};
use std::net::TcpListener;

use obscura_net::{parse_content_disposition_attachment, ObscuraHttpClient, ObscuraNetError};
use url::Url;

#[test]
fn parse_content_disposition_prefers_rfc5987_and_ignores_inline() {
    assert_eq!(
        parse_content_disposition_attachment(
            r#"attachment; filename="fallback.txt"; filename*=UTF-8''receipt%202026.pdf"#
        ),
        Some(Some("receipt 2026.pdf".to_string()))
    );
    assert_eq!(
        parse_content_disposition_attachment(r#"ATTACHMENT; FILENAME="report;q1.csv""#),
        Some(Some("report;q1.csv".to_string()))
    );
    assert_eq!(
        parse_content_disposition_attachment(r#"attachment; filename="escaped\"quote.bin""#),
        Some(Some(r#"escaped"quote.bin"#.to_string()))
    );
    assert_eq!(
        parse_content_disposition_attachment("attachment"),
        Some(None)
    );
    assert_eq!(
        parse_content_disposition_attachment(r#"inline; filename="preview.pdf""#),
        None
    );
    assert_eq!(parse_content_disposition_attachment(""), None);
}

#[tokio::test(flavor = "current_thread")]
async fn fetch_navigation_enforces_streaming_download_cap_only_for_attachments() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    std::thread::spawn(move || {
        for incoming in listener.incoming() {
            let Ok(mut stream) = incoming else {
                continue;
            };
            std::thread::spawn(move || {
                let mut req = [0u8; 2048];
                let read = stream.read(&mut req).unwrap_or(0);
                let head = std::str::from_utf8(&req[..read]).unwrap_or("");
                let path = head.split_whitespace().nth(1).unwrap_or("/");
                let body = vec![b'A'; 4096];
                let response = if path == "/attachment" {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"big.bin\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                };
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            });
        }
    });

    let client = ObscuraHttpClient::with_full_options(
        std::sync::Arc::new(obscura_net::CookieJar::new()),
        None,
        true,
    );

    let doc_url = Url::parse(&format!("http://{addr}/page")).unwrap();
    let doc = client
        .fetch_navigation_request_with_download_cap(&doc_url, "GET", None, None, None, None, Some(512))
        .await
        .expect("normal document should not be constrained by download_max_bytes");
    assert_eq!(doc.body.len(), 4096);

    let dl_url = Url::parse(&format!("http://{addr}/attachment")).unwrap();
    let err = client
        .fetch_navigation_request_with_download_cap(&dl_url, "GET", None, None, None, None, Some(512))
        .await
        .expect_err("oversized attachment must fail during streaming read");
    assert!(
        matches!(err, ObscuraNetError::ResponseTooLarge { limit: 512, .. }),
        "expected ResponseTooLarge(512), got {err:?}"
    );
}
