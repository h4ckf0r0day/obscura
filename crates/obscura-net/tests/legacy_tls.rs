//! A server that only accepts TLS 1.2 with CBC cipher suites fails the
//! rustls handshake outright, so the default transport cannot fetch it at
//! all (issue #769). With the `legacy-tls` feature the client retries a
//! bodyless GET/HEAD once through a native-tls transport. badssl's CBC
//! endpoint is the portable reproduction the issue uses.

#![cfg(feature = "legacy-tls")]

use obscura_net::ObscuraHttpClient;
use url::Url;

#[tokio::test]
async fn bodyless_get_retries_via_legacy_tls_on_a_cbc_only_server() {
    let client = ObscuraHttpClient::new();
    let response = client
        .fetch(&Url::parse("https://cbc.badssl.com/").unwrap())
        .await
        .expect("the legacy TLS transport must reach a CBC-only server");
    assert!(
        (200..300).contains(&response.status),
        "status {}",
        response.status
    );
}
