//! Regression tests for issue #2027: Request.body is a one-chunk
//! ReadableStream, bodyUsed tracks consumption, and a used Request cannot be
//! sent or cloned again.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use obscura_js::runtime::ObscuraJsRuntime;
use obscura_net::{CookieJar, ObscuraHttpClient};
use serde_json::{json, Value};

#[derive(Clone, Debug)]
struct Recorded {
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Recorded {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn spawn_server() -> (String, Arc<Mutex<Vec<Recorded>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local test server");
    let origin = format!(
        "http://{}",
        listener.local_addr().expect("local address")
    );
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let Some(request) = read_request(&mut stream) else {
                continue;
            };
            captured.lock().expect("request log").push(request);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
            );
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Write);
        }
    });
    (origin, requests)
}

fn read_request(stream: &mut TcpStream) -> Option<Recorded> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => return None,
        }
    }
    let head_end = buffer.windows(4).position(|window| window == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.lines();
    let path = lines
        .next()?
        .split_whitespace()
        .nth(1)
        .unwrap_or("")
        .to_string();
    let mut headers = Vec::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            headers.push((key.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    let length: usize = headers
        .iter()
        .find(|(key, _)| key == "content-length")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    let mut body = buffer[head_end + 4..].to_vec();
    while body.len() < length {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => body.extend_from_slice(&chunk[..read]),
            Err(_) => break,
        }
    }
    body.truncate(length);
    Some(Recorded {
        path,
        headers,
        body,
    })
}

fn runtime_for(origin: &str) -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(
        "<!doctype html><html><head></head><body></body></html>",
    ));
    runtime.set_url(&format!("{origin}/page"));
    let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
    runtime.set_http_client(Arc::new(client));
    runtime.run_page_init();
    runtime
}

async fn evaluate(runtime: &mut ObscuraJsRuntime, source: &str) -> Value {
    runtime
        .evaluate_for_cdp(source, true, true)
        .await
        .expect("evaluation")
        .value
        .expect("value")
}

#[tokio::test(flavor = "current_thread")]
async fn request_body_is_a_readable_stream_that_tracks_consumption() {
    let mut runtime = runtime_for("http://127.0.0.1:9");
    let value = evaluate(&mut runtime, r#"(async () => {
        const plain = new Request('https://example.com/a');
        const stream = new Request('https://example.com/b', {method: 'POST', body: 'payload'}).body;
        const req = new Request('https://example.com/c', {method: 'POST', body: 'payload'});
        const body = req.body;
        const shape = {
            plainBody: plain.body,
            plainUsed: plain.bodyUsed,
            tag: Object.prototype.toString.call(body),
            isStream: body instanceof ReadableStream,
            cancel: typeof body.cancel,
            same: req.body === body,
            used: req.bodyUsed,
        };
        const reader = body.getReader();
        const first = await reader.read();
        const done = (await reader.read()).done;
        reader.releaseLock();
        const readUsed = req.bodyUsed;
        let textAfterRead = false;
        try { await req.text(); } catch (e) { textAfterRead = e instanceof TypeError; }
        const consumed = new Request('https://example.com/d', {method: 'POST', body: '{"ok":true}'});
        const text = await consumed.text();
        let secondText = false;
        try { await consumed.json(); } catch (e) { secondText = e instanceof TypeError; }
        const copy = new Request('https://example.com/e', {method: 'POST', body: 'twice'});
        const clone = copy.clone();
        let cloneUsed = false;
        const a = await copy.text();
        const b = await clone.text();
        try { copy.clone(); } catch (e) { cloneUsed = e instanceof TypeError; }
        const cancelled = new Request('https://example.com/f', {method: 'POST', body: 'x'});
        await cancelled.body.cancel();
        let fetchCancelled = false;
        try { await fetch(cancelled); } catch (e) { fetchCancelled = e instanceof TypeError; }
        return {shape, firstBytes: Array.from(first.value), done, readUsed, textAfterRead,
            consumed: {text, used: consumed.bodyUsed, secondText},
            clone: {a, b, used: cloneUsed},
            cancel: {used: cancelled.bodyUsed, rejected: fetchCancelled}};
    })()"#).await;
    assert_eq!(
        value,
        json!({
            "shape": {
                "plainBody": null,
                "plainUsed": false,
                "tag": "[object ReadableStream]",
                "isStream": true,
                "cancel": "function",
                "same": true,
                "used": false
            },
            "firstBytes": [112, 97, 121, 108, 111, 97, 100],
            "done": true,
            "readUsed": true,
            "textAfterRead": true,
            "consumed": {"text": "{\"ok\":true}", "used": true, "secondText": true},
            "clone": {"a": "twice", "b": "twice", "used": true},
            "cancel": {"used": true, "rejected": true}
        })
    );
}

