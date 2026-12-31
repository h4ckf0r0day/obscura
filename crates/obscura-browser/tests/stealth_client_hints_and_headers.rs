#![cfg(feature = "stealth")]

use std::io::{Read, Write};
use std::sync::Arc;

use obscura_browser::{BrowserContext, Page};
use obscura_net::StealthPlatform;

#[tokio::test(flavor = "current_thread")]
async fn page_stealth_client_forwards_accept_language_and_suppresses_non_chromium_client_hints() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut req = Vec::new();
        let mut buf = [0u8; 4096];
        while !req.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = Read::read(&mut socket, &mut buf).unwrap();
            assert!(n > 0);
            req.extend_from_slice(&buf[..n]);
        }
        let body = "<!doctype html><html><body>ok</body></html>";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        Write::write_all(&mut socket, resp.as_bytes()).unwrap();
        String::from_utf8(req).unwrap()
    });

    let safari_ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.3 Safari/605.1.15";
    let custom_lang = "fr-FR,fr;q=0.9";

    let mut ctx = BrowserContext::with_storage_and_network(
        String::from("stealth-non-chromium-ctx"),
        None,
        true,
        Some(safari_ua.to_string()),
        None,
        true,
    );
    ctx.stealth_platform = StealthPlatform::MacOS;
    ctx.http_client.set_accept_language(custom_lang).await;

    let mut page = Page::new(String::from("stealth-non-chromium-page"), Arc::new(ctx));
    page.navigate(&url).await.expect("stealth navigate");
    let wire = server.join().unwrap().to_ascii_lowercase();
    assert!(
        !wire.contains("sec-ch-ua"),
        "non-Chromium UA on stealth Page must emit zero sec-ch-ua* headers: {wire}"
    );
    assert!(
        wire.contains(&format!("accept-language: {}", custom_lang.to_ascii_lowercase())),
        "{wire}"
    );
    assert_eq!(wire.matches("\r\naccept-language:").count(), 1, "{wire}");
    assert_eq!(wire.matches("\r\nuser-agent:").count(), 1, "{wire}");
}
