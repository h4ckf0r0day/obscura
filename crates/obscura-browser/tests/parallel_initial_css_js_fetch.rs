use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use obscura_browser::{BrowserContext, Page, WaitUntil};
use obscura_js::ops::InterceptResolution;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{Barrier, Notify, RwLock};

static ENV_LOCK: RwLock<()> = RwLock::const_new(());

fn test_page(stealth: bool) -> Page {
    Page::new(
        "parallel-prefetch".into(),
        Arc::new(BrowserContext::with_storage_and_network(
            "parallel-prefetch".into(),
            None,
            stealth,
            None,
            None,
            true,
        )),
    )
}

async fn read_request_path(stream: &mut tokio::net::TcpStream) -> Option<String> {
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
    let req = String::from_utf8_lossy(&raw);
    let first_line = req.lines().next()?;
    let path = first_line.split_whitespace().nth(1)?;
    Some(path.to_string())
}

async fn write_response(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    content_type: &str,
    body: &str,
) {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        504 => "Gateway Timeout",
        _ => "Error",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

struct EnvGuard {
    key: &'static str,
    previous: Option<String>,
}

impl EnvGuard {
    fn set(key: &'static str, value: &str) -> Self {
        let previous = std::env::var(key).ok();
        // Safe in nextest (per-test process isolation); restores prior value on drop.
        unsafe { std::env::set_var(key, value) };
        Self { key, previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(prev) => unsafe { std::env::set_var(self.key, prev) },
            None => unsafe { std::env::remove_var(self.key) },
        }
    }
}

async fn check_parallel_stylesheet_and_script(stealth: bool, wait_until: WaitUntil) {
    let _env_read = ENV_LOCK.read().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let barrier = Arc::new(Barrier::new(2));
    let overlapped = Arc::new(AtomicBool::new(false));
    let barrier_srv = barrier.clone();
    let overlapped_srv = overlapped.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let barrier = barrier_srv.clone();
            let overlapped = overlapped_srv.clone();
            tokio::spawn(async move {
                let Some(path) = read_request_path(&mut stream).await else {
                    return;
                };
                match path.as_str() {
                    "/" => {
                        write_response(
                            &mut stream,
                            200,
                            "text/html; charset=utf-8",
                            r#"<!doctype html>
<html>
  <head>
    <link rel="stylesheet" href="/style.css">
    <script src="/app.js"></script>
  </head>
  <body><div id="box">hello</div></body>
</html>"#,
                        )
                        .await;
                    }
                    "/style.css" => {
                        if tokio::time::timeout(Duration::from_secs(2), barrier.wait())
                            .await
                            .is_ok()
                        {
                            overlapped.store(true, Ordering::SeqCst);
                            write_response(
                                &mut stream,
                                200,
                                "text/css",
                                "#box { color: rgb(12, 34, 56); width: 240px; }",
                            )
                            .await;
                        } else {
                            write_response(&mut stream, 504, "text/plain", "serial fetch timeout")
                                .await;
                        }
                    }
                    "/app.js" => {
                        if tokio::time::timeout(Duration::from_secs(2), barrier.wait())
                            .await
                            .is_ok()
                        {
                            overlapped.store(true, Ordering::SeqCst);
                            write_response(
                                &mut stream,
                                200,
                                "application/javascript",
                                r#"
                                    globalThis.__probe = {
                                        sheetCount: document.styleSheets.length,
                                        sheetHref: document.styleSheets[0] ? document.styleSheets[0].href : null,
                                        color: getComputedStyle(document.getElementById('box')).color,
                                        width: getComputedStyle(document.getElementById('box')).width,
                                    };
                                "#,
                            )
                            .await;
                        } else {
                            write_response(&mut stream, 504, "text/plain", "serial fetch timeout")
                                .await;
                        }
                    }
                    _ => write_response(&mut stream, 404, "text/plain", "not found").await,
                }
            });
        }
    });

    let mut page = test_page(stealth);
    page.set_navigation_timeout(Duration::from_secs(5));
    page.navigate_with_wait(&format!("{origin}/"), wait_until)
        .await
        .unwrap();

    assert!(
        overlapped.load(Ordering::SeqCst),
        "stylesheet and classic script requests must be in flight concurrently"
    );
    let probe = page.evaluate("globalThis.__probe");
    assert_eq!(probe["sheetCount"], json!(1));
    assert_eq!(probe["sheetHref"], json!(format!("{origin}/style.css")));
    #[cfg(feature = "render")]
    {
        assert_eq!(probe["color"], json!("rgb(12, 34, 56)"));
        assert_eq!(probe["width"], json!("240px"));
    }
    let has_external_css = page
        .with_dom(|dom| {
            dom.external_stylesheets()
                .values()
                .flat_map(|sheet| sheet.sources.iter())
                .any(|css| css.contains("rgb(12, 34, 56)"))
        })
        .unwrap_or(false);
    assert!(
        has_external_css,
        "external stylesheet bytes must be installed in DOM before script execution"
    );

    let resource_types: Vec<&str> = page
        .network_events
        .iter()
        .map(|event| event.resource_type.as_str())
        .collect();
    assert_eq!(resource_types, vec!["Document", "Stylesheet", "Script"]);
}

