use std::io::{Read, Write};

use obscura::Browser;

fn serve() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = [0u8; 1024];
            let size = stream.read(&mut request).unwrap_or(0);
            let body = if request[..size].starts_with(b"GET /child ") {
                "<!doctype html><input id=u>"
            } else {
                "<!doctype html><iframe id=f src=/child></iframe>"
            };
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            let _ = stream.write_all(response.as_bytes());
        }
    });
    format!("http://{address}")
}

#[tokio::test(flavor = "current_thread")]
async fn focused_iframe_input_is_active_in_its_document() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let browser = Browser::new().unwrap();
    let mut page = browser.new_page().await.unwrap();
    page.goto(&serve()).await.unwrap();
    let expression = r#"(function() {
        const frame = document.getElementById('f');
        const input = frame.contentDocument?.getElementById('u');
        if (!input) return { ready: false };
        input.focus();
        const focused = {
            ready: true,
            active: input.ownerDocument.activeElement.tagName,
            matchesFocus: input.matches(':focus'),
            queryFindsFocus: input.ownerDocument.querySelector(':focus') === input,
        };
        input.remove();
        input.ownerDocument.body.appendChild(input);
        focused.reinsertedStillFocused = input.matches(':focus');
        return focused;
    })()"#;
    let mut result = serde_json::Value::Null;
    for _ in 0..20 {
        page.settle(50).await;
        result = page.evaluate(expression);
        if result["ready"] == true { break; }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(result, serde_json::json!({
        "ready": true,
        "active": "INPUT",
        "matchesFocus": true,
        "queryFindsFocus": true,
        "reinsertedStillFocused": false,
    }));
}
