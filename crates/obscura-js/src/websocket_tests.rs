use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::Message;

use crate::runtime::ObscuraJsRuntime;

const PAGE_URL: &str = "http://socket.test/page";

fn runtime(jar: Arc<obscura_net::CookieJar>, allow_private_network: bool) -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    rt.set_url(PAGE_URL);
    rt.run_page_init();
    rt.set_cookie_jar(jar.clone());
    rt.set_http_client(Arc::new(obscura_net::ObscuraHttpClient::with_full_options(jar, None, allow_private_network)));
    rt
}

async fn call(rt: &mut ObscuraJsRuntime, function: &str) -> Value {
    rt.call_function_on_for_cdp(function, None, &[], true, true)
        .await
        .unwrap()
        .value
        .unwrap()
}

/// Echoes text and binary messages. The upgrade request's `Origin` and
/// `Cookie` are sent back as the first message, and the response sets a cookie.
async fn echo_server() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/socket", listener.local_addr().unwrap());
    let connections = Arc::new(AtomicUsize::new(0));
    let accepted = connections.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            accepted.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut seen = String::new();
                let upgrade = tokio_tungstenite::accept_hdr_async(stream, |request: &Request, mut response: Response| {
                    let header = |name: &str| request.headers().get(name).and_then(|value| value.to_str().ok()).unwrap_or("-").to_owned();
                    seen = format!("{}|{}|{}", header("origin"), header("cookie"), header("sec-websocket-protocol"));
                    response.headers_mut().insert("set-cookie", "from_socket=1; Path=/".parse().unwrap());
                    if header("sec-websocket-protocol").contains("chat.v2") {
                        response.headers_mut().insert("sec-websocket-protocol", "chat.v2".parse().unwrap());
                    }
                    Ok(response)
                })
                .await;
                let Ok(mut socket) = upgrade else { return };
                let _ = socket.send(Message::text(seen)).await;
                while let Some(Ok(message)) = socket.next().await {
                    match message {
                        Message::Text(text) if text.as_str() == "drop" => return,
                        Message::Text(_) | Message::Binary(_) => {
                            if socket.send(message).await.is_err() {
                                return;
                            }
                        }
                        _ => {}
                    }
                }
            });
        }
    });
    (url, connections)
}

#[tokio::test(flavor = "current_thread")]
async fn exchanges_text_and_binary_and_closes_cleanly() {
    let (url, connections) = echo_server().await;
    let jar = Arc::new(obscura_net::CookieJar::new());
    jar.set_cookie("session=abc; Path=/", &url::Url::parse(&url.replace("ws://", "http://")).unwrap());
    let mut rt = runtime(jar.clone(), true);
    let result = call(&mut rt, &format!(r#"async () => {{
        const socket = new WebSocket({url:?}, ['chat.v1', 'chat.v2']);
        const states = [socket.readyState];
        const next = () => new Promise(resolve => socket.addEventListener('message', event => resolve(event.data), {{ once: true }}));
        const handshake = await next();
        states.push(socket.readyState);
        socket.send('café');
        const text = await next();
        socket.binaryType = 'arraybuffer';
        socket.send(new Uint8Array([1, 2, 250]));
        const buffer = await next();
        socket.binaryType = 'blob';
        socket.send(new Uint8Array([7, 8]).buffer);
        const blob = await next();
        const closed = new Promise(resolve => socket.onclose = event => resolve([event.code, event.reason, event.wasClean]));
        socket.close(4000, 'done');
        states.push(socket.readyState);
        const close = await closed;
        states.push(socket.readyState);
        socket.send('discarded after close');
        return {{
            handshake, text, protocol: socket.protocol, states, close,
            buffer: [buffer instanceof ArrayBuffer, Array.from(new Uint8Array(buffer))],
            blob: [blob instanceof Blob, Array.from(new Uint8Array(await blob.arrayBuffer()))],
        }};
    }}"#))
    .await;
    assert_eq!(result, json!({
        "handshake": "http://socket.test|session=abc|chat.v1, chat.v2",
        "text": "caf\u{e9}",
        "protocol": "chat.v2",
        "states": [0, 1, 2, 3],
        "close": [4000, "done", true],
        "buffer": [true, [1, 2, 250]],
        "blob": [true, [7, 8]],
    }));
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    let stored = jar.get_cookie_header(&url::Url::parse(&url.replace("ws://", "http://")).unwrap());
    assert!(stored.contains("from_socket=1"), "handshake Set-Cookie must reach the jar: {stored}");
}

