#![cfg(feature = "video")]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

static CROSS_MEDIA: Mutex<String> = Mutex::new(String::new());

#[cfg(feature = "mp4")]
#[path = "video_cross.rs"]
mod video_cross;

#[cfg(not(feature = "audio"))]
const CLIP: &[u8] = include_bytes!("../../obscura-render/tests/clip.webm");

#[cfg(feature = "audio")]
const CLIP: &[u8] = include_bytes!("../../obscura-render/tests/sync.webm");

fn fixture_origin() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut clips = 0;
        while clips < 3 && Instant::now() < deadline {
            let (mut stream, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let path = request.split_whitespace().nth(1).unwrap_or("/");
            let mut header = String::new();
            while reader.read_line(&mut header).unwrap() > 0 && header != "\r\n" {
                header.clear();
            }
            let (mime, body) = if let Some((mime, body)) = hls_fixture(path) {
                (mime, body.to_vec())
            } else if cfg!(feature = "mp4") && path == "/clip.mp4" {
                clips += 1;
                ("video/mp4", include_bytes!("../../obscura-render/tests/clip.mp4").to_vec())
            } else if cfg!(feature = "mp4") && path == "/video.mp4" {
                clips += 1;
                ("video/mp4", include_bytes!("../../obscura-render/tests/video.mp4").to_vec())
            } else if cfg!(feature = "mp4") && path == "/audio.mp4" {
                clips += 1;
                ("audio/mp4", include_bytes!("../../obscura-render/tests/audio.mp4").to_vec())
            } else if path == "/clip.webm" {
                clips += 1;
                ("video/webm", CLIP.to_vec())
            } else if path == "/video.webm" {
                clips += 1;
                ("video/webm", include_bytes!("../../obscura-render/tests/clusters.webm").to_vec())
            } else if path == "/opus.webm" {
                clips += 1;
                ("audio/webm", include_bytes!("../../obscura-render/tests/opus.webm").to_vec())
            } else {
                let pause_at = if path == "/first" { 0.0 } else { 0.8 };
                let html = if path == "/cross" || path == "/cross-anon" {
                    let src = CROSS_MEDIA.lock().unwrap().clone();
                    let crossorigin = if path.ends_with("anon") { " crossorigin=\"anonymous\"" } else { "" };
                    format!("<!doctype html><video src=\"{src}\"{crossorigin} muted></video><script>document.querySelector('video').play().catch(error => window.playbackError = String(error));</script>")
                } else if path == "/mp4" {
                    page(pause_at).replace("/clip.webm", "/clip.mp4")
                } else if path == "/mp4-seek-end" {
                    r#"<!doctype html><video src="/clip.mp4" muted></video>
<script>
const video = document.querySelector("video");
video.addEventListener("seeked", () => { window.seeked = true; });
video.play().then(() => {
    video.pause();
    video.currentTime = video.duration - 0.05;
}).catch(error => window.playbackError = String(error));
</script>"#.to_owned()
                } else if path == "/mse-mp4" {
                    fragmented_mp4_page().to_owned()
                } else if cfg!(feature = "media-source") && path.starts_with("/mse") {
                    media_source_page(path == "/mse-split")
                } else {
                    page(pause_at)
                };
                ("text/html", html.into_bytes())
            };
            write!(stream,
                "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()).unwrap();
            let _ = stream.write_all(&body);
        }
    });
    address
}

