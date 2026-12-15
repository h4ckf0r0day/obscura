//! BrowserBuilder network settings: extra trust anchors, and an explicit
//! private-network decision that wins over the process environment.

use obscura::{Browser, RootCertificate};

/// Mint a throwaway CA plus a 127.0.0.1 leaf it signed, and serve one canned
/// HTTPS response with the leaf. Returns the port and the CA certificate PEM.
async fn https_fixture() -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut ca_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();

    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let leaf_params = rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
    let leaf_cert = leaf_params.signed_by(&leaf_key, &ca_cert, &ca_key).unwrap();

    let certs = vec![tokio_rustls::rustls::pki_types::CertificateDer::from(
        leaf_cert.der().to_vec(),
    )];
    let key = tokio_rustls::rustls::pki_types::PrivateKeyDer::Pkcs8(
        tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
    );
    let config = tokio_rustls::rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(stream).await else {
                    return; // Handshake rejection is the point of one test.
                };
                let mut buf = [0u8; 1024];
                let _ = tls.read(&mut buf).await;
                let body = "<html><body>builder root ok</body></html>";
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = tls.write_all(response.as_bytes()).await;
                let _ = tls.shutdown().await;
            });
        }
    });

    (port, ca_cert.pem())
}

/// A plain HTTP server on loopback, so reaching it only depends on the SSRF
/// policy.
async fn http_fixture() -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let body = "<html><body>plain ok</body></html>";
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    port
}

#[tokio::test]
async fn builder_trusts_an_extra_root_certificate() {
    let (port, ca_pem) = https_fixture().await;
    let browser = Browser::builder()
        .allow_private_network(true)
        .root_certificate(RootCertificate::pem(ca_pem))
        .build()
        .expect("browser");
    let mut page = browser.new_page().await.expect("page");
    page.goto(&format!("https://127.0.0.1:{port}/"))
        .await
        .expect("a root supplied through the builder must be trusted");
    assert!(page.content().contains("builder root ok"));
}

#[tokio::test]
async fn private_ca_is_rejected_without_an_extra_root() {
    let (port, _ca_pem) = https_fixture().await;
    let browser = Browser::builder()
        .allow_private_network(true)
        .build()
        .expect("browser");
    let mut page = browser.new_page().await.expect("page");
    page.goto(&format!("https://127.0.0.1:{port}/"))
        .await
        .expect_err("an unknown CA must be rejected");
}

#[tokio::test]
async fn explicit_private_network_denial_overrides_environment() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let port = http_fixture().await;
    let browser = Browser::builder()
        .allow_private_network(false)
        .build()
        .expect("browser");
    let mut page = browser.new_page().await.expect("page");
    let result = page.goto(&format!("http://127.0.0.1:{port}/")).await;
    std::env::remove_var("OBSCURA_ALLOW_PRIVATE_NETWORK");
    let error = result.expect_err("an explicit denial must win over the env opt-in");
    assert!(error.to_string().contains("private"), "{error}");
}
