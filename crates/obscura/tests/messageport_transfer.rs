use std::io::{Read, Write};

use obscura::Browser;

const HTML: &str = r#"<!doctype html><html><body><script>
window.__result = {};
const same = new MessageChannel();
same.port1.onmessage = event => { __result.sameFrame = event.data; };
same.port2.postMessage('hello');
addEventListener('message', event => {
  __result.self = { data: event.data, ports: event.ports.length };
  if (event.ports[0]) event.ports[0].postMessage('self-reply');
});
const self = new MessageChannel();
self.port1.onmessage = event => { __result.selfReply = event.data; };
postMessage('p', '*', [self.port2]);
const duplicate = new MessageChannel();
duplicate.port1.onmessage = event => { __result.duplicateStillLive = event.data; };
try { postMessage('bad', '*', [duplicate.port2, duplicate.port2]); }
catch (error) { __result.duplicateError = error.name; }
duplicate.port2.postMessage('alive');
const frame = document.createElement('iframe');
frame.src = '/child';
frame.onload = () => {
  __result.frameLoaded = true;
  const channel = new MessageChannel();
  channel.port1.onmessage = event => { __result.frame = event.data; };
  try {
    frame.contentWindow.postMessage({ x: 1 }, '*', [channel.port2]);
    __result.sent = true;
  } catch (error) { __result.sendError = error.name + ': ' + error.message; }
};
document.body.appendChild(frame);
</script></body></html>"#;

const CHILD_HTML: &str = r#"<!doctype html><html><body><script>
addEventListener('message', event => {
  const port = event.ports[0];
  if (port) port.postMessage('from-frame');
});
</script></body></html>"#;

fn serve_page(data_frame: bool) -> String {
    let html = if data_frame {
        HTML.replace("frame.src = '/child';", &format!(
            "frame.src = 'data:text/html,' + encodeURIComponent({});",
            serde_json::to_string(CHILD_HTML).unwrap().replace("</script>", "<\\/script>"),
        ))
    } else { HTML.to_string() };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = [0u8; 2048];
            let size = stream.read(&mut request).unwrap_or(0);
            let html = if request[..size].starts_with(b"GET /child ") { CHILD_HTML } else { &html };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html.len(), html,
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    format!("http://{address}")
}

#[tokio::test(flavor = "current_thread")]
async fn transferred_ports_reach_window_and_child_realm() {
    check_transfer(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn transferred_ports_reach_data_iframe() {
    check_transfer(true).await;
}

async fn check_transfer(data_frame: bool) {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let browser = Browser::new().unwrap();
    let mut page = browser.new_page().await.unwrap();
    page.goto(&serve_page(data_frame)).await.unwrap();
    for _ in 0..30 {
        page.settle(100).await;
        if page.evaluate("__result.frame") == "from-frame" { break; }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(page.evaluate("__result"), serde_json::json!({
        "sameFrame": "hello",
        "self": { "data": "p", "ports": 1 },
        "selfReply": "self-reply",
        "duplicateError": "DataCloneError",
        "duplicateStillLive": "alive",
        "frameLoaded": true,
        "sent": true,
        "frame": "from-frame",
    }));
}
