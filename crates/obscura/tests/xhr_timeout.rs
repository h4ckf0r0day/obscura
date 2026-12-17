use std::io::{Read, Write};
use std::time::{Duration, Instant};

use obscura::Browser;

fn serve_slow_and_fast() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            std::thread::spawn(move || {
                let mut request = [0u8; 2048];
                let size = stream.read(&mut request).unwrap_or(0);
                let head = String::from_utf8_lossy(&request[..size]);
                if head.starts_with("GET /slow ") {
                    std::thread::sleep(Duration::from_secs(3));
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nlate",
                    );
                } else {
                    let body = "<!doctype html><body></body>";
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body,
                    );
                    let _ = stream.write_all(response.as_bytes());
                }
            });
        }
    });
    format!("http://{address}")
}

#[tokio::test(flavor = "current_thread")]
async fn xhr_timeout_fires_ontimeout_and_loadend_in_browser() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = serve_slow_and_fast();
    let browser = Browser::new().unwrap();
    let mut page = browser.new_page().await.unwrap();
    page.goto(&base).await.unwrap();

    let started = Instant::now();
    page.evaluate(r#"(function () {
        window.__events = [];
        window.__status = null;
        const xhr = new XMLHttpRequest();
        xhr.onreadystatechange = () => __events.push('state:' + xhr.readyState);
        xhr.ontimeout = () => {
            __events.push('timeout');
            __status = { readyState: xhr.readyState, status: xhr.status };
        };
        xhr.onload = () => __events.push('load');
        xhr.onerror = () => __events.push('error');
        xhr.onloadend = () => __events.push('loadend');
        xhr.open('GET', '/slow', true);
        xhr.timeout = 120;
        xhr.send();
    })()"#);

    for _ in 0..20 {
        page.settle(100).await;
        if page.evaluate("__events.includes('loadend')") == serde_json::json!(true) {
            break;
        }
    }

    assert_eq!(
        page.evaluate("__events.includes('loadend')"),
        serde_json::json!(true),
        "xhr timeout should reach loadend before the 3s slow server response"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "xhr timeout should settle well before the 3s slow server response"
    );
    assert_eq!(
        page.evaluate("__events"),
        serde_json::json!(["state:1", "state:4", "timeout", "loadend"])
    );
    assert_eq!(
        page.evaluate("__status"),
        serde_json::json!({ "readyState": 4, "status": 0 })
    );
}
