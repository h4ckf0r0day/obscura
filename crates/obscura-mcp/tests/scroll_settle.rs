use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::LocalSet;
use tokio::time::{sleep, timeout};

async fn rpc(port: u16, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(5), async {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        let (_, body) = response.split_once("\r\n\r\n").unwrap();
        let response: Value = serde_json::from_str(body).unwrap();
        assert!(response.get("error").is_none(), "{response}");
        let result = response["result"].clone();
        assert_ne!(result["isError"], json!(true), "{result}");
        result
    })
    .await
    .expect("MCP call timed out")
}

#[tokio::test(flavor = "current_thread")]
async fn browser_scroll_settles_lazy_fragment_fetch_before_next_read() {
    std::env::remove_var("OBSCURA_MCP_TOKEN");
    std::env::remove_var("OBSCURA_STORAGE_DIR");
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");

    let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mcp_port = reservation.local_addr().unwrap().port();
    drop(reservation);

    let fixture = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fixture_port = fixture.local_addr().unwrap().port();
    let fixture_task = tokio::spawn(async move {
        for _ in 0..2 {
            let Ok((mut stream, _)) = fixture.accept().await else { break };
            let mut reader = BufReader::new(&mut stream);
            let mut req_line = String::new();
            if reader.read_line(&mut req_line).await.unwrap_or(0) == 0 {
                continue;
            }
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).await.unwrap_or(0) == 0 || header == "\r\n" {
                    break;
                }
            }
            let body = if req_line.starts_with("GET /releases/expanded_assets ") {
                r#"<ul><li><a href="/releases/download/v1/kernel.img">kernel.img</a></li></ul>"#
            } else {
                r#"<!doctype html><html><body>
                    <div style="height:2400px">Release notes</div>
                    <div id="assets-fragment" style="height:64px">Loading</div>
                    <script>
                        var requested = false;
                        function fetchFragment() {
                            if (requested) return;
                            requested = true;
                            setTimeout(function() {
                                fetch('/releases/expanded_assets')
                                    .then(function(r) { return r.text(); })
                                    .then(function(html) {
                                        document.getElementById('assets-fragment').innerHTML = html;
                                    });
                            }, 16);
                        }
                        if (typeof IntersectionObserver === 'function') {
                            var obs = new IntersectionObserver(function(entries) {
                                for (var i = 0; i < entries.length; i++) {
                                    if (entries[i].isIntersecting) fetchFragment();
                                }
                            });
                            obs.observe(document.getElementById('assets-fragment'));
                        }
                        window.addEventListener('scroll', fetchFragment, { once: true });
                    </script>
                </body></html>"#
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    let local = LocalSet::new();
    let server = local.spawn_local(obscura_mcp::http::run(
        "127.0.0.1".into(),
        mcp_port,
        None,
        None,
        false,
    ));

    local
        .run_until(async {
            for _ in 0..100 {
                if TcpStream::connect(("127.0.0.1", mcp_port)).await.is_ok() {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }

            rpc(
                mcp_port,
                "tools/call",
                json!({
                    "name": "browser_navigate",
                    "arguments": { "url": format!("http://127.0.0.1:{fixture_port}/") }
                }),
            )
            .await;

            rpc(
                mcp_port,
                "tools/call",
                json!({
                    "name": "browser_scroll",
                    "arguments": { "direction": "bottom" }
                }),
            )
            .await;

            let links = rpc(
                mcp_port,
                "tools/call",
                json!({
                    "name": "browser_links",
                    "arguments": { "internal_only": true }
                }),
            )
            .await;
            let text = links["content"][0]["text"].as_str().unwrap();
            assert!(
                text.contains("/releases/download/v1/kernel.img"),
                "immediate read after browser_scroll must see lazy-fetched fragment: {text}"
            );

            rpc(
                mcp_port,
                "tools/call",
                json!({ "name": "browser_close", "arguments": {} }),
            )
            .await;
            server.abort();
        })
        .await;

    let _ = fixture_task.await;
}
