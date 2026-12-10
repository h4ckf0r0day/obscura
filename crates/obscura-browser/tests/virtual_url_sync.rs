use std::sync::Arc;

use obscura_browser::{BrowserContext, Page};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn spawn_html_server(html: &'static str) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf).await;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    html.len(),
                    html
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    (format!("http://127.0.0.1:{}", addr.port()), handle)
}

fn test_context(name: &str) -> Arc<BrowserContext> {
    Arc::new(BrowserContext::with_storage_and_network(
        name.to_owned(),
        None,
        false,
        None,
        None,
        true,
    ))
}

fn test_page(name: &str) -> Page {
    Page::new(format!("{name}-page"), test_context(name))
}

#[tokio::test(flavor = "current_thread")]
async fn sync_virtual_url_keeps_runtime_url_and_initial_history_entry_in_sync() {
    let (origin, server) = spawn_html_server(
        "<!doctype html><html><head><title>spa</title></head><body>ok</body></html>",
    )
    .await;
    let start_url = format!("{origin}/start");
    let pushed_url = format!("{origin}/app/rules?tab=list");
    let replaced_url = format!("{origin}/app/rules?tab=detail#top");
    let frag_url = format!("{origin}/start#frag");

    let mut page = test_page("virtual-url-sync");
    page.navigate(&start_url).await.unwrap();
    assert_eq!(page.url_string(), start_url);
    assert_eq!(page.js.as_ref().unwrap().document_url(), start_url);

    page.evaluate("history.pushState({ step: 1 }, '', '/app/rules?tab=list')");
    assert!(page.sync_virtual_url());
    assert_eq!(page.url_string(), pushed_url);
    assert_eq!(page.js.as_ref().unwrap().document_url(), pushed_url);

    page.evaluate("history.replaceState({ step: 2 }, '', '/app/rules?tab=detail#top')");
    assert!(page.sync_virtual_url());
    assert_eq!(page.url_string(), replaced_url);
    assert_eq!(page.js.as_ref().unwrap().document_url(), replaced_url);

    // Going back to entry 0 must still resolve to the original pre-pushState URL.
    page.evaluate("history.back()");
    assert!(page.sync_virtual_url());
    assert_eq!(page.url_string(), start_url);
    assert_eq!(page.js.as_ref().unwrap().document_url(), start_url);
    assert_eq!(page.evaluate("location.href"), serde_json::json!(start_url));

    // Host-initiated same-document history traversal must work in both directions.
    assert!(page.traverse_same_document_history(1));
    assert_eq!(page.url_string(), replaced_url);
    assert_eq!(page.js.as_ref().unwrap().document_url(), replaced_url);
    assert!(page.traverse_same_document_history(0));
    assert_eq!(page.url_string(), start_url);
    assert_eq!(page.js.as_ref().unwrap().document_url(), start_url);

    // Same-document fragment navigation via location.hash must sync and go back cleanly.
    page.evaluate("location.hash = '#frag'");
    assert!(page.sync_virtual_url());
    assert_eq!(page.url_string(), frag_url);
    assert_eq!(page.js.as_ref().unwrap().document_url(), frag_url);
    page.evaluate("history.back()");
    assert!(page.sync_virtual_url());
    assert_eq!(page.url_string(), start_url);
    assert_eq!(page.js.as_ref().unwrap().document_url(), start_url);

    // Cross-origin, cross-scheme (blob:), and userinfo rewrites must be rejected.
    for spoof in [
        "https://evil.example/spoof".to_string(),
        format!("blob:{origin}/00000000-0000-0000-0000-000000000000"),
        format!("http://user@{}/start", origin.trim_start_matches("http://")),
    ] {
        page.evaluate(&format!(
            "globalThis.__virtualUrl = {}",
            serde_json::to_string(&spoof).unwrap()
        ));
        assert!(
            !page.sync_virtual_url(),
            "spoofed virtual URL should be rejected: {spoof}"
        );
        assert_eq!(page.url_string(), start_url);
        assert_eq!(page.js.as_ref().unwrap().document_url(), start_url);
    }

    server.abort();
}

