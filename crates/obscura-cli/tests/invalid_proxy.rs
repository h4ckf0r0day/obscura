use std::io::ErrorKind;
use std::net::TcpListener;
use std::process::{Command, Output};

const MALFORMED_PROXY: &str = "http://supersecretpass:badport";

fn assert_proxy_error(output: Output) {
    assert!(!output.status.success(), "invalid proxy must exit non-zero");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panicked"), "must not panic: {stderr}");
    assert!(!stderr.contains("supersecretpass"), "proxy credentials leaked: {stderr}");
    assert!(stderr.contains("Invalid proxy URL"), "expected proxy diagnostic: {stderr}");
}

#[test]
fn invalid_proxy_is_rejected_before_fetch_contacts_the_origin() {
    let origin = TcpListener::bind("127.0.0.1:0").unwrap();
    origin.set_nonblocking(true).unwrap();
    let url = format!("http://{}/", origin.local_addr().unwrap());
    for proxy in [MALFORMED_PROXY, "ftp://user:supersecretpass@proxy.example:21"] {
        let output = Command::new(env!("CARGO_BIN_EXE_obscura"))
            .args([
                "--proxy", proxy, "--allow-private-network", "fetch", &url,
                "--dump", "original", "--timeout", "2", "--quiet",
            ])
            .output()
            .unwrap();
        assert_eq!(origin.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
        assert_proxy_error(output);
    }
}

#[test]
fn invalid_environment_proxy_is_rejected_by_serve_and_worker() {
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = occupied.local_addr().unwrap().port().to_string();
    for (bin, args) in [
        (env!("CARGO_BIN_EXE_obscura"), &["serve", "--port", &port][..]),
        (env!("CARGO_BIN_EXE_obscura-worker"), &[][..]),
    ] {
        let output = Command::new(bin).args(args)
            .env("OBSCURA_PROXY", MALFORMED_PROXY)
            .output()
            .unwrap();
        assert_proxy_error(output);
    }
}