fn page(pause_at: f64) -> String {
    format!(r#"<!doctype html>
        <style>body{{margin:0;background:white}}video{{display:block;width:64px;height:48px}}</style>
        <video src="/clip.webm" muted></video>
        <script>
          const video = document.querySelector('video');
          video.addEventListener('timeupdate', () => {{
            if (video.currentTime >= {pause_at}) video.pause();
          }});
          video.play().then(() => {{
            if ({pause_at} === 0) video.pause();
          }}).catch(error => window.playbackError = String(error));
        </script>"#)
}

#[test]
fn webm_playback_advances_and_paints_different_frames() {
    let (first_time, first) = capture_pair("/first", "/later");
    assert_eq!(first_time, 0.0);
    assert!(first);
}

#[cfg(feature = "media-source")]
#[test]
fn media_source_decodes_appended_webm_and_paints_it() {
    let (first_time, different) = capture_pair("/first", "/mse");
    assert_eq!(first_time, 0.0);
    assert!(different);
}

#[cfg(all(feature = "media-source", feature = "audio"))]
#[test]
fn media_source_plays_separate_vp9_and_opus_buffers() {
    let (first_time, different) = capture_pair("/first", "/mse-split");
    assert_eq!(first_time, 0.0);
    assert!(different);
}

fn capture_pair(first_path: &str, later_path: &str) -> (f64, bool) {
    let address = fixture_origin();
    let directory = std::env::temp_dir().join(format!("obscura-video-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let capture = |name: &str| {
        let png = directory.join(format!("{}.png", name.trim_start_matches('/')));
        let output = Command::new(env!("CARGO_BIN_EXE_obscura"))
            .args(["fetch", &format!("http://{address}{name}"), "--allow-private-network",
                "--quiet", "--wait", "2", "--timeout", "8", "--screenshot"])
            .arg(&png)
            .args(["--eval", r#"(() => {
                const v = document.querySelector('video');
                return { time: v.currentTime, width: v.videoWidth, duration: v.duration,
                    height: v.videoHeight, paused: v.paused, muted: v.muted,
                    codecs: v.canPlayType('video/webm; codecs="vp9, opus"'), error: window.playbackError,
                    mediaSource: window.mediaSourceResult };
            })()"#])
            .env("OBSCURA_SHOT_W", "64")
            .env("OBSCURA_SHOT_H", "48")
            .env("NO_PROXY", "127.0.0.1")
            .output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let state = &report["evaluation"];
        assert!(state["error"].is_null(), "{state}");
        assert_eq!(state["width"], 64, "{state}");
        assert_eq!(state["height"], 48, "{state}");
        assert_eq!(state["paused"], true, "{state}");
        assert_eq!(state["muted"], true, "{state}");
        assert_eq!(state["codecs"], if cfg!(feature = "audio") { "maybe" } else { "" });
        assert!((state["duration"].as_f64().unwrap() - 2.0).abs() <= 0.01, "{state}");
        if name.starts_with("/mse") {
            let split = name == "/mse-split";
            assert_eq!(state["mediaSource"], serde_json::json!({
                "readyState": "ended", "updates": if split { 4 } else { 2 },
                "blockedWhileUpdating": true, "aborted": true, "buffers": if split { 2 } else { 1 },
                "startedBeforeEos": true, "seeked": true, "ranges": true
            }), "{state}");
        }
        let pixels = image::open(png).unwrap().to_rgb8();
        assert!(pixels.pixels().any(|pixel| pixel.0 != [255, 255, 255]));
        (state["time"].as_f64().unwrap(), pixels)
    };

    let (first_time, first) = capture(first_path);
    let (later_time, later) = capture(later_path);
    std::fs::remove_dir_all(directory).unwrap();
    assert!(later_time >= 0.8);
    (first_time, first != later)
}

fn media_source_page(split: bool) -> String {
    r#"<!doctype html>
<style>body{margin:0;background:white}video{display:block;width:64px;height:48px}</style>
<video muted></video>
<script>
const video = document.querySelector('video');
const source = new MediaSource();
const url = URL.createObjectURL(source);
let updates = 0;
let blockedWhileUpdating = false;
let aborted = false;
video.addEventListener('timeupdate', () => {
  if (video.currentTime >= 0.8) video.pause();
});
source.onsourceopen = async () => {
  try {
    URL.revokeObjectURL(url);
    const split = SPLIT;
    const profile = 'video/webm; codecs="vp09.00.51.08.01.01.01.01.00"';
    if (!MediaSource.isTypeSupported(profile + '; width=640; height=360')) throw new Error('Missing VP9 profile 0');
    if (MediaSource.isTypeSupported(profile + '; width=8192')) throw new Error('Accepted oversized VP9');
    if (MediaSource.isTypeSupported('video/webm; codecs="vp09.02.51.10"')) throw new Error('Accepted 10-bit VP9');
    const codecs = 'video/webm; codecs="vp9, opus"';
    const buffer = source.addSourceBuffer(!split && MediaSource.isTypeSupported(codecs) ? codecs : 'video/webm; codecs="vp9"');
    buffer.onabort = () => aborted = true;
    const abortedAppend = new Promise(resolve => buffer.addEventListener('updateend', resolve, {once:true}));
    buffer.appendBuffer(Uint8Array.of(0xff));
    buffer.abort();
    await abortedAppend;
    const bytes = new Uint8Array(await (await fetch(split ? '/video.webm' : '/clip.webm')).arrayBuffer());
    const clusterAt = (byte, i) => byte === 0x1f && bytes[i+1] === 0x43
      && bytes[i+2] === 0xb6 && bytes[i+3] === 0x75;
    const boundary = bytes.findIndex(clusterAt);
    if (boundary <= 0) throw new Error('Missing first WebM cluster');
    const append = async (buffer, data) => {
      const end = new Promise(resolve => buffer.addEventListener('updateend', resolve, {once:true}));
      const input = data.slice();
      buffer.appendBuffer(input);
      input.fill(0);
      if (!buffer.updating) throw new Error('Expected asynchronous append');
      if (!updates) {
        try { source.endOfStream(); }
        catch (error) { blockedWhileUpdating = error.name === 'InvalidStateError'; }
      }
      await end;
      updates++;
    };
    if (split) {
      const audioType = 'audio/webm; codecs="opus"; channels=2';
      if (MediaSource.isTypeSupported('audio/webm; codecs="opus"; channels=6')) throw new Error('Accepted unsupported Opus channels');
      if (!MediaSource.isTypeSupported(audioType)) throw new Error('Missing Opus support');
      const audio = source.addSourceBuffer(audioType);
      try {
        source.addSourceBuffer(audioType);
        throw new Error('Accepted a duplicate audio buffer');
      } catch (error) {
        if (error.name !== 'QuotaExceededError') throw error;
      }
      source.removeSourceBuffer(audio);
      try {
        audio.appendBuffer(Uint8Array.of(0));
        throw new Error('Accepted data in a removed buffer');
      } catch (error) {
        if (error.name !== 'InvalidStateError') throw error;
      }
      const replacement = source.addSourceBuffer(audioType);
      await append(replacement, new Uint8Array(await (await fetch('/opus.webm')).arrayBuffer()));
    }
    const initial = video.buffered;
    if (!(initial instanceof TimeRanges) || initial.length || video.seekable.length) {
      throw new Error('Expected empty ranges before video data');
    }
    try { initial.end(0); throw new Error('Expected an invalid index'); }
    catch (error) { if (error.name !== 'IndexSizeError') throw error; }
    const available = new Promise(resolve => video.addEventListener('loadeddata', resolve, {once:true}));
    await append(buffer, bytes.subarray(0, boundary));
    if (buffer.buffered.length) throw new Error('Initialization bytes produced a range');
    const midpoint = split ? bytes.findIndex((byte, i) => i > boundary && clusterAt(byte, i)) : bytes.length;
    if (midpoint <= boundary) throw new Error('Missing next WebM cluster');
    await append(buffer, bytes.subarray(boundary, midpoint));
    const firstRanges = buffer.buffered;
    if (firstRanges.length !== 1 || firstRanges.start(0) > 0.02 || firstRanges.end(0) < 0.2
        || !video.seekable.length || video.seekable.end(0) > firstRanges.end(0) || initial.length) {
      throw new Error('Unexpected initial media ranges');
    }
    await available;
    const progressed = new Promise(resolve => {
      const check = () => {
        if (video.currentTime < 0.2) return;
        video.removeEventListener('timeupdate', check);
        video.pause();
        resolve();
      };
      video.addEventListener('timeupdate', check);
    });
    await video.play();
    await progressed;
    const startedBeforeEos = video.currentTime >= 0.2 && source.readyState === 'open';
    if (split) await append(buffer, bytes.subarray(midpoint));
    if (split && (buffer.buffered.end(0) <= firstRanges.end(0) || video.buffered.end(0) <= 1.5)) {
      throw new Error('The later clusters did not extend the retained range');
    }
    source.endOfStream();
    const sought = new Promise(resolve => video.addEventListener('seeked', resolve, {once:true}));
    video.currentTime = 0.4;
    await sought;
    const seeked = video.currentTime >= 0.4 && !video.seeking;
    await video.play();
    window.mediaSourceResult = {readyState: source.readyState, updates, blockedWhileUpdating, aborted,
      buffers: source.activeSourceBuffers.length, startedBeforeEos, seeked, ranges: true};
  } catch(error) {
    window.playbackError = String(error);
  }
};
video.src = url;
</script>"#.replace("SPLIT", if split { "true" } else { "false" })
}


#[cfg(feature = "mp4")]
#[test]
fn plays_h264_mp4_through_the_cli() {
    check_mp4_page("/mp4");
}

#[cfg(feature = "mp4")]
#[test]
fn seeks_between_the_last_mp4_frame_and_end() {
    let state = probe_video("/mp4-seek-end", r#"(() => {
        const video = document.querySelector("video");
        return { time: video.currentTime, duration: video.duration, width: video.videoWidth,
            seeked: window.seeked, error: video.error, playbackError: window.playbackError };
    })()"#);
    assert!(state["error"].is_null() && state["playbackError"].is_null(), "{state}");
    assert_eq!(state["seeked"], true, "{state}");
    assert_eq!(state["width"], 64, "{state}");
    assert_eq!(state["duration"], 2.0, "{state}");
    assert_eq!(state["time"], 1.95, "{state}");
}

#[cfg(all(feature = "mp4", feature = "media-source"))]
#[test]
fn plays_fragmented_mp4_before_end_of_stream() {
    check_mp4_page("/mse-mp4");
}

#[cfg(feature = "mp4")]
fn check_mp4_page(path: &str) {
    let address = fixture_origin();
    let output = Command::new(env!("CARGO_BIN_EXE_obscura"))
        .args(["fetch", &format!("http://{address}{path}"), "--allow-private-network",
            "--quiet", "--wait", "2", "--timeout", "8", "--eval", r#"(() => {
                const v = document.querySelector('video');
                return { time: v.currentTime, width: v.videoWidth, error: v.error,
                    playbackError: window.playbackError, openAtPlayback: window.openAtPlayback, ranges: window.mp4Ranges,
                    support: v.canPlayType('video/mp4; codecs="avc1.64001f, mp4a.40.2"') };
            })()"#])
        .env("NO_PROXY", "127.0.0.1")
        .output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let state = report.get("evaluation").unwrap_or(&report);
    assert!(state["error"].is_null() && state["playbackError"].is_null(), "{state}");
    assert_eq!(state["width"], 64, "{state}");
    assert_eq!(state["support"], "maybe", "{state}");
    assert!(state["time"].as_f64().unwrap() >= 0.4, "{state}");
    if path == "/mse-mp4" {
        assert_eq!(state["openAtPlayback"], true, "{state}");
        assert_eq!(state["ranges"], true, "{state}");
    }
}

fn fragmented_mp4_page() -> &'static str {
    r#"<!doctype html><video muted></video>
<script>
const video = document.querySelector('video');
const source = new MediaSource();
source.onsourceopen = async () => {
  try {
    const videoTrack = source.addSourceBuffer('video/mp4; codecs="avc1.64001f"');
    const audioTrack = source.addSourceBuffer('audio/mp4; codecs="mp4a.40.2"');
    const append = async (buffer, data) => {
      const updated = new Promise(resolve => buffer.addEventListener('updateend', resolve, {once: true}));
      buffer.appendBuffer(data);
      await updated;
    };
    const read = async path => new Uint8Array(await (await fetch(path)).arrayBuffer());
    const bytes = await read('/video.mp4');
    const box = new DataView(bytes.buffer);
    let fragments = 0;
    let boundary = 0;
    while (boundary + 8 <= bytes.length) {
      const size = box.getUint32(boundary);
      if (size < 8) throw new Error('Invalid fixture box');
      if (box.getUint32(boundary + 4) === 0x6d6f6f66 && ++fragments === 2) break;
      boundary += size;
    }
    if (fragments !== 2) throw new Error('Missing second fragment');
    await append(audioTrack, await read('/audio.mp4'));
    const old = videoTrack.buffered;
    if (old.length || video.buffered.length) throw new Error('Expected empty video ranges');
    await append(videoTrack, bytes.subarray(0, boundary - 1));
    if (videoTrack.buffered.length) throw new Error('Incomplete mdat produced a range');
    await append(videoTrack, bytes.subarray(boundary - 1, boundary));
    const first = videoTrack.buffered;
    if (old.length || first.length !== 1 || !audioTrack.buffered.length
        || !video.buffered.length || first.end(0) !== video.seekable.end(0)) {
      throw new Error('Unexpected first fragment ranges');
    }
    await video.play();
    await new Promise(resolve => {
      const listener = () => {
        if (video.currentTime < 0.4) return;
        video.removeEventListener('timeupdate', listener);
        resolve();
      };
      video.addEventListener('timeupdate', listener);
    });
    window.openAtPlayback = source.readyState === 'open';
    await append(videoTrack, bytes.subarray(boundary));
    if (videoTrack.buffered.end(0) <= first.end(0)
        || video.buffered.end(0) > audioTrack.buffered.end(0)) {
      throw new Error('The second fragment did not extend the common range');
    }
    window.mp4Ranges = true;
    source.endOfStream();
  } catch (error) { window.playbackError = String(error); }
};
video.src = URL.createObjectURL(source);
</script>"#
}


