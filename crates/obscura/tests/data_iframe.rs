use std::io::{Read, Write};

use obscura::Browser;

const HTML: &str = r#"<!doctype html><html><body><script>
window.__dataFrame = { loaded: false };
addEventListener('message', event => {
  if (event.data === 'ready') {
    __dataFrame.message = event.data;
    __dataFrame.origin = event.origin;
  } else if (event.data === 'é') {
    __dataFrame.legacyText = event.data;
  } else if (event.data === 'bad') {
    __dataFrame.plainExecuted = true;
  }
});
const frame = document.createElement('iframe');
frame.src = 'data:text/html,' + encodeURIComponent(
  "<script>parent.postMessage('ready', '*')<" + "/script>");
frame.onload = () => { __dataFrame.loaded = true; };
document.body.appendChild(frame);
const legacy = document.createElement('iframe');
const legacyHtml = '<div>é</div><script>parent.postMessage(document.querySelector("div").textContent,"*")<' + '/script>';
legacy.src = 'data:text/html;charset=windows-1252,' +
  encodeURIComponent(legacyHtml).replace('%C3%A9', '%E9');
legacy.onload = () => { __dataFrame.legacyLoaded = true; };
document.body.appendChild(legacy);
const plain = document.createElement('iframe');
plain.src = 'data:text/plain,' + encodeURIComponent(
  '<script>parent.postMessage("bad","*")<' + '/script>');
plain.onload = () => { __dataFrame.plainLoaded = true; };
document.body.appendChild(plain);
</script></body></html>"#;

fn serve_page() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = [0u8; 2048];
            let _ = stream.read(&mut request);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                HTML.len(), HTML,
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    format!("http://{address}")
}

#[tokio::test(flavor = "current_thread")]
async fn data_iframe_runs_document_script_and_reports_opaque_origin() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let browser = Browser::new().unwrap();
    let mut page = browser.new_page().await.unwrap();
    page.goto(&serve_page()).await.unwrap();
    for _ in 0..20 {
        page.settle(100).await;
        if page.evaluate("__dataFrame.legacyText === 'é' && __dataFrame.plainLoaded") == true { break; }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(page.evaluate("__dataFrame"), serde_json::json!({
        "loaded": true,
        "message": "ready",
        "origin": "null",
        "legacyLoaded": true,
        "legacyText": "é",
        "plainLoaded": true,
    }));
}
