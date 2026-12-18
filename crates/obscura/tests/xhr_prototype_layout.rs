use std::io::{Read, Write};

use obscura::Browser;

fn serve_page() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            std::thread::spawn(move || {
                let mut request = [0u8; 2048];
                let size = stream.read(&mut request).unwrap_or(0);
                let path = String::from_utf8_lossy(&request[..size]);
                let body = if path.starts_with("GET /probe ") { "probe" } else { "<!doctype html><body></body>" };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html\r\nX-Probe: yes\r\nConnection: close\r\n\r\n{}",
                    body.len(), body,
                );
                let _ = stream.write_all(response.as_bytes());
            });
        }
    });
    format!("http://{address}")
}

#[tokio::test(flavor = "current_thread")]
async fn xhr_attributes_are_prototype_accessors() {
    let browser = Browser::new().unwrap();
    let mut page = browser.new_page().await.unwrap();
    page.goto("about:blank").await.unwrap();

    let result = page.evaluate(r#"(function () {
        const xhr = new XMLHttpRequest();
        const xhrProto = XMLHttpRequest.prototype;
        const eventProto = XMLHttpRequestEventTarget.prototype;
        const readonly = ['readyState', 'status', 'statusText', 'responseText',
                          'responseXML', 'responseURL', 'response', 'upload'];
        const writable = ['responseType', 'timeout', 'withCredentials', 'onreadystatechange'];
        const handlers = ['onloadstart', 'onprogress', 'onabort', 'onerror',
                          'onload', 'ontimeout', 'onloadend'];
        const hasAccessors = (proto, names, setter) => names.every(name => {
            const desc = Object.getOwnPropertyDescriptor(proto, name);
            return desc && typeof desc.get === 'function' &&
                   (typeof desc.set === 'function') === setter;
        });
        return {
            own: Object.getOwnPropertyNames(xhr),
            readonly: hasAccessors(xhrProto, readonly, false),
            writable: hasAccessors(xhrProto, writable, true),
            handlers: hasAccessors(eventProto, handlers, true),
            uploadSameObject: xhr.upload === xhr.upload,
        };
    })()"#);

    assert_eq!(result["own"], serde_json::json!([]));
    assert_eq!(result["readonly"], true);
    assert_eq!(result["writable"], true);
    assert_eq!(result["handlers"], true);
    assert_eq!(result["uploadSameObject"], true);
}

#[tokio::test(flavor = "current_thread")]
async fn author_accessors_cannot_interrupt_xhr_state_transitions() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = serve_page();
    let browser = Browser::new().unwrap();
    let mut page = browser.new_page().await.unwrap();
    page.goto(&base).await.unwrap();

    page.evaluate(r#"(function () {
        window.__xhrProbe = { load: 0, error: null };
        for (const name of ['readyState', 'status', 'statusText', 'responseText',
                            'responseXML', 'responseURL', 'response', 'responseType',
                            'onreadystatechange']) {
            Object.defineProperty(XMLHttpRequest.prototype, name, {
                configurable: true, get() { throw new Error('author getter read: ' + name); },
            });
        }
        for (const name of ['onloadstart', 'onprogress', 'onabort', 'onerror',
                            'onload', 'ontimeout', 'onloadend']) {
            Object.defineProperty(XMLHttpRequestEventTarget.prototype, name, {
                configurable: true, get() { throw new Error('author getter read: ' + name); },
            });
        }
        try {
            const xhr = new XMLHttpRequest();
            xhr.addEventListener('load', () => {
                __xhrProbe.load++;
                __xhrProbe.header = xhr.getResponseHeader('x-probe');
                __xhrProbe.own = Object.getOwnPropertyNames(xhr);
            });
            xhr.addEventListener('error', () => { __xhrProbe.error = 'request failed'; });
            xhr.open('GET', '/probe');
            xhr.send();
        } catch (error) {
            __xhrProbe.error = error.name + ': ' + error.message;
        }
    })()"#);

    for _ in 0..20 {
        page.settle(100).await;
        if page.evaluate("__xhrProbe.load") == serde_json::json!(1) { break; }
    }
    let result = page.evaluate("__xhrProbe");
    assert_eq!(result["error"], serde_json::Value::Null, "{result}");
    assert_eq!(result["load"], 1, "{result}");
    assert_eq!(result["header"], "yes", "{result}");
    assert_eq!(result["own"], serde_json::json!([]), "{result}");
}

#[tokio::test(flavor = "current_thread")]
async fn xhr_event_handler_attributes_receive_transition_events_once() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = serve_page();
    let browser = Browser::new().unwrap();
    let mut page = browser.new_page().await.unwrap();
    page.goto(&base).await.unwrap();

    page.evaluate(r#"(function () {
        window.__xhrEvents = [];
        const xhr = new XMLHttpRequest();
        xhr.onreadystatechange = event => __xhrEvents.push('state:' + xhr.readyState + ':' + event.type);
        xhr.onload = event => __xhrEvents.push(event.type);
        xhr.onloadend = event => __xhrEvents.push(event.type);
        xhr.open('GET', '/probe');
        xhr.send();
    })()"#);

    for _ in 0..20 {
        page.settle(100).await;
        if page.evaluate("__xhrEvents.includes('loadend')") == serde_json::json!(true) { break; }
    }
    assert_eq!(page.evaluate("__xhrEvents"), serde_json::json!([
        "state:1:readystatechange", "state:2:readystatechange",
        "state:3:readystatechange", "state:4:readystatechange",
        "load", "loadend",
    ]));
}
