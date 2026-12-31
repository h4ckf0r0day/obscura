use std::sync::Arc;

use obscura_net::{CookieJar, ObscuraHttpClient};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

async fn read_wire_request(socket: &mut tokio::net::TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = socket.read(&mut chunk).await.unwrap();
        assert!(n > 0, "unexpected EOF while reading wire request");
        buf.extend_from_slice(&chunk[..n]);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[tokio::test]
async fn custom_accept_and_accept_encoding_apply_with_host_first_wire_order() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let mut wires = Vec::new();
        for _ in 0..2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            wires.push(read_wire_request(&mut socket).await);
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                )
                .await
                .unwrap();
            socket.shutdown().await.unwrap();
        }
        wires
    });

    let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
    let custom_accept = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
    let custom_encoding = "gzip, deflate, br";
    client
        .set_custom_accept(Some(custom_accept.to_string()))
        .await;
    client
        .set_custom_accept_encoding(Some(custom_encoding.to_string()))
        .await;

    let url = Url::parse(&format!("http://{addr}/page")).unwrap();
    let resp = client.fetch(&url).await.unwrap();
    assert_eq!(resp.status, 200);

    // Clearing overrides restores default navigation Accept.
    client.set_custom_accept(None).await;
    client.set_custom_accept_encoding(None).await;
    let resp2 = client.fetch(&url).await.unwrap();
    assert_eq!(resp2.status, 200);

    let wires = server.await.unwrap();
    let wire1 = wires[0].to_ascii_lowercase();
    assert!(
        wire1.contains(&format!("accept: {}", custom_accept.to_ascii_lowercase())),
        "expected custom Accept on wire: {wire1}"
    );
    assert!(
        wire1.contains(&format!("accept-encoding: {custom_encoding}")),
        "expected custom Accept-Encoding on wire: {wire1}"
    );
    let host_pos = wire1.find("\r\nhost:").expect("Host header missing");
    let ua_pos = wire1.find("\r\nuser-agent:").expect("User-Agent header missing");
    assert!(
        host_pos < ua_pos,
        "Host must precede User-Agent in HTTP/1.1 wire order: {wire1}"
    );
    let enc_pos = wire1
        .find("\r\naccept-encoding:")
        .expect("Accept-Encoding header missing");
    let lang_pos = wire1
        .find("\r\naccept-language:")
        .expect("Accept-Language header missing");
    assert!(
        enc_pos < lang_pos,
        "Accept-Encoding must precede Accept-Language on wire: {wire1}"
    );

    let wire2 = wires[1].to_ascii_lowercase();
    assert!(
        !wire2.contains(&format!("accept: {}", custom_accept.to_ascii_lowercase())),
        "clearing custom_accept should restore default Accept: {wire2}"
    );
}