#[tokio::test(flavor = "current_thread")]
async fn initial_stylesheet_and_classic_script_fetch_in_parallel_before_execution() {
    check_parallel_stylesheet_and_script(false, WaitUntil::Load).await;
}

#[tokio::test(flavor = "current_thread")]
async fn initial_stylesheet_and_classic_script_fetch_in_parallel_on_dcl() {
    check_parallel_stylesheet_and_script(false, WaitUntil::DomContentLoaded).await;
}

#[cfg(feature = "stealth")]
#[tokio::test(flavor = "current_thread")]
async fn stealth_initial_stylesheet_and_classic_script_fetch_in_parallel() {
    check_parallel_stylesheet_and_script(true, WaitUntil::Load).await;
}

#[tokio::test(flavor = "current_thread")]
async fn parallel_prefetch_preserves_script_order_defer_nomodule_base_and_data_uri() {
    let _env_read = ENV_LOCK.read().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let barrier = Arc::new(Barrier::new(4));
    let first_js_waited = Arc::new(AtomicBool::new(false));
    let requested = Arc::new(Mutex::new(Vec::<String>::new()));
    let barrier_srv = barrier.clone();
    let first_js_waited_srv = first_js_waited.clone();
    let requested_srv = requested.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let barrier = barrier_srv.clone();
            let first_js_waited = first_js_waited_srv.clone();
            let requested = requested_srv.clone();
            tokio::spawn(async move {
                let Some(path) = read_request_path(&mut stream).await else {
                    return;
                };
                requested.lock().unwrap().push(path.clone());
                match path.as_str() {
                    "/" => {
                        write_response(
                            &mut stream,
                            200,
                            "text/html; charset=utf-8",
                            r#"<!doctype html>
<html>
  <head>
    <link rel="stylesheet" href="/base.css">
    <script>globalThis.log = [];</script>
    <script src="/pre-base.js"></script>
    <base href="/sub/">
    <script src="first.js"></script>
    <script src="first.js"></script>
    <script>globalThis.log.push('inline');</script>
    <script nomodule src="legacy.js"></script>
    <script defer src="deferred.js"></script>
    <script src="data:application/javascript,globalThis.log.push('data-uri');"></script>
  </head>
  <body><div id="target">ok</div></body>
</html>"#,
                        )
                        .await;
                    }
                    "/base.css" => {
                        let ok = tokio::time::timeout(Duration::from_secs(2), barrier.wait())
                            .await
                            .is_ok();
                        if ok {
                            write_response(
                                &mut stream,
                                200,
                                "text/css",
                                "@import url('/imported.css'); #target { width: 120px; }",
                            )
                            .await;
                        } else {
                            write_response(&mut stream, 504, "text/plain", "barrier timeout").await;
                        }
                    }
                    "/imported.css" => {
                        write_response(
                            &mut stream,
                            200,
                            "text/css",
                            "#target { color: rgb(7, 8, 9); }",
                        )
                        .await;
                    }
                    "/pre-base.js" => {
                        let ok = tokio::time::timeout(Duration::from_secs(2), barrier.wait())
                            .await
                            .is_ok();
                        if ok {
                            write_response(
                                &mut stream,
                                200,
                                "application/javascript",
                                "globalThis.log.push('pre-base');",
                            )
                            .await;
                        } else {
                            write_response(&mut stream, 504, "text/plain", "barrier timeout").await;
                        }
                    }
                    "/sub/first.js" => {
                        let ok = if !first_js_waited.swap(true, Ordering::SeqCst) {
                            tokio::time::timeout(Duration::from_secs(2), barrier.wait())
                                .await
                                .is_ok()
                        } else {
                            true
                        };
                        if ok {
                            write_response(
                                &mut stream,
                                200,
                                "application/javascript",
                                "globalThis.log.push('first');",
                            )
                            .await;
                        } else {
                            write_response(&mut stream, 504, "text/plain", "barrier timeout").await;
                        }
                    }
                    "/sub/deferred.js" => {
                        let ok = tokio::time::timeout(Duration::from_secs(2), barrier.wait())
                            .await
                            .is_ok();
                        if ok {
                            write_response(
                                &mut stream,
                                200,
                                "application/javascript",
                                "globalThis.log.push('deferred');",
                            )
                            .await;
                        } else {
                            write_response(&mut stream, 504, "text/plain", "barrier timeout").await;
                        }
                    }
                    _ => write_response(&mut stream, 404, "text/plain", "not found").await,
                }
            });
        }
    });

    let mut page = test_page(false);
    page.set_navigation_timeout(Duration::from_secs(5));
    page.navigate(&format!("{origin}/")).await.unwrap();

    assert_eq!(
        page.evaluate("globalThis.log"),
        json!(["pre-base", "first", "first", "inline", "data-uri", "deferred"])
    );
    #[cfg(feature = "render")]
    assert_eq!(
        page.evaluate(
            "[getComputedStyle(document.getElementById('target')).color, getComputedStyle(document.getElementById('target')).width]"
        ),
        json!(["rgb(7, 8, 9)", "120px"])
    );
    let has_imported_css = page
        .with_dom(|dom| {
            dom.external_stylesheets()
                .values()
                .flat_map(|sheet| sheet.sources.iter())
                .any(|css| css.contains("rgb(7, 8, 9)"))
        })
        .unwrap_or(false);
    assert!(
        has_imported_css,
        "imported stylesheet bytes must be materialized in DOM"
    );
    let paths = requested.lock().unwrap();
    assert!(
        !paths.iter().any(|path| path.contains("legacy.js")),
        "nomodule classic script must not be prefetched or requested: {paths:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn stylesheet_onload_script_and_base_mutations_override_prefetched_scripts() {
    let _env_read = ENV_LOCK.read().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let counts = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
    let counts_srv = counts.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let counts = counts_srv.clone();
            tokio::spawn(async move {
                let Some(path) = read_request_path(&mut stream).await else {
                    return;
                };
                *counts.lock().unwrap().entry(path.clone()).or_insert(0) += 1;
                match path.as_str() {
                    "/" => {
                        write_response(
                            &mut stream,
                            200,
                            "text/html; charset=utf-8",
                            r#"<!doctype html>
<html>
  <head>
    <link rel="stylesheet" href="/sheet.css"
          onload="var b = document.createElement('base'); b.setAttribute('href', '/alt/'); document.head.insertBefore(b, document.head.firstChild); var r = document.getElementById('s-remove'); if (r) r.remove(); var m = document.getElementById('s-rewrite'); if (m) m.setAttribute('src', '/kept.js');">
    <script>globalThis.ran = [];</script>
    <script id="s-remove" src="/removed.js"></script>
    <script id="s-rewrite" src="/original.js"></script>
    <script id="s-rel" src="rel.js"></script>
    <script id="s-keep" src="/kept.js"></script>
  </head>
  <body></body>
</html>"#,
                        )
                        .await;
                    }
                    "/sheet.css" => {
                        write_response(&mut stream, 200, "text/css", "body { margin: 0; }").await;
                    }
                    "/removed.js" => {
                        write_response(
                            &mut stream,
                            200,
                            "application/javascript",
                            "globalThis.ran.push('removed');",
                        )
                        .await;
                    }
                    "/original.js" => {
                        write_response(
                            &mut stream,
                            200,
                            "application/javascript",
                            "globalThis.ran.push('original');",
                        )
                        .await;
                    }
                    "/rel.js" => {
                        write_response(
                            &mut stream,
                            200,
                            "application/javascript",
                            "globalThis.ran.push('root-rel');",
                        )
                        .await;
                    }
                    "/alt/rel.js" => {
                        write_response(
                            &mut stream,
                            200,
                            "application/javascript",
                            "globalThis.ran.push('alt-rel');",
                        )
                        .await;
                    }
                    "/kept.js" => {
                        write_response(
                            &mut stream,
                            200,
                            "application/javascript",
                            "globalThis.ran.push('kept');",
                        )
                        .await;
                    }
                    _ => write_response(&mut stream, 404, "text/plain", "not found").await,
                }
            });
        }
    });

    let mut page = test_page(false);
    page.set_navigation_timeout(Duration::from_secs(5));
    page.navigate(&format!("{origin}/")).await.unwrap();

    assert_eq!(
        page.evaluate("globalThis.ran"),
        json!(["kept", "alt-rel", "kept"])
    );
    let counts = counts.lock().unwrap();
    // #s-keep reused its prefetched /kept.js, while #s-rewrite had its src
    // changed to /kept.js (a different nid) so it fetched independently once.
    assert_eq!(counts.get("/kept.js").copied(), Some(2));
    assert_eq!(counts.get("/alt/rel.js").copied(), Some(1));
    // Unused prefetched HTTP responses should still appear in network_events
    // so network_events stays consistent with CallbackRegistry / CookieJar.
    let script_urls: Vec<&str> = page
        .network_events
        .iter()
        .filter(|event| event.resource_type == "Script")
        .map(|event| event.url.as_str())
        .collect();
    assert!(script_urls.contains(&format!("{origin}/removed.js").as_str()));
    assert!(script_urls.contains(&format!("{origin}/original.js").as_str()));
}

