//! XMLHttpRequest must decode `responseText` with the response's declared
//! charset, not always UTF-8.
//!
//! `fetch()` and `Response.text()` already route through the bootstrap's
//! `_decodeBodyWithCharset`, which honours `Content-Type: charset=...`. XHR was
//! the odd one out: it read the body with `new TextDecoder()`, whose default is
//! UTF-8, so a `charset=gbk` payload decoded to U+FFFD for every non-ASCII
//! character. Pagination/ranking endpoints on legacy-charset sites serve their
//! fragments that way, so scrapers silently received mojibake while the same
//! resource was correct through `fetch()`.
//!
//! The fixture is GBK bytes served with `charset=gbk`; the assertion is on the
//! decoded characters rather than only on the absence of U+FFFD, so a decoder
//! that silently falls back to UTF-8 cannot pass by returning fewer characters.

use std::io::{Read, Write};

use obscura::Browser;

/// GBK for 序号 (index) and 板块 (sector); both are 2-byte sequences whose
/// bytes are >= 0x80, so a UTF-8 decode necessarily yields U+FFFD.
const GBK_SEQ_NUMBER: [u8; 4] = [0xD0, 0xF2, 0xBA, 0xC5];
const GBK_SECTOR: [u8; 4] = [0xB0, 0xE5, 0xBF, 0xE9];

/// Serve `/gbk.html` as a GBK-encoded table fragment and anything else as the
/// page that runs the probe.
fn spawn_server() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for incoming in listener.incoming() {
            let Ok(mut stream) = incoming else { continue };
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]);
                let target = request.split_whitespace().nth(1).unwrap_or("").to_string();

                let (content_type, body): (&str, Vec<u8>) = if target.starts_with("/json") {
                    ("application/json; charset=gbk", "{\"name\":\"東京\"}".as_bytes().to_vec())
                } else if target.starts_with("/gbk.html") {
                    let mut body = b"<table><tbody><tr><td>".to_vec();
                    body.extend_from_slice(&GBK_SEQ_NUMBER);
                    body.extend_from_slice(b"</td><td>");
                    body.extend_from_slice(&GBK_SECTOR);
                    body.extend_from_slice(b"</td></tr></tbody></table>");
                    ("text/html; charset=gbk", body)
                } else {
                    (
                        "text/html; charset=utf-8",
                        b"<!doctype html><html><head><title>fixture</title></head><body></body></html>"
                            .to_vec(),
                    )
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    content_type,
                    body.len(),
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.shutdown(std::net::Shutdown::Both);
            });
        }
    });
    format!("http://{}", addr)
}

#[tokio::test(flavor = "current_thread")]
async fn xhr_json_ignores_the_declared_charset() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = spawn_server();
    let browser = Browser::new().unwrap();
    let mut page = browser.new_page().await.unwrap();
    page.goto(&format!("{base}/page")).await.unwrap();
    page.evaluate(
        "(function(){ var x = new XMLHttpRequest(); x.open('GET', '/json'); \
         x.responseType = 'json'; x.onload = function(){ globalThis.jsonValue = x.response?.name; }; \
         x.send(); })()",
    );
    for _ in 0..20 {
        page.settle(250).await;
        if page.evaluate("globalThis.jsonValue") != serde_json::Value::Null {
            break;
        }
    }
    assert_eq!(page.evaluate("globalThis.jsonValue"), serde_json::json!("東京"));
}

#[tokio::test(flavor = "current_thread")]
async fn xhr_response_text_honours_the_response_charset() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = spawn_server();

    let browser = Browser::new().unwrap();
    let mut page = browser.new_page().await.unwrap();
    page.goto(&format!("{base}/page")).await.unwrap();

    page.evaluate(
        r#"(function () {
            var out = document.createElement('pre');
            out.id = 'probe-results';
            document.body.appendChild(out);
            function done(v) {
                out.textContent = JSON.stringify(v);
                document.body.setAttribute('data-done', '1');
            }
            var x = new XMLHttpRequest();
            x.open('GET', 'gbk.html', true);
            x.onload = function () {
                var t = x.responseText;
                done({
                    status: x.status,
                    text: t,
                    replacementCount: (t.match(/\ufffd/g) || []).length,
                    hasSeqNumber: t.indexOf('序号') >= 0,
                    hasSector: t.indexOf('板块') >= 0
                });
            };
            x.onerror = function () { done({ error: 'xhr failed' }); };
            x.send();
        })()"#,
    );

    for _ in 0..40 {
        page.settle(250).await;
        if page.evaluate("document.body.getAttribute('data-done')") == serde_json::json!("1") {
            break;
        }
    }
    assert_eq!(
        page.evaluate("document.body.getAttribute('data-done')"),
        serde_json::json!("1"),
        "the XHR never completed"
    );

    let raw = page.evaluate("document.getElementById('probe-results').textContent");
    let result: serde_json::Value =
        serde_json::from_str(raw.as_str().unwrap_or("")).unwrap_or(serde_json::Value::Null);

    assert!(result["error"].is_null(), "probe reported {:?}", result["error"]);
    assert_eq!(result["status"].as_u64(), Some(200), "unexpected status");

    // The decoded characters must be present, not merely "fewer U+FFFD".
    assert_eq!(
        result["hasSeqNumber"],
        serde_json::json!(true),
        "responseText lost 序号 — decoded with the wrong charset: {:?}",
        result["text"]
    );
    assert_eq!(
        result["hasSector"],
        serde_json::json!(true),
        "responseText lost 板块 — decoded with the wrong charset: {:?}",
        result["text"]
    );
    assert_eq!(
        result["replacementCount"].as_u64(),
        Some(0),
        "responseText contains U+FFFD, so a UTF-8 decoder was used for a GBK body: {:?}",
        result["text"]
    );
}