fn hls_fixture(path: &str) -> Option<(&'static str, &'static [u8])> {
    if !cfg!(all(feature = "mp4", feature = "media-source")) {
        return None;
    }
    let playlist = "application/vnd.apple.mpegurl";
    Some(match path {
        "/hls/master.m3u8" => (playlist, include_bytes!("../../obscura-render/tests/hls/master.m3u8")),
        "/hls/media" => (playlist, include_bytes!("../../obscura-render/tests/hls/media.m3u8")),
        "/hls/init.mp4" => ("video/mp4", include_bytes!("../../obscura-render/tests/hls/init.mp4")),
        "/hls/playlist0.m4s" => ("video/mp4", include_bytes!("../../obscura-render/tests/hls/playlist0.m4s")),
        "/hls/playlist1.m4s" => ("video/mp4", include_bytes!("../../obscura-render/tests/hls/playlist1.m4s")),
        "/hls/encrypted.m3u8" => (playlist, b"#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key\"\n"),
        "/hls/encrypted" => ("text/html", br#"<!doctype html><video src="/hls/encrypted.m3u8"></video>
<script>
document.querySelector('video').play().then(() => window.encrypted = {accepted:true},
  error => window.encrypted = {accepted:false, name:error.name});
</script>"#),
        "/hls/page" => ("text/html", br#"<!doctype html><video src="/hls/master.m3u8" muted></video>
<script>
const v = document.querySelector('video');
let requested = false;
v.addEventListener('timeupdate', () => {
  if (!requested && v.currentTime >= 0.8) {
    requested = true;
    v.currentTime = 0.4;
  }
});
v.addEventListener('seeked', () => window.seekTime = v.currentTime);
v.play().catch(error => window.playError = String(error));
</script>"#),
        _ => return None,
    })
}

#[cfg(all(feature = "mp4", feature = "media-source"))]
#[test]
fn plays_native_hls_vod_and_seeks() {
    let state = probe_video("/hls/page", r#"(() => {
        const v = document.querySelector('video');
        const state = {src: v.currentSrc && new URL(v.currentSrc).pathname, ended: v.ended, width: v.videoWidth,
            duration: v.duration, seek: window.seekTime, error: window.playError ?? v.error,
            buffered: v.buffered.length, support: v.canPlayType('application/vnd.apple.mpegurl')};
        v.removeAttribute('src');
        return {...state, detached: !v.currentSrc && Number.isNaN(v.duration) && !v.buffered.length};
    })()"#);
    assert_eq!(state["src"], "/hls/master.m3u8", "{state}");
    assert_eq!(state["width"], 64, "{state}");
    assert_eq!(state["duration"], 2.0, "{state}");
    assert_eq!(state["support"], "maybe", "{state}");
    assert_eq!(state["ended"], true, "{state}");
    assert!(state["error"].is_null(), "{state}");
    assert!((0.4..=0.61).contains(&state["seek"].as_f64().unwrap()), "{state}");
    assert_eq!(state["buffered"], 1, "{state}");
    assert_eq!(state["detached"], true, "{state}");
}

#[cfg(all(feature = "mp4", feature = "media-source"))]
#[test]
fn rejects_encrypted_native_hls() {
    let state = probe_video("/hls/encrypted", "window.encrypted");
    assert_eq!(state["accepted"], false, "{state}");
    assert_eq!(state["name"], "NotSupportedError", "{state}");
}

#[cfg(feature = "mp4")]
fn probe_video(path: &str, script: &str) -> serde_json::Value {
    let address = fixture_origin();
    let output = Command::new(env!("CARGO_BIN_EXE_obscura"))
        .args(["fetch", &format!("http://{address}{path}"), "--allow-private-network",
            "--quiet", "--wait", "3", "--timeout", "8", "--eval", script])
        .env("NO_PROXY", "127.0.0.1")
        .output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}
