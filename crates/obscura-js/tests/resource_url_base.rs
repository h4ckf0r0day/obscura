//! Regression: `<link href>` and the other resource paths must resolve against
//! the document base URL (issue #40, `_resolveResourceUrl`).
//!
//! The helper built its base from `location.href`, so a protocol-relative
//! resource inside an `about:blank` frame could not resolve and the literal
//! value went to the network. `document.baseURI` carries the base the frame
//! inherited from its creator and already folds in `<base href>`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use obscura_dom::parse_html;
use obscura_js::ops::{InterceptResolution, InterceptedRequest};
use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn setup(html: &str, url: &str) -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(parse_html(html));
    rt.set_url(url);
    rt.set_title("Test Page");
    rt.run_page_init();
    rt
}

fn intercept(rt: &mut ObscuraJsRuntime) -> (Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<InterceptedRequest>();
    rt.set_intercept_tx(tx);
    rt.set_intercept_enabled(true);
    let requested: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&requested);
    let responder = tokio::spawn(async move {
        while let Some(request) = rx.recv().await {
            sink.lock().unwrap().push(request.url.clone());
            let _ = request.resolver.send(InterceptResolution::Fulfill {
                status: 200,
                headers: HashMap::new(),
                body: "body { color: red; }".to_string(),
                body_base64: String::new(),
            });
        }
    });
    (requested, responder)
}

#[tokio::test(flavor = "current_thread")]
async fn protocol_relative_link_href_resolves_against_the_frame_base() {
    let mut rt = setup(
        "<html><head></head><body></body></html>",
        "https://example.test/page",
    );
    let (requested, responder) = intercept(&mut rt);

    let realm = rt
        .evaluate(
            r#"(() => {
                const frame = document.createElement('iframe');
                document.body.appendChild(frame);
                const win = frame.contentWindow;
                return { href: win.location.href, baseURI: win.document.baseURI };
            })()"#,
        )
        .unwrap();
    assert_eq!(
        realm,
        json!({ "href": "about:blank", "baseURI": "https://example.test/page" }),
        "the frame realm must inherit the creator base URL",
    );

    rt.evaluate(
        r#"(() => {
            const win = document.querySelector('iframe').contentWindow;
            const link = win.document.createElement('link');
            link.setAttribute('rel', 'stylesheet');
            link.setAttribute('href', '//cdn.example.test/style.css');
            win.document.head.appendChild(link);
        })()"#,
    )
    .unwrap();
    rt.run_event_loop_bounded(2_000).await.unwrap();
    responder.abort();

    let urls = requested.lock().unwrap().clone();
    assert!(
        urls.iter()
            .any(|url| url == "https://cdn.example.test/style.css"),
        "no request for the resolved URL: {urls:?}",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn base_href_still_wins_over_the_document_url() {
    let mut rt = setup(
        r#"<html><head><base href="/app/"></head><body></body></html>"#,
        "https://example.test/page",
    );
    let (requested, responder) = intercept(&mut rt);

    rt.evaluate(
        r#"(() => {
            const link = document.createElement('link');
            link.setAttribute('rel', 'stylesheet');
            link.setAttribute('href', 'styles/site.css');
            document.head.appendChild(link);
        })()"#,
    )
    .unwrap();
    rt.run_event_loop_bounded(2_000).await.unwrap();
    responder.abort();

    let urls = requested.lock().unwrap().clone();
    assert!(
        urls.iter()
            .any(|url| url == "https://example.test/app/styles/site.css"),
        "<base href> must still win: {urls:?}",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn relative_href_still_resolves_against_the_document_url() {
    let mut rt = setup(
        "<html><head></head><body></body></html>",
        "https://example.test/deep/page",
    );
    let (requested, responder) = intercept(&mut rt);

    rt.evaluate(
        r#"(() => {
            const link = document.createElement('link');
            link.setAttribute('rel', 'stylesheet');
            link.setAttribute('href', 'styles/site.css');
            document.head.appendChild(link);
        })()"#,
    )
    .unwrap();
    rt.run_event_loop_bounded(2_000).await.unwrap();
    responder.abort();

    let urls = requested.lock().unwrap().clone();
    assert!(
        urls.iter()
            .any(|url| url == "https://example.test/deep/styles/site.css"),
        "a relative path must keep resolving as before: {urls:?}",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_href_still_takes_the_error_path() {
    let mut rt = setup(
        "<html><head></head><body></body></html>",
        "https://example.test/page",
    );
    let (requested, responder) = intercept(&mut rt);

    rt.evaluate(
        r#"(() => {
            globalThis.__linkEvents = [];
            const link = document.createElement('link');
            link.setAttribute('rel', 'stylesheet');
            link.setAttribute('href', '//[bad');
            link.addEventListener('load', () => globalThis.__linkEvents.push('load'));
            link.addEventListener('error', () => globalThis.__linkEvents.push('error'));
            document.head.appendChild(link);
        })()"#,
    )
    .unwrap();
    rt.run_event_loop_bounded(2_000).await.unwrap();
    responder.abort();

    let urls = requested.lock().unwrap().clone();
    assert!(
        urls.is_empty(),
        "an href that stays invalid must not reach the network: {urls:?}",
    );
    let events = rt.evaluate("globalThis.__linkEvents").unwrap();
    assert_eq!(events, json!(["error"]));
}
