//! Focused regression test for the script deadline rejecting a document that
//! is already usable (issue #40, defect 5).
//!
//! `https://www.canada.ca/en.html` renders thousands of characters of real
//! content and still burns the whole budget, logging `script deadline reached
//! with load-delaying dynamic scripts still pending`, so a 30 s budget rejects
//! it. A document whose parse and own script phase finished is usable: only the
//! load-delaying dynamic scripts are still pending, so the navigation must
//! return the document instead of failing it.
//!
//! The fixture server lives in this file on purpose: shared test support is
//! owned by other agents working on the same defect set.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use obscura_browser::{BrowserContext, Page};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Enough real content that the document is unambiguously usable.
const REAL_CONTENT: &str = "Canada.ca renders real content that must survive a script deadline. ";

fn page() -> Page {
    Page::new(
        "script-deadline".into(),
        Arc::new(BrowserContext::with_storage_and_network(
            "script-deadline".into(),
            None,
            false,
            None,
            None,
            true,
        )),
    )
}

async fn read_path(stream: &mut TcpStream) -> Option<String> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&chunk[..n]);
        if raw.windows(4).any(|window| window == b"\r\n\r\n") || raw.len() >= 65_536 {
            break;
        }
    }
    if raw.is_empty() {
        return None;
    }
    let request = String::from_utf8_lossy(&raw);
    request
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)
        .map(str::to_string)
}

/// Serves a usable document that prepares a load-delaying dynamic script whose
/// fetch never completes, and counts `/never` requests.
async fn serve() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let never_requests = Arc::new(AtomicUsize::new(0));
    let counted = never_requests.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let counted = counted.clone();
            tokio::spawn(async move {
                let Some(path) = read_path(&mut stream).await else {
                    return;
                };
                if path == "/never" {
                    counted.fetch_add(1, Ordering::SeqCst);
                    // Never answer: the dynamic script stays in the document's
                    // load-event delay set for the whole budget.
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    return;
                }
                let body = format!(
                    "<!doctype html><title>usable</title><main id=content>{content}</main>\
                     <script>var s = document.createElement('script'); s.src = '/never'; \
                     document.head.appendChild(s);</script>",
                    content = REAL_CONTENT.repeat(40)
                );
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (origin, never_requests)
}

#[tokio::test(flavor = "current_thread")]
async fn a_usable_document_is_returned_when_load_delaying_scripts_hit_the_deadline() {
    let (origin, never_requests) = serve().await;
    let mut page = page();
    page.set_navigation_timeout(Duration::from_millis(2_000));

    let result = page.navigate(&format!("{origin}/")).await;

    assert!(
        result.is_ok(),
        "a document that is already usable must not be rejected by the script deadline: {result:?}"
    );
    let text = page
        .with_dom(|dom| {
            dom.query_selector("#content")
                .ok()
                .flatten()
                .map(|nid| dom.text_content(nid))
                .unwrap_or_default()
        })
        .unwrap_or_default();
    assert!(
        text.contains("must survive a script deadline"),
        "the retained document must keep its real content, got {} characters",
        text.len()
    );
    assert!(
        never_requests.load(Ordering::SeqCst) >= 1,
        "the load-delaying dynamic script must have been requested"
    );
    assert_eq!(
        page.evaluate("globalThis.__obscura_hasPendingLoadDelayingScripts?.() === true"),
        serde_json::Value::Bool(true),
        "the document must be returned with the load-delaying script still pending"
    );
}
