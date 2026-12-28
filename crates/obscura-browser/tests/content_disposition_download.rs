use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;

use obscura_browser::{BrowserContext, DownloadPolicy, Page, PageError};

fn spawn_download_server() -> String {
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
                match path {
                    "/app" => {
                        let body = b"<!doctype html><html><head><title>Active App</title></head><body><div id='state'>ready</div><script>window.__marker = 'alive-42';</script></body></html>";
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(body);
                    }
                    "/download" => {
                        let body = b"%PDF-1.4\nhello-download";
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"fallback.pdf\"; filename*=UTF-8''receipt%202026.pdf\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(body);
                    }
                    "/oversized" => {
                        let body = vec![b'Z'; 4096];
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"huge.bin\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&body);
                    }
                    "/inline" => {
                        let body = b"<!doctype html><html><head><title>Inline Doc</title></head><body>inline-ok</body></html>";
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Disposition: inline; filename=\"view.html\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(body);
                    }
                    _ => {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
                let _ = stream.flush();
            });
        }
    });

    format!("http://{addr}")
}

#[tokio::test(flavor = "current_thread")]
async fn page_intercepts_attachment_downloads_preserves_dom_and_enforces_byte_cap() {
    let base_url = spawn_download_server();
    let context = Arc::new(BrowserContext::with_storage_and_network(
        "download-interception".to_string(),
        None,
        false,
        None,
        None,
        true,
    ));
    let mut page = Page::new("download-page".to_string(), context);
    page.set_download_policy(Some(DownloadPolicy {
        max_bytes: 1024,
        intercept_attachment: true,
    }));

    let app_url = format!("{base_url}/app");
    page.navigate(&app_url).await.unwrap();
    assert_eq!(page.title, "Active App");
    assert_eq!(page.evaluate("window.__marker"), serde_json::json!("alive-42"));

    // Attachment within cap is captured without mutating the active document.
    let dl_url = format!("{base_url}/download");
    page.navigate(&dl_url).await.unwrap();
    assert_eq!(page.url_string(), app_url);
    assert_eq!(page.title, "Active App");
    assert_eq!(page.evaluate("window.__marker"), serde_json::json!("alive-42"));

    let downloads = page.take_captured_downloads();
    assert_eq!(downloads.len(), 1);
    assert_eq!(downloads[0].url, dl_url);
    assert_eq!(
        downloads[0].suggested_filename.as_deref(),
        Some("receipt 2026.pdf")
    );
    assert_eq!(downloads[0].content_type.as_deref(), Some("application/pdf"));
    assert_eq!(downloads[0].bytes, b"%PDF-1.4\nhello-download");
    assert!(page.take_captured_downloads().is_empty());

    // Oversized attachment fails with DownloadLimitExceeded and keeps the active document intact.
    let err = page
        .navigate(&format!("{base_url}/oversized"))
        .await
        .expect_err("oversized attachment must fail");
    assert!(
        matches!(err, PageError::DownloadLimitExceeded(1024)),
        "expected DownloadLimitExceeded(1024), got {err:?}"
    );
    assert_eq!(page.url_string(), app_url);
    assert_eq!(page.evaluate("window.__marker"), serde_json::json!("alive-42"));
    assert!(page.take_captured_downloads().is_empty());

    // `Content-Disposition: inline` commits as a normal document navigation.
    let inline_url = format!("{base_url}/inline");
    page.navigate(&inline_url).await.unwrap();
    assert_eq!(page.url_string(), inline_url);
    assert_eq!(page.title, "Inline Doc");
    assert!(page.take_captured_downloads().is_empty());
}
