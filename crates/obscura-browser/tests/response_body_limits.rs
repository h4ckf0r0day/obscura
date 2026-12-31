use std::io::{Read, Write};
use std::sync::Arc;

use obscura_browser::{BrowserContext, Page};

fn spawn_fixture_server() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();

    std::thread::spawn(move || {
        for incoming in listener.incoming() {
            let Ok(mut stream) = incoming else {
                continue;
            };
            std::thread::spawn(move || {
                let mut request = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    let Ok(read) = stream.read(&mut chunk) else {
                        return;
                    };
                    if read == 0 {
                        return;
                    }
                    request.extend_from_slice(&chunk[..read]);
                    if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                        break;
                    }
                }
                let path = std::str::from_utf8(&request)
                    .ok()
                    .and_then(|hdr| hdr.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (content_type, body): (&str, String) = match path {
                    "/small-a" => ("text/html", "<p>small-a</p>".to_string()),
                    "/small-b" => ("text/html", "<p>small-b</p>".to_string()),
                    "/large" => ("text/html", format!("<p>{}</p>", "X".repeat(256))),
                    "/api" => ("application/json", r#"{"ok":true}"#.to_string()),
                    _ => (
                        "text/html",
                        "<!doctype html><html><body><p>home</p></body></html>".to_string(),
                    ),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });

    format!("http://{address}")
}

fn network_request_ids(page: &Page) -> Vec<String> {
    page.network_events
        .iter()
        .map(|ev| ev.request_id.clone())
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn set_response_body_limits_controls_per_page_retention_and_eviction() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base_url = spawn_fixture_server();
    let context = Arc::new(BrowserContext::with_storage_and_network(
        "response-body-limits".to_string(),
        None,
        false,
        None,
        None,
        true,
    ));
    let mut page = Page::new("response-body-limits-page".to_string(), context);

    // Default behavior retains response bodies for CDP callers.
    page.navigate(&format!("{base_url}/small-a")).await.unwrap();
    let first_id = network_request_ids(&page).pop().expect("first request id");
    assert_eq!(
        page.get_response_body(&first_id).map(|b| b.body),
        Some(b"<p>small-a</p>".to_vec())
    );

    // Passing (0, 0) immediately frees retained bodies and disables future retention.
    page.set_response_body_limits(0, 0);
    assert!(
        page.get_response_body(&first_id).is_none(),
        "set_response_body_limits(0, 0) must immediately free buffered bodies"
    );

    page.navigate(&format!("{base_url}/small-b")).await.unwrap();
    let second_id = network_request_ids(&page).pop().expect("second request id");
    assert!(
        page.get_response_body(&second_id).is_none(),
        "responses must not be buffered when limits are (0, 0)"
    );

    // JS-side fetch bodies must not be transferred into Page on suspend_js() when (0, 0).
    page.evaluate("fetch('/api').then(r => r.text()).then(t => { window.__api = t; });");
    for _ in 0..20 {
        page.settle(100).await;
        if page.evaluate("Boolean(window.__api)").as_bool() == Some(true) {
            break;
        }
    }
    assert_eq!(
        page.evaluate("window.__api").as_str(),
        Some(r#"{"ok":true}"#)
    );
    page.suspend_js();
    for id in network_request_ids(&page) {
        assert!(
            page.get_response_body(&id).is_none(),
            "suspend_js must not retain JS response bodies when limits are (0, 0)"
        );
    }

    // Non-zero per-page limits enforce both max_bytes and max_entries without env mutation.
    page.set_response_body_limits(1, 32);
    page.navigate(&format!("{base_url}/large")).await.unwrap();
    let large_id = network_request_ids(&page).pop().expect("large request id");
    assert!(
        page.get_response_body(&large_id).is_none(),
        "body larger than max_bytes (32) must be skipped"
    );

    page.navigate(&format!("{base_url}/small-a")).await.unwrap();
    let small_a_id = network_request_ids(&page).pop().expect("small-a request id");
    assert_eq!(
        page.get_response_body(&small_a_id).map(|b| b.body),
        Some(b"<p>small-a</p>".to_vec())
    );

    page.navigate(&format!("{base_url}/small-b")).await.unwrap();
    let small_b_id = network_request_ids(&page).pop().expect("small-b request id");
    assert!(
        page.get_response_body(&small_a_id).is_none(),
        "older entry must be evicted when max_entries == 1"
    );
    assert_eq!(
        page.get_response_body(&small_b_id).map(|b| b.body),
        Some(b"<p>small-b</p>".to_vec())
    );
}