#[tokio::test(flavor = "current_thread")]
async fn fetch_sends_a_request_body_once_and_keeps_serialized_bytes() {
    let (origin, requests) = spawn_server();
    let mut runtime = runtime_for(&origin);
    let script = format!(
        r#"(async () => {{
        const origin = {origin:?};
        const req = new Request(origin + '/once', {{method: 'POST', body: 'payload'}});
        const first = await fetch(req).then(r => r.text());
        const used = req.bodyUsed;
        let reused = 'resolved';
        try {{ await fetch(req); }} catch (e) {{ reused = e.name; }}
        let constructed = 'ok';
        try {{ new Request(req); }} catch (e) {{ constructed = e.name; }}

        const base = new Request(origin + '/clone', {{method: 'POST', body: 'twice'}});
        const clone = base.clone();
        await fetch(base);
        await fetch(clone);

        const form = new FormData();
        form.append('note', 'snow');
        const formReq = new Request(origin + '/form', {{method: 'POST', body: form}});
        const formType = formReq.headers.get('content-type');
        const formBytes = Array.from(new Uint8Array(await formReq.clone().arrayBuffer()));
        await fetch(formReq);

        const paramsReq = new Request(origin + '/params', {{method: 'POST', body: new URLSearchParams({{a: 'b'}})}});
        const paramsType = paramsReq.headers.get('content-type');
        await fetch(paramsReq);

        return {{first, used, reused, constructed, formType, formBytes, paramsType}};
    }})()"#
    );
    let value = evaluate(&mut runtime, &script).await;
    let logged = requests.lock().expect("request log").clone();
    let paths: Vec<&str> = logged.iter().map(|request| request.path.as_str()).collect();
    assert_eq!(paths, vec!["/once", "/clone", "/clone", "/form", "/params"]);
    assert_eq!(logged[0].body, b"payload");
    assert_eq!(logged[1].body, b"twice");
    assert_eq!(logged[2].body, b"twice");
    let form_bytes: Vec<u8> = value["formBytes"]
        .as_array()
        .expect("form bytes")
        .iter()
        .map(|byte| byte.as_u64().expect("byte") as u8)
        .collect();
    assert_eq!(
        logged[3].body, form_bytes,
        "fetch must send the exact bytes Request.body exposed"
    );
    assert_eq!(logged[4].body, b"a=b");
    let form_type = logged[3].header("content-type").expect("form content type");
    assert_eq!(Some(form_type), value["formType"].as_str());
    assert!(form_type.starts_with("multipart/form-data; boundary="));
    assert_eq!(
        logged[4].header("content-type"),
        Some("application/x-www-form-urlencoded;charset=UTF-8"),
        "URLSearchParams keeps its synthesized content type on the Request"
    );
    assert_eq!(value["first"], "ok");
    assert_eq!(value["used"], true);
    assert_eq!(value["reused"], "TypeError");
    assert_eq!(value["constructed"], "TypeError");
    assert_eq!(
        value["paramsType"],
        "application/x-www-form-urlencoded;charset=UTF-8"
    );
}
