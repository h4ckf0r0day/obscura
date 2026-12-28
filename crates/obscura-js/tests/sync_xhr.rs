//! Same-origin XHR regressions based on @shahzadaliofficial's Obscura PR #1437.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use obscura_js::{frame::FrameRealm, runtime::ObscuraJsRuntime};
use obscura_net::{CookieJar, ObscuraHttpClient};
use serde_json::json;

fn runtime(url: &str) -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    let jar = Arc::new(CookieJar::new());
    jar.set_cookie(
        "session=abc; Path=/; HttpOnly",
        &url::Url::parse(url).unwrap(),
    );
    rt.set_http_client(Arc::new(ObscuraHttpClient::with_full_options(
        jar.clone(),
        None,
        true,
    )));
    rt.set_cookie_jar(jar);
    rt.set_url(url);
    rt.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    rt.run_page_init();
    rt
}

#[tokio::test(flavor = "current_thread")]
async fn sync_xhr_observes_context_cookies_redirects_and_network_policy() {
    // The isolate thread blocks in send(), so the server has its own thread.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let origin = format!("http://{address}");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let received = requests.clone();
    let server = std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut raw = Vec::new();
            let mut chunk = [0; 1024];
            while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut chunk).unwrap();
                if n == 0 {
                    return;
                }
                raw.extend_from_slice(&chunk[..n]);
            }
            let request = String::from_utf8(raw).unwrap();
            received.lock().unwrap().push(request.clone());
            let response = match request.split_whitespace().nth(1).unwrap() {
                "/start" => {
                    "302 Found\r\nLocation: /source#test\r\nSet-Cookie: observed=yes; Path=/\r\nContent-Length: 0\r\n\r\n"
                }
                "/source" => {
                    "200 OK\r\nContent-Type: text/plain\r\nSet-Cookie: secret=private; HttpOnly\r\nContent-Length: 5\r\n\r\nhello"
                }
                "/redirect" => "302 Found\r\nLocation: /blocked\r\nContent-Length: 0\r\n\r\n",
                "/matched" => "302 Found\r\nLocation: /paused\r\nContent-Length: 0\r\n\r\n",
                "/oversized" => "200 OK\r\nContent-Length: 1000000000\r\n\r\n",
                "/head" => "200 OK\r\nContent-Length: 20\r\n\r\n",
                _ => "404 Not Found\r\nContent-Length: 0\r\n\r\n",
            };
            let (status, headers) = response.split_once("\r\n").unwrap();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nConnection: close\r\n{headers}"
            )
            .unwrap();
        }
    });
    let mut rt = runtime(&format!("{origin}/index.html"));
    rt.set_blocked_urls(vec!["*/blocked".into(), "*/denied?".into()]);
    rt.set_intercept_enabled(true);
    rt.set_intercept_url_patterns(vec!["*/paused".into()]);
    let result = rt.evaluate(r#"(() => {
        const x = new XMLHttpRequest(), events = [];
        for (const type of ['loadstart','progress','readystatechange','load','error','loadend'])
            x.addEventListener(type, () => events.push(type + x.readyState));
        x.open('GET', '/start', false);
        x.setRequestHeader('X-Request', 'yes');
        x.setRequestHeader('Cookie', 'invalid=true');
        x.send();
        const result = [x.status, x.statusText, x.readyState, x.responseText, x.response, x.responseURL,
            x.getResponseHeader('content-type'), x.getResponseHeader('set-cookie'),
            document.cookie, events.slice()];
        const errors = ['/blocked','/redirect','/denied1','/paused','/matched','/oversized','file:///invalid',
            'https://example.invalid/data'].map(url => {
            x.open('GET', url, false);
            try { x.send(); } catch (e) { return [e.name, x.readyState, x.status, x.responseURL]; }
        });
        x.open('HEAD', '/head', false);
        x.send();
        return [result, errors, [x.status, x.responseText]];
    })()"#).unwrap();
    // about:blank inherits the parent origin and base, but its retained
    // constructor cannot initiate a request once the frame is detached.
    rt.execute_script(
        "create-frame",
        r#"
        globalThis.child = document.body.appendChild(document.createElement('iframe'));
        void child.contentWindow;
    "#,
    )
    .unwrap();
    let pending = rt.take_pending_frames().pop().unwrap();
    let frame = FrameRealm::new(
        &mut rt,
        pending.frame_id,
        pending.parent_frame_id,
        &pending.url,
        &pending.html,
    )
    .unwrap();
    let active = frame
        .evaluate(
            &mut rt,
            r#"(() => {
        globalThis.request = new XMLHttpRequest();
        request.open('HEAD', '/head', false);
        request.send();
        const status = request.status;
        request.open('HEAD', '/head', false);
        return status;
    })()"#,
        )
        .unwrap();
    rt.execute_script("detach-frame", "child.remove()").unwrap();
    let detached = frame
        .evaluate(
            &mut rt,
            r#"(() => {
        try { request.send(); return 'sent'; } catch (e) { return e.name; }
    })()"#,
        )
        .unwrap();
    // Close the accept loop even if the request count differs.
    drop(std::net::TcpStream::connect(address).unwrap());
    server.join().unwrap();
    assert_eq!(
        result[0],
        json!([
            200,
            "OK",
            4,
            "hello",
            "hello",
            format!("{origin}/source"),
            "text/plain",
            null,
            "observed=yes",
            [
                "readystatechange1",
                "readystatechange4",
                "load4",
                "loadend4"
            ]
        ])
    );
    assert_eq!(active, json!(200));
    assert_eq!(detached, json!("NetworkError"));
    assert_eq!(result[1], json!(vec![json!(["NetworkError", 4, 0, ""]); 8]));
    assert_eq!(result[2], json!([200, ""]));
    let sent = requests.lock().unwrap();
    assert_eq!(sent.len(), 7, "{sent:?}");
    assert!(sent[0].contains("session=abc"));
    assert!(!sent[0].contains("invalid=true"));
    assert!(sent[1].contains("observed=yes"));
    assert!(sent[1].to_lowercase().contains("x-request: yes"));
    let events = rt.take_js_network_events();
    assert_eq!(events[0].resource_type, "XHR");
    assert_eq!(events[0].url, format!("{origin}/source"));
    assert_eq!(
        rt.take_network_response_body_raw(&events[0].request_id)
            .unwrap(),
        b"hello"
    );
}

