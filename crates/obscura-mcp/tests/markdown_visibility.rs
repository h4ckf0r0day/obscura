use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::task::LocalSet;
use tokio::time::{sleep, timeout};

async fn rpc_raw(port: u16, method: &str, params: Value) -> Value {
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
        response["result"].clone()
    })
    .await
    .expect("MCP call timed out")
}

#[tokio::test(flavor = "current_thread")]
async fn browser_markdown_filters_hidden_chrome_and_supports_selector() {
    std::env::remove_var("OBSCURA_MCP_TOKEN");
    std::env::remove_var("OBSCURA_STORAGE_DIR");

    let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mcp_port = reservation.local_addr().unwrap().port();
    drop(reservation);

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

            let page = concat!(
                "data:text/html,",
                "<header><nav><a href='https://x.test/products'>Products</a>",
                "<div hidden><h2>Mega Menu</h2><a href='https://x.test/enterprise'>Enterprise</a></div>",
                "</nav></header>",
                "<div hidden>You signed in with another tab or window.</div>",
                "<main id='release'>",
                "<h1>v5 KernelSU</h1>",
                "<p>Flash <code>boot_a</code> via fastboot.</p>",
                "<table><tr><th>File</th><th>Size</th></tr><tr><td>boot.img</td><td>64 MB</td></tr></table>",
                "<div hidden><h3>Uh oh!</h3><p>There was an error while loading.</p></div>",
                "</main>",
                "<footer><p>Site footer</p></footer>"
            );

            let nav = rpc_raw(
                mcp_port,
                "tools/call",
                json!({ "name": "browser_navigate", "arguments": { "url": page } }),
            )
            .await;
            assert_ne!(nav["isError"], json!(true));

            let full = rpc_raw(
                mcp_port,
                "tools/call",
                json!({ "name": "browser_markdown", "arguments": {} }),
            )
            .await;
            assert_ne!(full["isError"], json!(true));
            let full_text = full["content"][0]["text"].as_str().unwrap();
            assert!(full_text.contains("# v5 KernelSU"), "{full_text}");
            assert!(full_text.contains("Flash `boot_a` via fastboot."), "{full_text}");
            assert!(full_text.contains("| File | Size |\n| boot.img | 64 MB |"), "{full_text}");
            assert!(!full_text.contains("Mega Menu"), "{full_text}");
            assert!(!full_text.contains("Enterprise"), "{full_text}");
            assert!(!full_text.contains("signed in with another tab"), "{full_text}");
            assert!(!full_text.contains("There was an error while loading"), "{full_text}");

            let main_only = rpc_raw(
                mcp_port,
                "tools/call",
                json!({ "name": "browser_markdown", "arguments": { "selector": "main#release" } }),
            )
            .await;
            assert_ne!(main_only["isError"], json!(true));
            let main_text = main_only["content"][0]["text"].as_str().unwrap();
            assert!(main_text.contains("# v5 KernelSU"), "{main_text}");
            assert!(!main_text.contains("Products"), "{main_text}");
            assert!(!main_text.contains("Site footer"), "{main_text}");

            let missing = rpc_raw(
                mcp_port,
                "tools/call",
                json!({ "name": "browser_markdown", "arguments": { "selector": "#missing" } }),
            )
            .await;
            assert_eq!(missing["isError"], json!(true));

            rpc_raw(
                mcp_port,
                "tools/call",
                json!({ "name": "browser_close", "arguments": {} }),
            )
            .await;
            server.abort();
        })
        .await;
}