#[tokio::test(flavor = "current_thread")]
async fn parallel_prefetch_works_with_request_interception_and_onload_removal() {
    let _env_read = ENV_LOCK.read().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let css_arrived = Arc::new(Notify::new());
    let release_css = Arc::new(Notify::new());
    let css_arrived_srv = css_arrived.clone();
    let release_css_srv = release_css.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let css_arrived = css_arrived_srv.clone();
            let release_css = release_css_srv.clone();
            tokio::spawn(async move {
                let Some(path) = read_request_path(&mut stream).await else {
                    return;
                };
                match path.as_str() {
                    "/" => {
                        write_response(
                            &mut stream,
                            200,
                            "text/html; charset=utf-8",
                            r#"<!doctype html>
<html>
  <head>
    <link rel="stylesheet" href="/style.css"
          onload="var dropped = document.getElementById('s-drop'); if (dropped) dropped.remove();">
    <script id="s-keep" src="/intercepted.js"></script>
    <script id="s-drop" src="/dropped.js"></script>
  </head>
  <body><div id="el">ok</div></body>
</html>"#,
                        )
                        .await;
                    }
                    "/style.css" => {
                        css_arrived.notify_one();
                        let _ = tokio::time::timeout(Duration::from_secs(2), release_css.notified())
                            .await;
                        write_response(
                            &mut stream,
                            200,
                            "text/css",
                            "#el { color: rgb(99, 88, 77); }",
                        )
                        .await;
                    }
                    _ => write_response(&mut stream, 404, "text/plain", "not found").await,
                }
            });
        }
    });

    let mut page = test_page(false);
    page.set_navigation_timeout(Duration::from_secs(5));
    let mut requests = page.enable_interception();
    let target_url = format!("{origin}/");
    let keep_url = format!("{origin}/intercepted.js");
    let drop_url = format!("{origin}/dropped.js");

    let (nav_result, ()) = tokio::join!(page.navigate(&target_url), async {
        let doc_req = requests.recv().await.unwrap();
        assert_eq!(doc_req.url, target_url);
        doc_req
            .resolver
            .send(InterceptResolution::Continue {
                url: None,
                method: None,
                headers: None,
                body: None,
            })
            .ok()
            .unwrap();

        tokio::time::timeout(Duration::from_secs(2), css_arrived.notified())
            .await
            .expect("stylesheet request should reach the server");
        for _ in 0..2 {
            let script_req = tokio::time::timeout(Duration::from_secs(2), requests.recv())
                .await
                .expect("intercepted classic script must start while stylesheet is in flight")
                .unwrap();
            let body = if script_req.url == keep_url {
                "globalThis.__intercept = [document.styleSheets.length, getComputedStyle(document.getElementById('el')).color];"
            } else {
                assert_eq!(script_req.url, drop_url);
                "globalThis.__droppedRan = true;"
            };
            script_req
                .resolver
                .send(InterceptResolution::Fulfill {
                    status: 200,
                    headers: HashMap::from([(
                        "content-type".into(),
                        "application/javascript".into(),
                    )]),
                    body: body.into(),
                    body_base64: String::new(),
                })
                .ok()
                .unwrap();
        }
        release_css.notify_one();
    });

    nav_result.unwrap();
    let intercept_probe = page.evaluate("globalThis.__intercept");
    assert_eq!(intercept_probe[0], json!(1));
    #[cfg(feature = "render")]
    assert_eq!(intercept_probe[1], json!("rgb(99, 88, 77)"));
    assert_eq!(page.evaluate("typeof globalThis.__droppedRan"), json!("undefined"));

    let intercepted_script_urls: Vec<&str> = page
        .network_events
        .iter()
        .filter(|event| event.resource_type == "Script" && event.intercepted)
        .map(|event| event.url.as_str())
        .collect();
    assert_eq!(
        intercepted_script_urls,
        vec![keep_url.as_str(), drop_url.as_str()],
        "intercepted prefetched scripts must record terminal events in deterministic document order"
    );
    for event in page
        .network_events
        .iter()
        .filter(|event| event.resource_type == "Script" && event.intercepted)
    {
        assert_eq!(event.status, 200);
        assert!(page.get_response_body(&event.request_id).is_some());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn parallel_prefetch_does_not_retry_transport_failed_or_404_scripts() {
    let _env_read = ENV_LOCK.read().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let missing_hits = Arc::new(AtomicUsize::new(0));
    let broken_hits = Arc::new(AtomicUsize::new(0));
    let good_hits = Arc::new(AtomicUsize::new(0));
    let missing_srv = missing_hits.clone();
    let broken_srv = broken_hits.clone();
    let good_srv = good_hits.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let missing_hits = missing_srv.clone();
            let broken_hits = broken_srv.clone();
            let good_hits = good_srv.clone();
            tokio::spawn(async move {
                let Some(path) = read_request_path(&mut stream).await else {
                    return;
                };
                match path.as_str() {
                    "/" => {
                        write_response(
                            &mut stream,
                            200,
                            "text/html; charset=utf-8",
                            r#"<!doctype html>
<html>
  <head>
    <link rel="stylesheet" href="/style.css">
    <script src="/missing.js"></script>
    <script src="/broken.js"></script>
    <script src="/good.js"></script>
  </head>
  <body></body>
</html>"#,
                        )
                        .await;
                    }
                    "/style.css" => {
                        write_response(&mut stream, 200, "text/css", "body { color: black; }").await;
                    }
                    "/missing.js" => {
                        missing_hits.fetch_add(1, Ordering::SeqCst);
                        write_response(&mut stream, 404, "text/javascript", "globalThis.bad = true;")
                            .await;
                    }
                    "/broken.js" => {
                        broken_hits.fetch_add(1, Ordering::SeqCst);
                        // Drop socket without writing a response to trigger a transport error.
                        drop(stream);
                    }
                    "/good.js" => {
                        good_hits.fetch_add(1, Ordering::SeqCst);
                        write_response(&mut stream, 200, "application/javascript", "globalThis.good = true;")
                            .await;
                    }
                    _ => write_response(&mut stream, 404, "text/plain", "not found").await,
                }
            });
        }
    });

    let mut page = test_page(false);
    page.set_navigation_timeout(Duration::from_secs(5));
    page.navigate(&format!("{origin}/")).await.unwrap();

    assert_eq!(missing_hits.load(Ordering::SeqCst), 1);
    assert_eq!(broken_hits.load(Ordering::SeqCst), 1);
    assert_eq!(good_hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        page.evaluate("[typeof globalThis.bad, globalThis.good]"),
        json!(["undefined", true])
    );
    let missing_event = page
        .network_events
        .iter()
        .find(|event| event.url == format!("{origin}/missing.js"))
        .expect("404 script event should still be recorded");
    assert_eq!(missing_event.status, 404);
}

