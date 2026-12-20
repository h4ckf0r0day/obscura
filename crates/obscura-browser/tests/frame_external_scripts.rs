//! Focused regression tests for a frame document's external scripts (issue #40,
//! defect 7).
//!
//! `https://www.fnac.com/` answers 403 with a 767-byte DataDome stub whose
//! inline script appends an iframe. That iframe's document carries
//! `<script defer src="https://ct.captcha-delivery.com/....js">` next to
//! `document.addEventListener("DOMContentLoaded", function() { captcha =
//! sliderCaptcha({ ... }) })`. Obscura built the frame's realm, ran its inline
//! scripts and dispatched its `DOMContentLoaded`, but never fetched the frame's
//! external script, so the handler threw `ReferenceError: sliderCaptcha is not
//! defined`. The same URL loaded as a top-level document did fetch and run it.
//!
//! The fixture servers live in this file on purpose: shared test support is
//! owned by other agents working on the same defect set.

use std::sync::{Arc, Mutex};

use obscura_browser::{BrowserContext, Page};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The frame document the tests load: an inline script that registers a
/// `DOMContentLoaded` handler, and a deferred external script that defines the
/// global the handler calls. The handler records the order and writes a marker
/// into the frame document, so a frame that dispatches `DOMContentLoaded`
/// before its external script ran is visible in the frame's own DOM.
const FRAME_HTML: &str = r#"<!doctype html>
<html>
<head><script defer src="/deferred.js"></script></head>
<body>
<script>
globalThis.__order = ['inline'];
document.addEventListener('DOMContentLoaded', function () {
  globalThis.__order.push('dcl');
  var marker = document.createElement('div');
  marker.id = 'marker';
  marker.textContent = typeof sliderCaptcha === 'function'
    ? sliderCaptcha()
    : 'sliderCaptcha missing';
  document.body.appendChild(marker);
});
</script>
</body>
</html>"#;

/// The same shape with an external script whose fetch fails at the transport
/// level. A frame must still dispatch `DOMContentLoaded`.
const FAILING_FRAME_HTML: &str = r#"<!doctype html>
<html>
<body>
<script src="/broken.js"></script>
<script>
globalThis.__order = ['inline'];
document.addEventListener('DOMContentLoaded', function () {
  globalThis.__order.push('dcl');
  var marker = document.createElement('div');
  marker.id = 'marker';
  marker.textContent = 'dcl-dispatched';
  document.body.appendChild(marker);
});
</script>
</body>
</html>"#;

const DEFERRED_JS: &str = r#"
globalThis.sliderCaptcha = function sliderCaptcha() { return 'captcha-ready'; };
globalThis.__order.push('deferred');
"#;

fn page() -> Page {
    Page::new(
        "frame-external-scripts".into(),
        Arc::new(BrowserContext::with_storage_and_network(
            "frame-external-scripts".into(),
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

/// The page that owns the frame, with the frame element created three ways.
fn parent_html(path: &str, frame_origin: &str) -> String {
    match path {
        // Parser-created frame, same origin.
        "/" => {
            "<!doctype html><title>parent</title><body><iframe src=\"/frame.html\"></iframe></body>"
                .to_string()
        }
        // Frame appended by an inline script, same origin: the DataDome shape.
        "/dynamic" => "<!doctype html><title>parent</title><body><script>\
             var frame = document.createElement('iframe');\
             frame.src = '/frame.html';\
             document.body.appendChild(frame);\
             </script></body>"
            .to_string(),
        // Frame appended by an inline script, cross origin.
        "/cross" => format!(
            "<!doctype html><title>parent</title><body><script>\
             var frame = document.createElement('iframe');\
             frame.src = '{frame_origin}/frame.html';\
             document.body.appendChild(frame);\
             </script></body>"
        ),
        // Frame appended by an inline script whose document has a broken script.
        "/failing" => "<!doctype html><title>parent</title><body><script>\
             var frame = document.createElement('iframe');\
             frame.src = '/failing-frame.html';\
             document.body.appendChild(frame);\
             </script></body>"
            .to_string(),
        _ => "<!doctype html><title>404</title>".to_string(),
    }
}

struct Fixture {
    parent_origin: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    /// Binds two loopback origins so a frame can be same-origin or cross-origin
    /// with its parent, and records every requested path per server.
    async fn start() -> Self {
        let parent_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let frame_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let parent_origin = format!("http://{}", parent_listener.local_addr().unwrap());
        let frame_origin = format!("http://{}", frame_listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));

        for (tag, listener) in [("parent", parent_listener), ("frame", frame_listener)] {
            let requests = requests.clone();
            let frame_origin = frame_origin.clone();
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let requests = requests.clone();
                    let frame_origin = frame_origin.clone();
                    tokio::spawn(async move {
                        let Some(path) = read_path(&mut stream).await else {
                            return;
                        };
                        requests.lock().unwrap().push(format!("{tag} {path}"));
                        match path.as_str() {
                            "/" | "/dynamic" | "/cross" | "/failing" => {
                                let body = parent_html(&path, &frame_origin);
                                respond(&mut stream, "text/html", &body).await;
                            }
                            "/frame.html" => respond(&mut stream, "text/html", FRAME_HTML).await,
                            "/failing-frame.html" => {
                                respond(&mut stream, "text/html", FAILING_FRAME_HTML).await
                            }
                            "/deferred.js" => {
                                respond(&mut stream, "application/javascript", DEFERRED_JS).await
                            }
                            // Transport failure: close without answering.
                            "/broken.js" => drop(stream),
                            _ => {
                                respond(
                                    &mut stream,
                                    "text/html",
                                    "<!doctype html><title>404</title>",
                                )
                                .await
                            }
                        }
                    });
                }
            });
        }

        Self {
            parent_origin,
            requests,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.parent_origin)
    }

    fn requested(&self, entry: &str) -> bool {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .any(|request| request == entry)
    }
}