#[test]
fn sync_xhr_window_options_fail_before_transport() {
    let mut rt = runtime("http://127.0.0.1/");
    let result = rt
        .evaluate(
            r#"(() => {
        const x = new XMLHttpRequest();
        const attempt = callback => { try { callback(); } catch (e) { return e.name; } };
        x.timeout = 1;
        const before = attempt(() => x.open('GET', '/data', false));
        x.timeout = 0;
        x.open('GET', '/data', false);
        const timeout = attempt(() => x.timeout = 50);
        const type = attempt(() => x.responseType = 'json');
        x.open('GET', '/data');
        x.responseType = 'json';
        return [before, timeout, type, x.readyState, x.responseType];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([
            "InvalidAccessError",
            "InvalidAccessError",
            "InvalidAccessError",
            1,
            "json"
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn classic_worker_imports_resolve_in_order_and_reject_non_script_responses() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let mut paths = vec![];
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while paths.len() < 4 && std::time::Instant::now() < deadline {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            let mut raw = [0; 8192];
            let n = stream.read(&mut raw).unwrap();
            let text = String::from_utf8_lossy(&raw[..n]);
            let path = text.split_ascii_whitespace().nth(1).unwrap();
            paths.push(path.to_owned());
            let (mime, body) = match path {
                "/w/main.js" => ("text/javascript", r#"
                    self.steps = []; self.source = "self.steps.push(99)";
                    importScripts('one.js', './two.js');
                    try { importScripts('wrong.html'); } catch (e) { steps.push(e.name); }
                    postMessage(steps);
                "#),
                "/w/one.js" => ("application/javascript; charset=utf-8", "\u{feff}self.steps.push('π🚲')"),
                "/w/two.js" => ("text/javascript", "self.steps.push(2)"),
                _ => ("text/html", "self.steps.push(3)"),
            };
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
        paths
    });
    let mut rt = runtime(&format!("http://{address}/page"));
    rt.execute_script("worker-import", r#"
        globalThis.result = null;
        const w = new Worker('/w/main.js');
        w.onmessage = e => { globalThis.result = e.data; };
        w.onerror = e => { e.preventDefault(); globalThis.result = e.message; };
    "#).unwrap();
    rt.run_event_loop_bounded(1000).await.unwrap();
    assert_eq!(server.join().unwrap(), ["/w/main.js", "/w/one.js", "/w/two.js", "/w/wrong.html"]);
    assert_eq!(rt.evaluate("result").unwrap(), json!(["π🚲",2,"NetworkError"]));
}