#[tokio::test(flavor = "current_thread")]
async fn slow_stylesheet_does_not_starve_fast_script_under_tight_script_deadline() {
    let _env_write = ENV_LOCK.write().await;
    let _guard = EnvGuard::set("OBSCURA_SCRIPT_DEADLINE_MS", "200");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let Some(path) = read_request_path(&mut stream).await else {
                    return;
                };
                match path.as_str() {
                    "/" => {
                        write_response(
                            &mut stream,
                            200,
                            "text/html; charset=utf-8",
                            r#"<!doctype html>
<html>
  <head>
    <link rel="stylesheet" href="/slow.css">
    <script src="/fast.js"></script>
  </head>
  <body></body>
</html>"#,
                        )
                        .await;
                    }
                    "/slow.css" => {
                        tokio::time::sleep(Duration::from_millis(320)).await;
                        write_response(&mut stream, 200, "text/css", "body { color: red; }").await;
                    }
                    "/fast.js" => {
                        write_response(
                            &mut stream,
                            200,
                            "application/javascript",
                            "globalThis.fastRan = document.styleSheets.length;",
                        )
                        .await;
                    }
                    _ => write_response(&mut stream, 404, "text/plain", "not found").await,
                }
            });
        }
    });

    let mut page = test_page(false);
    page.set_navigation_timeout(Duration::from_secs(5));
    page.navigate(&format!("{origin}/")).await.unwrap();

    assert_eq!(
        page.evaluate("globalThis.fastRan === 1"),
        json!(true),
        "a fast prefetched script must still execute after a stylesheet slower than OBSCURA_SCRIPT_DEADLINE_MS"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn hanging_script_prefetch_respects_single_budget_and_preserves_completed_intercepted_event() {
    let _env_write = ENV_LOCK.write().await;
    let _guard = EnvGuard::set("OBSCURA_SCRIPT_DEADLINE_MS", "220");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let hang2_hits = Arc::new(AtomicUsize::new(0));
    let hang2_srv = hang2_hits.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let hang2_hits = hang2_srv.clone();
            tokio::spawn(async move {
                let Some(path) = read_request_path(&mut stream).await else {
                    return;
                };
                match path.as_str() {
                    "/" => {
                        write_response(
                            &mut stream,
                            200,
                            "text/html; charset=utf-8",
                            r#"<!doctype html>
<html>
  <head>
    <link rel="stylesheet" href="/style.css"
          onload="var s = document.getElementById('s-rewrite'); if (s) s.setAttribute('src', '/hang2.js');">
    <script src="/fast-intercepted.js"></script>
    <script src="/hang1.js"></script>
    <script id="s-rewrite" src="/unused.js"></script>
    <script>globalThis.afterInlineRan = true;</script>
  </head>
  <body></body>
</html>"#,
                        )
                        .await;
                    }
                    "/style.css" => {
                        write_response(&mut stream, 200, "text/css", "body { margin: 0; }").await;
                    }
                    "/hang1.js" => {
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    }
                    "/hang2.js" => {
                        hang2_hits.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    }
                    _ => write_response(&mut stream, 404, "text/plain", "not found").await,
                }
            });
        }
    });

    let mut page = test_page(false);
    page.set_navigation_timeout(Duration::from_secs(5));
    let mut requests = page.enable_interception();
    let target_url = format!("{origin}/");
    let fast_url = format!("{origin}/fast-intercepted.js");

    let mut held_resolvers = Vec::new();
    let started = Instant::now();
    let (nav_result, ()) = tokio::join!(page.navigate(&target_url), async {
        // Expect exactly 4 intercepted requests: document + 3 initial classic scripts.
        // /hang2.js must never be requested because prefetch exhausts the script budget.
        // The page retains the sender even if navigation fails before all four requests.
        let deadline = tokio::time::Instant::from_std(started + Duration::from_secs(5));
        for index in 0..4 {
            let req = tokio::time::timeout_at(deadline, requests.recv())
                .await
                .unwrap_or_else(|_| panic!("received {index}/4 intercepted requests before timeout"))
                .expect("interception channel closed during navigation");
            if req.url == target_url {
                let _ = req.resolver.send(InterceptResolution::Continue {
                    url: None,
                    method: None,
                    headers: None,
                    body: None,
                });
            } else if req.url == fast_url {
                let _ = req.resolver.send(InterceptResolution::Fulfill {
                    status: 200,
                    headers: HashMap::from([(
                        "content-type".into(),
                        "application/javascript".into(),
                    )]),
                    body: "globalThis.fastIntercepted = true;".into(),
                    body_base64: String::new(),
                });
            } else if req.url.ends_with("/unused.js") {
                let _ = req.resolver.send(InterceptResolution::Fulfill {
                    status: 200,
                    headers: HashMap::from([(
                        "content-type".into(),
                        "application/javascript".into(),
                    )]),
                    body: String::new(),
                    body_base64: String::new(),
                });
            } else {
                // Keep /hang1.js unresolved until navigate() finishes so the script deadline fires.
                held_resolvers.push(req.resolver);
            }
        }
    });
    drop(held_resolvers);
    let elapsed = started.elapsed();

    nav_result.unwrap();
    // Must not spend a second OBSCURA_SCRIPT_DEADLINE_MS fetching or intercepting /hang2.js.
    assert!(
        requests.try_recv().is_err(),
        "/hang2.js must not be requested or intercepted after prefetch exhausted OBSCURA_SCRIPT_DEADLINE_MS"
    );
    assert_eq!(hang2_hits.load(Ordering::SeqCst), 0);
    assert!(
        elapsed < Duration::from_millis(900),
        "script deadline must not be doubled across prefetch + execute (elapsed: {elapsed:?})"
    );
    assert_eq!(
        page.evaluate("typeof globalThis.afterInlineRan"),
        json!("undefined"),
        "inline script must not run after prefetch exhausted OBSCURA_SCRIPT_DEADLINE_MS"
    );
    let fast_event = page
        .network_events
        .iter()
        .find(|event| event.url == fast_url)
        .expect("already-completed intercepted parser-* script must not be dropped on batch timeout");
    assert!(fast_event.intercepted);
    assert_eq!(fast_event.status, 200);
    assert!(page.get_response_body(&fast_event.request_id).is_some());
}