/// Loads `path`, settles, and returns the frame's own order log and marker.
async fn load_and_read_frame(path: &str) -> (serde_json::Value, serde_json::Value) {
    let fixture = Fixture::start().await;
    let mut page = page();
    page.navigate(&fixture.url(path)).await.unwrap();
    page.settle(500).await;

    assert_eq!(
        page.frames.len(),
        1,
        "the document must own exactly one frame realm, requests: {:?}",
        fixture.requests.lock().unwrap()
    );
    let order = page
        .evaluate_in_frame(0, "globalThis.__order")
        .expect("frame order log");
    let marker = page
        .evaluate_in_frame(
            0,
            "(function () { var m = document.getElementById('marker'); \
             return m ? m.textContent : null; })()",
        )
        .expect("frame marker");
    let parent_leak = page.evaluate("typeof sliderCaptcha");
    assert_eq!(
        parent_leak,
        json!("undefined"),
        "a frame script must not leak into the parent realm"
    );
    drop(fixture);
    (order, marker)
}

#[tokio::test(flavor = "current_thread")]
async fn parser_created_frame_runs_its_deferred_script_before_dom_content_loaded() {
    let (order, marker) = load_and_read_frame("/").await;
    assert_eq!(order, json!(["inline", "deferred", "dcl"]));
    assert_eq!(marker, json!("captcha-ready"));
}

#[tokio::test(flavor = "current_thread")]
async fn script_appended_frame_runs_its_deferred_script_before_dom_content_loaded() {
    let (order, marker) = load_and_read_frame("/dynamic").await;
    assert_eq!(order, json!(["inline", "deferred", "dcl"]));
    assert_eq!(marker, json!("captcha-ready"));
}

#[tokio::test(flavor = "current_thread")]
async fn cross_origin_frame_runs_its_deferred_script_before_dom_content_loaded() {
    let (order, marker) = load_and_read_frame("/cross").await;
    assert_eq!(order, json!(["inline", "deferred", "dcl"]));
    assert_eq!(marker, json!("captcha-ready"));
}

#[tokio::test(flavor = "current_thread")]
async fn frame_external_script_is_fetched_from_the_frame_origin() {
    let fixture = Fixture::start().await;
    let mut page = page();
    page.navigate(&fixture.url("/cross")).await.unwrap();
    page.settle(500).await;

    assert!(
        fixture.requested("frame /deferred.js"),
        "the frame's external script must be fetched from the frame's own origin, requests: {:?}",
        fixture.requests.lock().unwrap()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn frame_dispatches_dom_content_loaded_when_an_external_script_fails_to_load() {
    let fixture = Fixture::start().await;
    let mut page = page();
    page.navigate(&fixture.url("/failing")).await.unwrap();
    page.settle(500).await;

    assert_eq!(
        page.frames.len(),
        1,
        "the document must own exactly one frame realm, requests: {:?}",
        fixture.requests.lock().unwrap()
    );
    let order = page
        .evaluate_in_frame(0, "globalThis.__order")
        .expect("frame order log");
    let marker = page
        .evaluate_in_frame(
            0,
            "(function () { var m = document.getElementById('marker'); \
             return m ? m.textContent : null; })()",
        )
        .expect("frame marker");
    assert_eq!(
        order,
        json!(["inline", "dcl"]),
        "a failed external script must not stop the frame's inline scripts or its DOMContentLoaded"
    );
    assert_eq!(marker, json!("dcl-dispatched"));
}
