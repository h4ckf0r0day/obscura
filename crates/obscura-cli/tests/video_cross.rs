use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::Duration;

use super::{probe_video, CROSS_MEDIA};

fn redirect_host() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else { break };
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut header = String::new();
            while reader.read_line(&mut header).unwrap() > 0 && header != "\r\n" {
                header.clear();
            }
            let path = request.split_whitespace().nth(1).unwrap_or("/");
            if path.starts_with("/redir") {
                write!(stream, "HTTP/1.1 302 Found\r\nLocation: http://{address}/clip.mp4\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            } else {
                let body = include_bytes!("../../obscura-render/tests/clip.mp4");
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                let _ = stream.write_all(body);
            }
        }
    });
    format!("http://{address}/redir")
}

fn play_state(path: &str) -> serde_json::Value {
    *CROSS_MEDIA.lock().unwrap() = redirect_host();
    probe_video(path, r#"(() => {
        const video = document.querySelector('video');
        return { width: video.videoWidth, error: video.error, playbackError: window.playbackError };
    })()"#)
}

#[test]
fn plays_mp4_after_a_cross_origin_redirect_without_cors_headers() {
    let state = play_state("/cross");
    assert!(state["error"].is_null() && state["playbackError"].is_null(), "{state}");
    assert_eq!(state["width"], 64, "{state}");
}

#[test]
fn anonymous_crossorigin_still_blocks_a_redirect_without_cors_headers() {
    let state = play_state("/cross-anon");
    let playback_error = state["playbackError"].as_str().unwrap_or("");
    assert!(playback_error.contains("CORS error"), "{state}");
    assert_eq!(state["width"], 0, "{state}");
}
