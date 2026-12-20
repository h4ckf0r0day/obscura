//! Regression: a protocol-relative dynamic script source must resolve against
//! the document base URL (issue #40, defect 4).
//!
//! A frame realm reports `location.href === "about:blank"`, and an opaque base
//! cannot resolve `//host/path`, so the source used to fall back to the literal
//! value and never reached the network. `document.baseURI` carries the base the
//! frame inherited from its creator, which is what a browser resolves against.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use obscura_dom::parse_html;
use obscura_js::ops::{InterceptResolution, InterceptedRequest};
use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn setup() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(parse_html("<html><head></head><body></body></html>"));
    rt.set_url("https://example.test/page");
    rt.set_title("Test Page");
    rt.run_page_init();
    rt.set_console_messages_enabled(true);
    rt
}

#[tokio::test(flavor = "current_thread")]
async fn protocol_relative_script_src_resolves_against_the_document_base() {
    let mut rt = setup();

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
                body: "globalThis.__probeRan = true;".to_string(),
                body_base64: String::new(),
            });
        }
    });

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
            const script = win.document.createElement('script');
            script.setAttribute('src', '//cdn.example.test/probe.js');
            win.document.head.appendChild(script);
        })()"#,
    )
    .unwrap();
    rt.run_event_loop_bounded(2_000).await.unwrap();
    responder.abort();

    let messages = rt.take_pending_console_messages();
    assert!(
        !messages
            .iter()
            .any(|message| message.contains("Dynamic script URL resolve failed")),
        "the protocol-relative source still failed to resolve: {messages:?}",
    );

    let urls = requested.lock().unwrap().clone();
    assert!(
        urls.iter()
            .any(|url| url == "https://cdn.example.test/probe.js"),
        "no request for the resolved URL: {urls:?}",
    );
}