#[tokio::test(flavor = "current_thread")]
async fn opaque_origin_cannot_escalate_to_tuple_origin_cookies_or_storage() {
    let (origin, server) = spawn_html_server(
        "<!doctype html><html><head><title>victim</title></head><body>secret</body></html>",
    )
    .await;
    let victim_url = format!("{origin}/victim");
    let ctx = test_context("opaque-origin-isolation");

    let mut victim = Page::new("victim-page".to_owned(), Arc::clone(&ctx));
    victim.navigate(&victim_url).await.unwrap();
    victim.evaluate("document.cookie = 'secret=topsecret; path=/'; localStorage.setItem('token', 'abc123');");

    for (label, start) in [
        ("data", "data:text/html,<title>attacker</title>"),
        ("about:blank", "about:blank"),
    ] {
        let mut attacker = Page::new(format!("attacker-{label}"), Arc::clone(&ctx));
        attacker.navigate(start).await.unwrap();
        let expected_url = attacker.url_string();

        // history.pushState from an opaque origin to a tuple origin must throw SecurityError.
        let err = attacker.evaluate(&format!(
            "(() => {{ try {{ history.pushState({{}}, '', {}); return 'allowed'; }} catch (e) {{ return e.name; }} }})()",
            serde_json::to_string(&victim_url).unwrap()
        ));
        assert_eq!(
            err,
            serde_json::json!("SecurityError"),
            "{label} document must throw SecurityError on pushState to {victim_url}"
        );
        assert!(!attacker.sync_virtual_url());

        // Direct __virtualUrl tampering must also be rejected and never leak cookies/storage.
        attacker.evaluate(&format!(
            "globalThis.__virtualUrl = {}",
            serde_json::to_string(&victim_url).unwrap()
        ));
        assert!(
            !attacker.sync_virtual_url(),
            "{label} document must not adopt tuple-origin __virtualUrl"
        );
        assert_eq!(attacker.url_string(), expected_url);
        assert_eq!(attacker.js.as_ref().unwrap().document_url(), expected_url);

        let leaked = attacker.evaluate(
            "(() => { let ls = null; try { ls = localStorage.getItem('token'); } catch (e) { ls = e.name; } return { cookie: document.cookie, ls }; })()",
        );
        assert!(
            !leaked["cookie"].as_str().unwrap_or("").contains("topsecret"),
            "{label} document leaked victim cookie: {leaked}"
        );
        assert_ne!(
            leaked["ls"],
            serde_json::json!("abc123"),
            "{label} document leaked victim localStorage: {leaked}"
        );
    }

    server.abort();
}

#[tokio::test(flavor = "current_thread")]
async fn opaque_history_rejects_empty_query_but_accepts_fragment() {
    for start in ["about:blank", "data:text/html,<title>test</title>"] {
        let mut page = test_page("opaque-history-query");
        page.navigate(start).await.unwrap();

        for method in ["pushState", "replaceState"] {
            let result = page.evaluate(&format!(
                "(() => {{ try {{ history.{method}({{}}, '', location.href + '?'); return 'allowed'; }} catch (e) {{ return e.name; }} }})()",
            ));
            assert_eq!(result, serde_json::json!("SecurityError"), "{start}");
            assert!(!page.sync_virtual_url());
            assert_eq!(page.evaluate("location.href"), serde_json::json!(start));
        }

        page.evaluate("history.pushState({}, '', location.href + '#ok')");
        assert!(page.sync_virtual_url(), "{start}");
        assert_eq!(page.url_string(), format!("{start}#ok"));
    }
}

#[cfg(feature = "render")]
#[tokio::test(flavor = "current_thread")]
async fn screenshot_uses_prepared_render_after_push_state_and_invalid_base_href() {
    let html = r#"<!doctype html><html><head><style>
        html, body { margin: 0; padding: 0; background: #fff; }
        canvas { display: block; }
    </style></head><body>
        <canvas id="c" width="80" height="40"></canvas>
        <script>
            const ctx = document.getElementById('c').getContext('2d');
            ctx.fillStyle = '#ff0000';
            ctx.fillRect(0, 0, 80, 40);
        </script>
    </body></html>"#;
    let (origin, server) = spawn_html_server(html).await;
    let mut page = test_page("virtual-url-screenshot");
    page.set_viewport((200.0, 120.0));
    page.navigate(&format!("{origin}/index")).await.unwrap();

    page.evaluate("history.pushState({}, '', '/spa/route?view=1')");
    assert!(page.sync_virtual_url());

    // Canvas surfaces are only painted on the prepared-render path; falling back
    // to the unprepared path drops the red canvas pixels to white.
    let png = page
        .screenshot_with_animation_sample((200.0, 120.0), page.live_animation_sample())
        .expect("screenshot png after pushState");
    let img = image::load_from_memory(&png).unwrap().to_rgba8();
    let px = img.get_pixel(40, 20);
    assert!(
        px[0] > 240 && px[1] < 20 && px[2] < 20,
        "expected prepared-render canvas pixel after pushState, got {:?}",
        px
    );

    // javascript: and data: <base href> values must also keep Page::resolve_base_url
    // aligned with the runtime's frozen base URL fallback.
    for href in ["javascript:void(0)", "data:text/html,ignored"] {
        page.evaluate(&format!(
            "(() => {{ document.querySelectorAll('base').forEach(b => b.remove()); const b = document.createElement('base'); b.setAttribute('href', {}); document.head.appendChild(b); }})()",
            serde_json::to_string(href).unwrap()
        ));
        let png_base = page
            .screenshot_with_animation_sample((200.0, 120.0), page.live_animation_sample())
            .expect("screenshot png with fallback base href");
        let img_base = image::load_from_memory(&png_base).unwrap().to_rgba8();
        let px_base = img_base.get_pixel(40, 20);
        assert!(
            px_base[0] > 240 && px_base[1] < 20 && px_base[2] < 20,
            "expected prepared-render canvas pixel with base href {href}, got {:?}",
            px_base
        );
    }

    server.abort();
}
