//! `Browser.getVersion` and `/json/version` report the User-Agent the pages
//! use: in stealth mode the `--user-agent` override or the `--platform`
//! identity, outside it the fixed default.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use obscura_cdp::domains::browser::DEFAULT_BROWSER_USER_AGENT;
use obscura_net::StealthPlatform;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::{connect_async, tungstenite::Message};

async fn reported_user_agents(
    stealth: bool,
    user_agent: Option<&str>,
    platform: StealthPlatform,
) -> (String, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let user_agent = user_agent.map(str::to_string);
    tokio::task::LocalSet::new()
        .run_until(async move {
            let server = tokio::task::spawn_local(async move {
                obscura_cdp::start_with_serve_options_and_limit(
                    port, "127.0.0.1", None, stealth, user_agent, false, None, false, 4, platform,
                )
                .await
                .unwrap();
            });
            let endpoint = format!("ws://127.0.0.1:{port}/devtools/browser");
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            let (mut ws, _) = loop {
                match connect_async(&endpoint).await {
                    Ok(connection) => break connection,
                    Err(error) => {
                        assert!(tokio::time::Instant::now() < deadline, "server did not start: {error}");
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }
            };
            ws.send(Message::Text(
                json!({"id": 1, "method": "Browser.getVersion"}).to_string().into(),
            ))
            .await
            .unwrap();
            let cdp_ua = loop {
                let frame = tokio::time::timeout(Duration::from_secs(5), ws.next())
                    .await
                    .expect("timed out waiting for Browser.getVersion")
                    .expect("connection closed")
                    .unwrap();
                let Message::Text(text) = frame else { continue };
                let reply: Value = serde_json::from_str(&text).unwrap();
                if reply["id"].as_u64() == Some(1) {
                    break reply["result"]["userAgent"].as_str().unwrap().to_string();
                }
            };
            ws.close(None).await.unwrap();

            let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            sock.write_all(
                format!("GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes(),
            )
            .await
            .unwrap();
            let mut raw = String::new();
            tokio::time::timeout(Duration::from_secs(5), sock.read_to_string(&mut raw))
                .await
                .expect("timed out reading /json/version")
                .unwrap();
            let body = raw.split_once("\r\n\r\n").expect("http response").1;
            let version: Value = serde_json::from_str(body).unwrap();
            let http_ua = version["User-Agent"].as_str().unwrap().to_string();

            server.abort();
            (cdp_ua, http_ua)
        })
        .await
}

#[tokio::test(flavor = "current_thread")]
async fn non_stealth_reports_the_default_user_agent() {
    let (cdp, http) = reported_user_agents(false, None, StealthPlatform::Windows).await;
    assert_eq!(cdp, DEFAULT_BROWSER_USER_AGENT);
    assert_eq!(http, DEFAULT_BROWSER_USER_AGENT);
}

#[tokio::test(flavor = "current_thread")]
async fn stealth_reports_the_platform_identity_user_agent() {
    for platform in [StealthPlatform::Windows, StealthPlatform::MacOS, StealthPlatform::Linux] {
        let expected = if cfg!(feature = "stealth") {
            platform.user_agent()
        } else {
            DEFAULT_BROWSER_USER_AGENT
        };
        let (cdp, http) = reported_user_agents(true, None, platform).await;
        assert_eq!(cdp, expected, "Browser.getVersion for {platform:?}");
        assert_eq!(http, expected, "/json/version for {platform:?}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn stealth_reports_the_user_agent_override() {
    let custom = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Custom/1";
    let expected = if cfg!(feature = "stealth") { custom } else { DEFAULT_BROWSER_USER_AGENT };
    let (cdp, http) = reported_user_agents(true, Some(custom), StealthPlatform::Windows).await;
    assert_eq!(cdp, expected);
    assert_eq!(http, expected);
}
