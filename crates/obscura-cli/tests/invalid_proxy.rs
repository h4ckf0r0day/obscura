use std::process::Command;

#[test]
fn invalid_proxy_fails_closed_at_cli_entry_without_panic_or_credential_leak() {
    let output = Command::new(env!("CARGO_BIN_EXE_obscura"))
        .args([
            "--proxy",
            "http://alice:supersecretpass@:badport",
            "fetch",
            "https://example.com",
            "--quiet",
        ])
        .output()
        .expect("run obscura with invalid proxy");

    assert!(!output.status.success(), "invalid proxy must exit non-zero");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panicked"), "must not panic: {stderr}");
    assert!(
        !stderr.contains("supersecretpass"),
        "must not leak proxy password: {stderr}"
    );
    assert!(
        stderr.contains("Invalid --proxy") || stderr.contains("Invalid proxy URL"),
        "expected invalid proxy diagnostic: {stderr}"
    );
}
