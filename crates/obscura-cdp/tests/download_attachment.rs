//! Regression for issue #1541: a response with `Content-Disposition:
//! attachment` must be delivered as a download, not opened as a page. Before
//! the fix `Browser.setDownloadBehavior` was a no-op ack, no download events
//! were emitted, no file was saved, and the page navigated to the attachment.

use obscura_cdp::dispatch::{dispatch, CdpContext};
use obscura_cdp::types::CdpRequest;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const CSV: &str = "name,count\nrk,1\n";

async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return; };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let read = socket.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..read]).to_string();
                let response = if request.starts_with("GET /f") {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/csv\r\nContent-Disposition: attachment; filename=\"rk.csv\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{CSV}",
                        CSV.len()
                    )
                } else {
                    let body = r#"<!doctype html><title>downloads</title><a id="d" href="/f">rk.csv</a>"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

async fn cdp(ctx: &mut CdpContext, id: u64, method: &str, params: Value, session: Option<&str>) -> Value {
    let resp = dispatch(
        &CdpRequest { id, method: method.to_string(), params, session_id: session.map(str::to_string) },
        ctx,
    ).await;
    assert!(resp.error.is_none(), "CDP {method} failed: {:?}", resp.error);
    resp.result.unwrap_or_else(|| json!({}))
}

#[tokio::test(flavor = "current_thread")]
async fn attachment_navigation_downloads_instead_of_navigating() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let origin = serve().await;
    let dir = std::env::temp_dir().join(format!("obscura-download-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let mut ctx = CdpContext::new();
    let created = cdp(&mut ctx, 1, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let target = created["targetId"].as_str().unwrap().to_string();
    let attached = cdp(&mut ctx, 2, "Target.attachToTarget", json!({"targetId": target, "flatten": true}), None).await;
    let session = attached["sessionId"].as_str().unwrap().to_string();
    cdp(&mut ctx, 3, "Page.enable", json!({}), Some(&session)).await;
    cdp(&mut ctx, 4, "Browser.setDownloadBehavior",
        json!({"behavior": "allowAndName", "downloadPath": dir, "eventsEnabled": true}), None).await;

    cdp(&mut ctx, 5, "Page.navigate", json!({"url": origin}), Some(&session)).await;
    let before = ctx.pages[0].url_string();
    cdp(&mut ctx, 6, "Page.navigate", json!({"url": format!("{origin}/f")}), Some(&session)).await;

    // The document must not be replaced by the attachment.
    assert_eq!(ctx.pages[0].url_string(), before, "attachment navigation replaced the document");

    let events: Vec<&Value> = ctx.pending_events.iter()
        .filter(|event| event.method.starts_with("Page.download") || event.method.starts_with("Browser.download"))
        .map(|event| &event.params)
        .collect();
    assert_eq!(events.len(), 4, "expected Page/Browser download events, got {:?}", events);
    assert_eq!(events[0]["suggestedFilename"], json!("rk.csv"));

    let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(entries.len(), 1, "expected one saved download, got {entries:?}");
    assert_eq!(std::fs::read_to_string(&entries[0]).unwrap(), CSV);
    let guid = events[0]["guid"].as_str().unwrap();
    assert_eq!(entries[0].file_name().unwrap().to_str().unwrap(), guid);
    let _ = std::fs::remove_dir_all(&dir);
}
