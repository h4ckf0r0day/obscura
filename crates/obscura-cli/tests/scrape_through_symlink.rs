//! `scrape` must find `obscura-worker` when `obscura` is started through a
//! symlink, as with `ln -s /opt/obscura/obscura ~/.local/bin/obscura`.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;

fn serve_one_page() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let body = "<html><head><title>through-symlink</title></head><body>ok</body></html>";
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        }
    });
    url
}

#[test]
fn scrape_finds_worker_when_started_through_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("obscura");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_obscura"), &link).unwrap();

    let url = serve_one_page();
    let output = Command::new(&link)
        .args(["--allow-private-network", "scrape", &url, "-e", "document.title", "-q", "--timeout", "30"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stderr.contains("Worker binary not found"), "worker not found through symlink: {stderr}");
    assert!(output.status.success(), "scrape failed: {stderr}");
    assert!(stdout.contains("through-symlink"), "unexpected output: {stdout}");
}
