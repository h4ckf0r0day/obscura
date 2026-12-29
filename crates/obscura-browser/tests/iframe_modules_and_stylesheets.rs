//! Integration tests for child `<iframe>` ES module execution, external
//! stylesheet loading, `PermissionStatus` `EventTarget`, and `Path2D` curves.

use std::sync::Arc;

use obscura_browser::{BrowserContext, Page};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::test]
async fn iframe_executes_es_modules_with_importmap_dynamic_import_and_isolation() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (ct, body) = match path {
                    "/" => (
                        "text/html; charset=utf-8",
                        format!(
                            "<!doctype html><html><head>\
                             <script>\
                             window.__parentSecret='top-only';\
                             window.__iframeLoaded=false;\
                             window.__report=null;\
                             window.addEventListener('message', (e) => {{ window.__report = e.data; }});\
                             </script></head><body>\
                             <iframe src=\"http://{addr}/child\" onload=\"window.__iframeLoaded=true\"></iframe>\
                             </body></html>"
                        ),
                    ),
                    "/child" => (
                        "text/html; charset=utf-8",
                        format!(
                            "<!doctype html><html><head>\
                             <script type=\"importmap\">{{\"imports\":{{\"palette\":\"http://{addr}/palette.js\"}}}}</script>\
                             <script type=\"module\" src=\"/child-app.js\"></script>\
                             </head><body><div id=\"root\"></div></body></html>"
                        ),
                    ),
                    "/palette.js" => (
                        "application/javascript",
                        "export const fill = 'rgb(0, 220, 240)';".to_string(),
                    ),
                    "/chunk.js" => (
                        "application/javascript",
                        "export const ready = true;".to_string(),
                    ),
                    "/child-app.js" => (
                        "application/javascript",
                        "import { fill } from 'palette';\n\
                         const chunk = await import('./chunk.js');\n\
                         const leaked = typeof window.__parentSecret;\n\
                         const perm = await navigator.permissions.query({ name: 'geolocation' });\n\
                         const permOk = typeof perm.addEventListener === 'function' && typeof perm.removeEventListener === 'function';\n\
                         const p2d = new Path2D();\n\
                         const pathOk = typeof p2d.bezierCurveTo === 'function' && typeof p2d.roundRect === 'function';\n\
                         window.parent.postMessage({ fill, ready: chunk.ready, leaked, meta: import.meta.url, permOk, pathOk }, '*');\n"
                        .to_string(),
                    ),
                    _ => ("text/plain", "not found".to_string()),
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });

    let context = Arc::new(BrowserContext::with_storage_and_network(
        "iframe-esm-integration".to_string(),
        None,
        false,
        None,
        None,
        true,
    ));
    let mut page = Page::new("iframe-esm-integration".to_string(), context);
    page.navigate(&format!("http://{addr}/"))
        .await
        .expect("navigate parent");
    page.settle(300).await;

    let loaded = page.evaluate("window.__iframeLoaded");
    assert_eq!(loaded, json!(true), "expected owner <iframe onload> to fire");

    let report = page.evaluate("window.__report");
    assert_eq!(report["fill"], json!("rgb(0, 220, 240)"));
    assert_eq!(report["ready"], json!(true));
    assert_eq!(report["leaked"], json!("undefined"));
    assert_eq!(report["permOk"], json!(true));
    assert_eq!(report["pathOk"], json!(true));
    assert!(
        report["meta"]
            .as_str()
            .is_some_and(|s| s.ends_with("/child-app.js")),
        "unexpected import.meta.url: {report:?}"
    );
    server.abort();
}

