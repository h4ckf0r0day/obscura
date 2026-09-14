use std::process::{Command, Stdio};

fn run_worker(platform: &str) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_obscura-worker"))
        .env("OBSCURA_STEALTH_PLATFORM", platform)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn obscura-worker");
    // Closing stdin ends a worker that started normally.
    drop(child.stdin.take());
    child.wait_with_output().expect("wait obscura-worker")
}

#[test]
fn invalid_stealth_platform_env_is_an_error() {
    let output = run_worker("freebsd");
    assert!(!output.status.success(), "worker must exit non-zero");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("OBSCURA_STEALTH_PLATFORM") && stderr.contains("freebsd"),
        "stderr must name the variable and value: {stderr}"
    );
}

#[test]
fn empty_stealth_platform_env_falls_back_to_the_host() {
    let output = run_worker("  ");
    assert!(output.status.success(), "empty value must not fail: {output:?}");
}
