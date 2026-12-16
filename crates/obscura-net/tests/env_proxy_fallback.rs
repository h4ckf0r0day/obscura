//! A dead proxy in the environment must not take every fetch down with it.
//!
//! reqwest installs the environment proxy matcher on `Client::build()`, so a
//! stale `HTTP_PROXY` (a rotated port, a stopped local proxy) hijacks every
//! request. The client retries the request directly when the proxy refuses the
//! connection. The origin fixture must live on a non-loopback address: reqwest
//! exempts loopback destinations from the environment proxy, which would make a
//! 127.0.0.1 fixture pass even with a dead proxy.

use std::net::{TcpListener, UdpSocket};

use obscura_net::{CookieJar, ObscuraHttpClient};
use std::sync::Arc;

/// The address this host routes out of, without sending a packet.
fn lan_ip() -> std::net::IpAddr {
    let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
    socket.connect("192.0.2.1:9").unwrap();
    socket.local_addr().unwrap().ip()
}

/// A port nothing listens on: bind one, keep the number, drop the listener.
fn dead_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

#[tokio::test]
async fn a_dead_environment_proxy_falls_back_to_a_direct_connection() {
    let origin = TcpListener::bind((lan_ip(), 0)).unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let fixture = std::thread::spawn(move || {
        let (mut stream, _) = origin.accept().unwrap();
        let mut request = [0u8; 4096];
        use std::io::{Read, Write};
        let _ = stream.read(&mut request).unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .unwrap();
    });

    // Isolate the proxy environment: a developer shell or CI may carry more
    // than the one variable this test is about.
    for name in [
        "http_proxy", "HTTP_PROXY", "https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY",
        "no_proxy", "NO_PROXY",
    ] {
        std::env::remove_var(name);
    }
    std::env::set_var("HTTP_PROXY", format!("http://127.0.0.1:{}", dead_port()));

    let url = url::Url::parse(&format!("http://{origin_addr}/")).unwrap();
    let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.fetch(&url),
    )
    .await
    .expect("fetch must not wait on the dead proxy")
    .expect("a refused proxy connection must fall back to a direct request");

    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"ok");
    fixture.join().unwrap();
}