#[tokio::test(flavor = "current_thread")]
async fn unreachable_server_fires_error_then_unclean_close_and_never_opens() {
    // Bind then drop: nothing listens on this port any more.
    let port = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let mut rt = runtime(Arc::new(obscura_net::CookieJar::new()), true);
    let result = call(&mut rt, &format!(r#"() => new Promise(resolve => {{
        const events = [];
        const socket = new WebSocket('ws://127.0.0.1:{port}/');
        socket.onopen = () => events.push('open');
        socket.onerror = () => events.push('error');
        socket.onclose = event => resolve(events.concat([[event.code, event.wasClean, socket.readyState]]));
    }})"#))
    .await;
    assert_eq!(result, json!(["error", [1006, false, 3]]));
}

#[tokio::test(flavor = "current_thread")]
async fn dropped_connection_closes_uncleanly_without_an_error_event() {
    let (url, _) = echo_server().await;
    let mut rt = runtime(Arc::new(obscura_net::CookieJar::new()), true);
    let result = call(&mut rt, &format!(r#"() => new Promise(resolve => {{
        const events = [];
        const socket = new WebSocket({url:?});
        socket.onerror = () => events.push('error');
        socket.onmessage = () => socket.send('drop');
        socket.onclose = event => resolve(events.concat([[event.code, event.wasClean]]));
    }})"#))
    .await;
    assert_eq!(result, json!([[1006, false]]));
}

#[tokio::test(flavor = "current_thread")]
async fn private_network_target_is_refused_without_the_opt_in() {
    if obscura_net::env_allows_private_network() {
        return; // The process-wide opt-in would allow the loopback target.
    }
    let (url, connections) = echo_server().await;
    let mut rt = runtime(Arc::new(obscura_net::CookieJar::new()), false);
    let result = call(&mut rt, &format!(r#"() => new Promise(resolve => {{
        const events = [];
        const socket = new WebSocket({url:?});
        socket.onopen = () => events.push('open');
        socket.onerror = () => events.push('error');
        socket.onclose = event => resolve(events.concat([event.code]));
    }})"#))
    .await;
    assert_eq!(result, json!(["error", 1006]));
    assert_eq!(connections.load(Ordering::SeqCst), 0, "a blocked socket must not reach the server");
}

#[tokio::test(flavor = "current_thread")]
async fn blocked_url_pattern_fails_the_socket_before_it_dials() {
    let (url, connections) = echo_server().await;
    let mut rt = runtime(Arc::new(obscura_net::CookieJar::new()), true);
    rt.set_blocked_urls(vec!["*/socket".to_string()]);
    let result = call(&mut rt, &format!(r#"() => new Promise(resolve => {{
        const events = [];
        const socket = new WebSocket({url:?});
        socket.onerror = () => events.push('error');
        socket.onclose = event => resolve(events.concat([event.code]));
    }})"#))
    .await;
    assert_eq!(result, json!(["error", 1006]));
    assert_eq!(connections.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn closing_while_connecting_fails_the_connection() {
    let (url, _) = echo_server().await;
    let mut rt = runtime(Arc::new(obscura_net::CookieJar::new()), true);
    let result = call(&mut rt, &format!(r#"() => new Promise(resolve => {{
        const events = [];
        const socket = new WebSocket({url:?});
        socket.onopen = () => events.push('open');
        socket.onerror = () => events.push('error');
        socket.onclose = event => resolve(events.concat([[event.code, event.wasClean]]));
        socket.close();
        events.push(socket.readyState);
    }})"#))
    .await;
    assert_eq!(result, json!([2, "error", [1006, false]]));
}

#[tokio::test(flavor = "current_thread")]
async fn dropping_the_runtime_closes_the_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        socket.send(Message::text("ready")).await.unwrap();
        // Resolves once the peer goes away, with or without a Close frame.
        while let Some(Ok(message)) = socket.next().await {
            if message.is_close() {
                break;
            }
        }
    });
    let mut rt = runtime(Arc::new(obscura_net::CookieJar::new()), true);
    let ready = call(&mut rt, &format!(r#"() => new Promise(resolve => {{
        globalThis.kept = new WebSocket({url:?});
        kept.onmessage = event => resolve(event.data);
    }})"#))
    .await;
    assert_eq!(ready, json!("ready"));
    drop(rt);
    tokio::time::timeout(std::time::Duration::from_secs(5), server)
        .await
        .expect("the server must see the socket close when its page goes away")
        .unwrap();
}