#[tokio::test]
async fn iframe_fetches_external_stylesheet_before_scripts_run() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (ct, body) = match path {
                    "/" => (
                        "text/html; charset=utf-8",
                        format!(
                            "<!doctype html><html><head><script>\
                             window.__cssReport=null;\
                             window.addEventListener('message', (e) => {{ window.__cssReport = e.data; }});\
                             </script></head><body>\
                             <iframe src=\"http://{addr}/child\"></iframe>\
                             </body></html>"
                        ),
                    ),
                    "/child" => (
                        "text/html; charset=utf-8",
                        "<!doctype html><html><head>\
                         <link rel=\"stylesheet\" href=\"/style.css\">\
                         </head><body><div id=\"panel\"></div>\
                         <script>\
                         window.addEventListener('load', () => {\
                           const el = document.getElementById('panel');\
                           const cs = getComputedStyle(el);\
                           window.parent.postMessage({ bg: cs.backgroundColor, w: cs.width, sheets: document.styleSheets.length }, '*');\
                         });\
                         </script></body></html>"
                            .to_string(),
                    ),
                    "/style.css" => (
                        "text/css; charset=utf-8",
                        "#panel{width:240px;height:180px;background:rgb(240, 100, 20);}".to_string(),
                    ),
                    _ => ("text/plain", "not found".to_string()),
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });

    let context = Arc::new(BrowserContext::with_storage_and_network(
        "iframe-ext-css-integration".to_string(),
        None,
        false,
        None,
        None,
        true,
    ));
    let mut page = Page::new("iframe-ext-css-integration".to_string(), context);
    page.navigate(&format!("http://{addr}/"))
        .await
        .expect("navigate parent");
    page.settle(300).await;

    let report = page.evaluate("window.__cssReport");
    assert!(
        report["sheets"].as_u64().unwrap_or(0) >= 1,
        "expected linked external stylesheet in child frame, got {report:?}"
    );
    assert_eq!(report["w"], json!("240px"));
    assert_eq!(report["bg"], json!("rgb(240, 100, 20)"));
    server.abort();
}

#[tokio::test]
async fn child_iframe_concurrent_scripts_and_stylesheets_preserve_dom_order_and_apply_css() {
    use std::time::Duration;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (ct, body) = match path {
                    "/child.css" => {
                        tokio::time::sleep(Duration::from_millis(40)).await;
                        ("text/css", "#box { width: 222px; }")
                    }
                    "/s1.js" => {
                        // Deliberately slower than s2.js to prove concurrent fetch still runs s1 before s2.
                        tokio::time::sleep(Duration::from_millis(60)).await;
                        (
                            "application/javascript",
                            "window.__order = (window.__order || []).concat(['s1:' + document.styleSheets.length]);",
                        )
                    }
                    "/s2.js" => (
                        "application/javascript",
                        "window.__order = (window.__order || []).concat(['s2']);\
                         window.parent.postMessage(window.__order, '*');",
                    ),
                    "/child" => (
                        "text/html",
                        "<!doctype html><html><head><link rel=\"stylesheet\" href=\"/child.css\"></head>\
                         <body><div id=\"box\">hi</div>\
                         <script src=\"/s1.js\"></script><script src=\"/s2.js\"></script></body></html>",
                    ),
                    _ => (
                        "text/html",
                        "<!doctype html><html><head><script>\
                         window.__orderReport = null;\
                         window.addEventListener('message', (e) => { window.__orderReport = e.data; });\
                         </script></head><body><iframe src=\"/child\"></iframe></body></html>",
                    ),
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });

    let context = Arc::new(BrowserContext::with_storage_and_network(
        "iframe-concurrent-order".to_string(),
        None,
        false,
        None,
        None,
        true,
    ));
    let mut page = Page::new("iframe-concurrent-order-page".to_string(), context);
    page.navigate(&format!("http://{addr}/"))
        .await
        .expect("navigate");
    page.settle(300).await;
    server.abort();

    let order = page.evaluate("window.__orderReport");
    assert_eq!(
        order,
        json!(["s1:1", "s2"]),
        "external stylesheet must install before scripts and scripts must run in strict DOM order"
    );
}

#[tokio::test]
async fn child_iframe_navigation_respects_tight_navigation_deadline() {
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                if path == "/hang.js" {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
                let (ct, body) = match path {
                    "/child" => (
                        "text/html",
                        "<!doctype html><html><body><script src=\"/hang.js\"></script></body></html>",
                    ),
                    "/hang.js" => ("application/javascript", "window.__hung = true;"),
                    _ => (
                        "text/html",
                        "<!doctype html><html><body><iframe src=\"/child\"></iframe></body></html>",
                    ),
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });

    let context = Arc::new(BrowserContext::with_storage_and_network(
        "iframe-deadline".to_string(),
        None,
        false,
        None,
        None,
        true,
    ));
    let mut page = Page::new("iframe-deadline-page".to_string(), context);
    page.set_navigation_timeout(Duration::from_millis(600));
    let started = Instant::now();
    let _ = page.navigate(&format!("http://{addr}/")).await;
    let elapsed = started.elapsed();
    server.abort();

    assert!(
        elapsed < Duration::from_secs(2),
        "hanging child-iframe script must be bounded by navigation deadline, elapsed={elapsed:?}"
    );
}
