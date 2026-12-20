//! Focused regression tests for `<meta http-equiv="Refresh">` (issue #40,
//! defect 2).
//!
//! `https://www.chromium.org/` answers a 151-byte stub whose only content is
//! `<meta http-equiv="Refresh" content="0; url='/chromium-projects'">`. A
//! browser resolves that URL against the document URL and navigates to it
//! after parsing; Obscura used to stop on the stub and return no visible text.
//!
//! The fixture server lives in this file on purpose: shared test support is
//! owned by other agents working on the same defect set.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use obscura_browser::{BrowserContext, Page};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Must match `obscura_browser::page::MAX_META_REFRESH_HOPS`. A refresh loop
/// (A refreshes to B, B refreshes to A) must stop after this many hops.
const MAX_META_REFRESH_HOPS: usize = 5;

/// A refresh whose delay is longer than the documented limit is not followed.
const LONG_DELAY_SECONDS: u64 = 30;

fn page() -> Page {
    Page::new(
        "meta-refresh".into(),
        Arc::new(BrowserContext::with_storage_and_network(
            "meta-refresh".into(),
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

async fn respond(stream: &mut TcpStream, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// Serves the refresh fixtures and records every requested path.
async fn serve() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = requests.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let recorded = recorded.clone();
            tokio::spawn(async move {
                let Some(path) = read_path(&mut stream).await else {
                    return;
                };
                recorded.lock().unwrap().push(path.clone());
                match path.as_str() {
                    // The chromium.org shape: quoted relative target, delay 0.
                    "/stub" => {
                        respond(
                            &mut stream,
                            "text/html",
                            "<!doctype html><title>stub</title><meta http-equiv=\"Refresh\" content=\"0; url='/target'\"><p>redirecting</p>",
                        )
                        .await
                    }
                    // Relative target without a leading slash, no spaces, upper case keyword.
                    "/relative" => {
                        respond(
                            &mut stream,
                            "text/html",
                            "<!doctype html><title>relative</title><meta http-equiv=\"REFRESH\" content=\"0;URL=target\"><p>redirecting</p>",
                        )
                        .await
                    }
                    // No delay at all: treated as 0.
                    "/missing-delay" => {
                        respond(
                            &mut stream,
                            "text/html",
                            "<!doctype html><title>missing</title><meta http-equiv=\"refresh\" content=\"url=/target\"><p>redirecting</p>",
                        )
                        .await
                    }
                    // A long delay is an interstitial, not a redirect.
                    "/long-delay" => {
                        respond(
                            &mut stream,
                            "text/html",
                            &format!(
                                "<!doctype html><title>long</title><meta http-equiv=\"refresh\" content=\"{LONG_DELAY_SECONDS}; url='/target'\"><p id=stay>interstitial</p>"
                            ),
                        )
                        .await
                    }
                    // A refresh loop that must stop at the documented cap.
                    "/loop-a" => {
                        respond(
                            &mut stream,
                            "text/html",
                            "<!doctype html><title>loop a</title><meta http-equiv=\"refresh\" content=\"0; url='/loop-b'\"><p>loop a</p>",
                        )
                        .await
                    }
                    "/loop-b" => {
                        respond(
                            &mut stream,
                            "text/html",
                            "<!doctype html><title>loop b</title><meta http-equiv=\"refresh\" content=\"0; url='/loop-a'\"><p>loop b</p>",
                        )
                        .await
                    }
                    // Not an HTML document: the refresh must be ignored.
                    "/plain" => {
                        respond(
                            &mut stream,
                            "text/plain",
                            "<meta http-equiv=\"refresh\" content=\"0; url='/target'\">",
                        )
                        .await
                    }
                    // Only http(s) targets are followed.
                    "/scheme" => {
                        respond(
                            &mut stream,
                            "text/html",
                            "<!doctype html><title>scheme</title><meta http-equiv=\"refresh\" content=\"0; url='data:text/html,<p id=data-target>data</p>'\"><p id=stay>stay</p>",
                        )
                        .await
                    }
                    // A refresh with no URL is a reload, never a navigation.
                    "/reload" => {
                        respond(
                            &mut stream,
                            "text/html",
                            "<!doctype html><title>reload</title><meta http-equiv=\"refresh\" content=\"5\"><p id=stay>stay</p>",
                        )
                        .await
                    }
                    "/target" => {
                        respond(
                            &mut stream,
                            "text/html",
                            "<!doctype html><title>target</title><main id=real>real target content</main>",
                        )
                        .await
                    }
                    _ => respond(&mut stream, "text/html", "<!doctype html><title>404</title>").await,
                }
            });
        }
    });
    (origin, requests)
}

fn text_of(page: &Page, selector: &str) -> String {
    page.with_dom(|dom| {
        dom.query_selector(selector)
            .ok()
            .flatten()
            .map(|nid| dom.text_content(nid))
            .unwrap_or_default()
    })
    .unwrap_or_default()
}

#[tokio::test(flavor = "current_thread")]
async fn quoted_relative_refresh_target_is_followed() {
    let (origin, requests) = serve().await;
    let mut page = page();
    page.navigate(&format!("{origin}/stub")).await.unwrap();
    assert_eq!(page.url_string(), format!("{origin}/target"));
    assert_eq!(text_of(&page, "#real"), "real target content");
    assert_eq!(
        *requests.lock().unwrap(),
        vec!["/stub".to_string(), "/target".to_string()]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn relative_refresh_target_is_resolved_against_the_document_url() {
    let (origin, _) = serve().await;
    let mut page = page();
    page.navigate(&format!("{origin}/relative")).await.unwrap();
    assert_eq!(page.url_string(), format!("{origin}/target"));
    assert_eq!(text_of(&page, "#real"), "real target content");
}

#[tokio::test(flavor = "current_thread")]
async fn refresh_without_a_delay_is_followed() {
    let (origin, _) = serve().await;
    let mut page = page();
    page.navigate(&format!("{origin}/missing-delay"))
        .await
        .unwrap();
    assert_eq!(page.url_string(), format!("{origin}/target"));
    assert_eq!(text_of(&page, "#real"), "real target content");
}

#[tokio::test(flavor = "current_thread")]
async fn refresh_with_a_long_delay_is_not_followed() {
    let (origin, requests) = serve().await;
    let mut page = page();
    page.navigate(&format!("{origin}/long-delay"))
        .await
        .unwrap();
    assert_eq!(page.url_string(), format!("{origin}/long-delay"));
    assert_eq!(text_of(&page, "#stay"), "interstitial");
    assert_eq!(*requests.lock().unwrap(), vec!["/long-delay".to_string()]);
}

#[tokio::test(flavor = "current_thread")]
async fn refresh_loop_stops_at_the_documented_cap() {
    let (origin, requests) = serve().await;
    let mut page = page();
    page.set_navigation_timeout(Duration::from_secs(20));
    page.navigate(&format!("{origin}/loop-a")).await.unwrap();
    let seen = requests.lock().unwrap().len();
    assert!(
        seen >= 2,
        "the first refresh must be followed, saw {seen} request(s)"
    );
    assert!(
        seen <= 1 + MAX_META_REFRESH_HOPS,
        "the refresh chain must stop at the documented cap, saw {seen} request(s)"
    );
    let url = page.url_string();
    assert!(
        url == format!("{origin}/loop-a") || url == format!("{origin}/loop-b"),
        "the last document of the capped chain must be retained, got {url}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn refresh_is_not_followed_for_a_non_html_document() {
    let (origin, requests) = serve().await;
    let mut page = page();
    page.navigate(&format!("{origin}/plain")).await.unwrap();
    assert_eq!(page.url_string(), format!("{origin}/plain"));
    assert_eq!(*requests.lock().unwrap(), vec!["/plain".to_string()]);
}

#[tokio::test(flavor = "current_thread")]
async fn refresh_to_a_non_http_target_is_not_followed() {
    let (origin, requests) = serve().await;
    let mut page = page();
    page.navigate(&format!("{origin}/scheme")).await.unwrap();
    assert_eq!(page.url_string(), format!("{origin}/scheme"));
    assert_eq!(text_of(&page, "#stay"), "stay");
    assert_eq!(text_of(&page, "#data-target"), "");
    assert_eq!(*requests.lock().unwrap(), vec!["/scheme".to_string()]);
}

#[tokio::test(flavor = "current_thread")]
async fn refresh_without_a_url_is_not_followed() {
    let (origin, requests) = serve().await;
    let mut page = page();
    page.navigate(&format!("{origin}/reload")).await.unwrap();
    assert_eq!(page.url_string(), format!("{origin}/reload"));
    assert_eq!(text_of(&page, "#stay"), "stay");
    assert_eq!(*requests.lock().unwrap(), vec!["/reload".to_string()]);
}