#[test]
fn constructor_and_methods_validate_their_arguments() {
    let mut rt = runtime(Arc::new(obscura_net::CookieJar::new()), true);
    let result = rt.evaluate(r#"(() => {
        const name = action => { try { action(); return 'no error'; } catch (error) { return error.name; } };
        const socket = () => new WebSocket('ws://127.0.0.1:9/');
        return {
            scheme: name(() => new WebSocket('ftp://socket.test/')),
            fragment: name(() => new WebSocket('ws://socket.test/#part')),
            protocol: name(() => new WebSocket('ws://socket.test/', 'not a token')),
            duplicate: name(() => new WebSocket('ws://socket.test/', ['a', 'a'])),
            sendWhileConnecting: name(() => socket().send('early')),
            closeCode: name(() => socket().close(1001)),
            closeReason: name(() => socket().close(1000, 'r'.repeat(124))),
            relative: new WebSocket('/relative?x=1').url,
            httpScheme: new WebSocket('https://socket.test/secure').url,
            constants: [WebSocket.CONNECTING, WebSocket.OPEN, WebSocket.CLOSING, WebSocket.CLOSED, socket().CLOSED],
            tag: Object.prototype.toString.call(socket()),
        };
    })()"#).unwrap();
    assert_eq!(result, json!({
        "scheme": "SyntaxError",
        "fragment": "SyntaxError",
        "protocol": "SyntaxError",
        "duplicate": "SyntaxError",
        "sendWhileConnecting": "InvalidStateError",
        "closeCode": "InvalidAccessError",
        "closeReason": "SyntaxError",
        "relative": "ws://socket.test/relative?x=1",
        "httpScheme": "wss://socket.test/secure",
        "constants": [0, 1, 2, 3, 3],
        "tag": "[object WebSocket]",
    }));
}

#[test]
fn secure_documents_cannot_open_insecure_sockets_except_to_loopback() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    rt.set_url("https://secure.test/");
    rt.run_page_init();
    let result = rt.evaluate(r#"(() => {
        const name = url => { try { new WebSocket(url); return 'allowed'; } catch (error) { return error.name; } };
        return [name('ws://socket.test/'), name('ws://127.0.0.1:9/'), name('ws://localhost:9/'), name('wss://socket.test/')];
    })()"#).unwrap();
    assert_eq!(result, json!(["SecurityError", "allowed", "allowed", "allowed"]));
}

/// Records what each connection saw: its messages, then how it ended.
async fn recording_server() -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = log.clone();
    tokio::spawn(async move {
        let mut connection = 0;
        while let Ok((stream, _)) = listener.accept().await {
            connection += 1;
            let record = record.clone();
            tokio::spawn(async move {
                let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await else { return };
                let push = |entry: String| record.lock().unwrap().push(format!("{connection}:{entry}"));
                loop {
                    match socket.next().await {
                        Some(Ok(Message::Text(text))) => push(format!("text:{}", text.as_str())),
                        Some(Ok(Message::Binary(data))) => push(format!("binary:{:?}", data.to_vec())),
                        Some(Ok(Message::Close(frame))) => {
                            push(format!("close:{}", frame.map(|frame| u16::from(frame.code)).unwrap_or(0)));
                            return;
                        }
                        Some(Ok(_)) => {}
                        Some(Err(_)) | None => {
                            push("dropped".into());
                            return;
                        }
                    }
                }
            });
        }
    });
    (url, log)
}

