mod common;

use std::io::ErrorKind;
use std::process::Command;

const OBSCURA: &str = env!("CARGO_BIN_EXE_obscura");
const PAGE: &str =
    "<!doctype html><html><head><title>spki-ok</title></head><body><p>spki-ok</p></body></html>";

#[test]
fn cli_flag_ignores_certificate_errors_for_matching_spki() {
    let fixture = common::spawn_https_fixture(PAGE);
    let url = format!("https://127.0.0.1:{}/", fixture.port);
    let output = Command::new(OBSCURA)
        .args([
            "--ignore-certificate-errors-spki-list",
            &fixture.leaf_spki,
            "--allow-private-network",
            "fetch",
            &url,
            "--dump",
            "text",
            "--quiet",
        ])
        .env_remove("OBSCURA_IGNORE_CERTIFICATE_ERRORS_SPKI_LIST")
        .output()
        .expect("run obscura fetch");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("spki-ok"),
        "stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[cfg(feature = "stealth")]
#[test]
fn cli_flag_ignores_certificate_errors_with_stealth_transport() {
    let fixture = common::spawn_https_fixture(PAGE);
    let url = format!("https://127.0.0.1:{}/", fixture.port);
    let output = Command::new(OBSCURA)
        .args([
            "--stealth",
            "--ignore-certificate-errors-spki-list",
            &fixture.leaf_spki,
            "--allow-private-network",
            "fetch",
            &url,
            "--dump",
            "text",
            "--quiet",
        ])
        .env_remove("OBSCURA_IGNORE_CERTIFICATE_ERRORS_SPKI_LIST")
        .output()
        .expect("run obscura fetch with stealth");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("spki-ok"),
        "stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn env_var_ignores_certificate_errors_for_matching_spki_in_original_dump() {
    let fixture = common::spawn_https_fixture(PAGE);
    let url = format!("https://127.0.0.1:{}/", fixture.port);
    let output = Command::new(OBSCURA)
        .args([
            "--allow-private-network",
            "fetch",
            &url,
            "--dump",
            "original",
            "--quiet",
        ])
        .env(
            "OBSCURA_IGNORE_CERTIFICATE_ERRORS_SPKI_LIST",
            &fixture.leaf_spki,
        )
        .output()
        .expect("run obscura fetch --dump original");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), PAGE);
}

#[test]
fn invalid_spki_list_is_rejected_before_network() {
    let origin = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    origin.set_nonblocking(true).unwrap();
    let url = format!("http://{}/", origin.local_addr().unwrap());
    let output = Command::new(OBSCURA)
        .args([
            "--ignore-certificate-errors-spki-list",
            "not-base64!",
            "--allow-private-network",
            "fetch",
            &url,
            "--dump",
            "text",
            "--quiet",
        ])
        .env_remove("OBSCURA_IGNORE_CERTIFICATE_ERRORS_SPKI_LIST")
        .output()
        .expect("run obscura with invalid SPKI list");
    assert!(!output.status.success(), "invalid SPKI list must exit non-zero");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("invalid --ignore-certificate-errors-spki-list"),
        "expected SPKI diagnostic: {stderr}"
    );
    assert_eq!(origin.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}