async fn wait_for(log: &Arc<std::sync::Mutex<Vec<String>>>, entries: usize) -> Vec<String> {
    for _ in 0..500 {
        if log.lock().unwrap().len() >= entries {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let mut seen = log.lock().unwrap().clone();
    seen.sort();
    seen
}

// Every expected value below is what headless Chromium 159 returns for the
// same call.
#[test]
fn arguments_are_converted_as_chromium_converts_them() {
    let mut rt = runtime(Arc::new(obscura_net::CookieJar::new()), true);
    let result = rt.evaluate(r#"(() => {
        const name = action => { try { action(); return 'ok'; } catch (error) { return error.name; } };
        const socket = () => new WebSocket('ws://127.0.0.1:9/');
        const close = {};
        const codes = { fraction: 1000.6, belowRange: 2999.99, inRange: 4999.6, tooLarge: 70000, wraps: 66536,
            negative: -1, nan: NaN, nil: null, numeric: '3000', object: { valueOf() { return 4000; } },
            infinite: Infinity, boolean: true, missing: undefined };
        for (const key in codes) close[key] = name(() => socket().close(codes[key]));
        close.bigint = name(() => socket().close(3000n));
        close.symbol = name(() => socket().close(Symbol()));
        return {
            close,
            reasonSymbol: name(() => socket().close(1000, Symbol())),
            // A lone surrogate becomes U+FFFD, three bytes: 41 fit in 123, 42 do not.
            reasonSurrogates: [name(() => socket().close(1000, '\ud800'.repeat(41))), name(() => socket().close(1000, '\ud800'.repeat(42)))],
            protocols: [name(() => new WebSocket('ws://127.0.0.1:9/', {})), name(() => new WebSocket('ws://127.0.0.1:9/', 5)),
                name(() => new WebSocket('ws://127.0.0.1:9/', [])), name(() => new WebSocket('ws://127.0.0.1:9/', '')),
                name(() => new WebSocket('ws://127.0.0.1:9/', new Set(['a', 'b'])))],
            sendSymbol: name(() => socket().send(Symbol())),
            closeEventCode: new CloseEvent('close', { code: 70000 }).code,
        };
    })()"#).unwrap();
    assert_eq!(result, json!({
        "close": {
            "fraction": "ok", "belowRange": "InvalidAccessError", "inRange": "ok", "tooLarge": "InvalidAccessError",
            "wraps": "InvalidAccessError", "negative": "InvalidAccessError", "nan": "InvalidAccessError",
            "nil": "InvalidAccessError", "numeric": "ok", "object": "ok", "infinite": "InvalidAccessError",
            "boolean": "InvalidAccessError", "missing": "ok", "bigint": "TypeError", "symbol": "TypeError",
        },
        "reasonSymbol": "TypeError",
        "reasonSurrogates": ["ok", "SyntaxError"],
        "protocols": ["SyntaxError", "ok", "ok", "SyntaxError", "ok"],
        "sendSymbol": "TypeError",
        "closeEventCode": 4464,
    }));
}

#[tokio::test(flavor = "current_thread")]
async fn buffered_amount_keeps_what_was_never_sent() {
    let port = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let mut rt = runtime(Arc::new(obscura_net::CookieJar::new()), true);
    let result = call(&mut rt, &format!(r#"async () => {{
        const closing = new WebSocket('ws://127.0.0.1:{port}/');
        closing.close();
        closing.send('héllo');
        const whileClosing = [closing.readyState, closing.bufferedAmount];
        const closed = new WebSocket('ws://127.0.0.1:{port}/');
        await new Promise(resolve => closed.onclose = resolve);
        const amounts = [];
        for (const data of ['abc', new Uint8Array(5), new Blob(['xy'])]) {{
            closed.send(data);
            amounts.push(closed.bufferedAmount);
        }}
        return {{ whileClosing, amounts }};
    }}"#))
    .await;
    // Chromium 159: [2, 6] and [3, 8, 10].
    assert_eq!(result, json!({ "whileClosing": [2, 6], "amounts": [3, 8, 10] }));
}

#[tokio::test(flavor = "current_thread")]
async fn binary_data_from_another_realm_is_sent_as_binary() {
    let (url, log) = recording_server().await;
    let mut rt = runtime(Arc::new(obscura_net::CookieJar::new()), true);
    let foreign = call(&mut rt, &format!(r#"async () => {{
        const frame = document.createElement('iframe');
        document.body.appendChild(frame);
        const other = frame.contentWindow;
        const buffer = new other.Uint8Array([1, 2, 3]).buffer;
        const view = new other.Uint16Array([0x0504]);
        const blob = new other.Blob([new other.Uint8Array([6, 7])]);
        const socket = new WebSocket({url:?});
        await new Promise(resolve => socket.onopen = resolve);
        socket.send(buffer);
        socket.send(view);
        socket.send(blob);
        // And the reverse: this realm's data through the frame's socket.
        const framed = new other.WebSocket({url:?});
        await new Promise(resolve => framed.onopen = resolve);
        framed.send(new Uint8Array([8, 9]).buffer);
        framed.send(new Blob([new Uint8Array([10])]));
        return [buffer instanceof ArrayBuffer, blob instanceof Blob];
    }}"#))
    .await;
    // The premise: these values really are foreign to the page realm.
    assert_eq!(foreign, json!([false, false]));
    assert_eq!(wait_for(&log, 5).await, [
        "1:binary:[1, 2, 3]", "1:binary:[4, 5]", "1:binary:[6, 7]", "2:binary:[10]", "2:binary:[8, 9]",
    ]);
}

#[tokio::test(flavor = "current_thread")]
async fn removing_a_frame_closes_only_the_sockets_it_opened() {
    let (url, log) = recording_server().await;
    let mut rt = runtime(Arc::new(obscura_net::CookieJar::new()), true);
    let opened = call(&mut rt, &format!(r#"async () => {{
        globalThis.page = new WebSocket({url:?});
        await new Promise(resolve => page.onopen = resolve);
        const frame = document.createElement('iframe');
        document.body.appendChild(frame);
        globalThis.framed = new frame.contentWindow.WebSocket({url:?});
        await new Promise(resolve => framed.onopen = resolve);
        frame.remove();
        return [page.readyState, framed.readyState];
    }}"#))
    .await;
    assert_eq!(opened, json!([1, 1]));
    // Connection 2 is the frame's. 1001 is "going away".
    assert_eq!(wait_for(&log, 1).await, ["2:close:1001"]);
    let after = call(&mut rt, r#"async () => {
        page.send('still here');
        await new Promise(resolve => setTimeout(resolve, 50));
        return [page.readyState, framed.readyState];
    }"#)
    .await;
    // The page's own socket is untouched; the frame's reports closed.
    assert_eq!(after, json!([1, 3]));
    assert_eq!(wait_for(&log, 2).await, ["1:text:still here", "2:close:1001"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_frame_removed_while_its_socket_is_connecting_never_completes_the_handshake() {
    // Accepts the TCP connection and then says nothing, so the upgrade hangs.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut sink = Vec::new();
        // Resolves when the client hangs up.
        let _ = tokio::io::AsyncReadExt::read_to_end(&mut stream, &mut sink).await;
    });
    let mut rt = runtime(Arc::new(obscura_net::CookieJar::new()), true);
    call(&mut rt, &format!(r#"async () => {{
        const frame = document.createElement('iframe');
        document.body.appendChild(frame);
        globalThis.pending = new frame.contentWindow.WebSocket({url:?});
        await new Promise(resolve => setTimeout(resolve, 50));
        frame.remove();
        return pending.readyState;
    }}"#))
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(5), server)
        .await
        .expect("the pending connection must be dropped with its frame")
        .unwrap();
}

// A stealth page has both clients attached. Its sockets must use the stealth
// one, as its fetches do: the upgrade below carries the page's cookie and
// origin, and it is written the way Chrome writes an upgrade, which only the
// stealth transport does.
#[cfg(feature = "stealth")]
#[tokio::test(flavor = "current_thread")]
async fn a_stealth_page_opens_its_sockets_through_the_stealth_client() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let url = format!("ws://{address}/socket");
    let head = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = vec![0u8; 8192];
        let mut read = 0;
        while !buffer[..read].windows(4).any(|window| window == b"\r\n\r\n") {
            read = stream.peek(&mut buffer).await.unwrap();
        }
        let head = String::from_utf8_lossy(&buffer[..read]).into_owned();
        let mut socket = tokio_tungstenite::accept_async(&mut stream).await.unwrap();
        // Keep reading after a Close: that is what sends the reply.
        while let Some(Ok(message)) = socket.next().await {
            if !message.is_close() && socket.send(message).await.is_err() {
                break;
            }
        }
        head
    });
    let jar = Arc::new(obscura_net::CookieJar::new());
    jar.set_cookie("session=abc; Path=/", &url::Url::parse(&format!("http://{address}/")).unwrap());
    let mut rt = runtime(jar.clone(), true);
    rt.set_stealth_client(Arc::new(obscura_net::StealthHttpClient::with_proxy(jar, None, true)));
    let result = call(&mut rt, &format!(r#"async () => {{
        const socket = new WebSocket({url:?});
        const next = () => new Promise(resolve => socket.addEventListener('message', event => resolve(event.data), {{ once: true }}));
        await new Promise(resolve => socket.onopen = resolve);
        socket.send('caf\u00e9');
        const text = await next();
        socket.binaryType = 'arraybuffer';
        socket.send(new Uint8Array([1, 2, 250]));
        const bytes = Array.from(new Uint8Array(await next()));
        const closed = new Promise(resolve => socket.onclose = event => resolve([event.code, event.wasClean]));
        socket.close(1000);
        return {{ text, bytes, close: await closed }};
    }}"#))
    .await;
    assert_eq!(result, json!({ "text": "caf\u{e9}", "bytes": [1, 2, 250], "close": [1000, true] }));
    let head = head.await.unwrap();
    assert!(head.contains("\r\nPragma: no-cache\r\nCache-Control: no-cache\r\n"), "{head}");
    assert!(head.contains("\r\nOrigin: http://socket.test\r\n"), "{head}");
    assert!(head.contains("\r\nCookie: session=abc\r\n"), "{head}");
}
