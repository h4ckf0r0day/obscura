use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;

const WS_PATH: &str = "/devtools/browser";

#[derive(Deserialize)]
struct Ready {
    pid: u32,
    host: String,
    port: u16,
    websocket_path: String,
}

struct Server {
    child: Child,
    dir: PathBuf,
}

impl Server {
    fn spawn() -> Self {
        Self::spawn_with_args(&[])
    }

    fn spawn_with_args(args: &[&str]) -> Self {
        let dir = temp_dir();
        std::fs::create_dir(&dir).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_obscura"))
            .args([
                "serve",
                "--host",
                "127.0.0.1",
                "--port",
                "0",
                "--workers",
                "1",
                "--max-connections",
                "1",
            ])
            .args(args)
            .arg("--ready-file")
            .arg(dir.join("ready.json"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self { child, dir }
    }

    fn wait_ready(&mut self) -> Ready {
        let path = self.dir.join("ready.json");
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Ok(bytes) = std::fs::read(&path) {
                return serde_json::from_slice(&bytes).unwrap();
            }
            assert!(
                self.child.try_wait().unwrap().is_none(),
                "server exited before publishing readiness"
            );
            assert!(Instant::now() < deadline, "server did not become ready");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn temp_dir() -> PathBuf {
    std::env::temp_dir().join(format!(
        "obscura-ready-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn discovery(port: u16) -> String {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        stream,
        "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
fn ephemeral_servers_publish_distinct_usable_ports() {
    let mut first = Server::spawn();
    let mut second = Server::spawn();
    let first_ready = first.wait_ready();
    let second_ready = second.wait_ready();

    for (server, ready) in [(&first, &first_ready), (&second, &second_ready)] {
        assert_eq!(ready.pid, server.child.id());
        assert_eq!(ready.host, "127.0.0.1");
        assert_ne!(ready.port, 0);
        assert_eq!(ready.websocket_path, WS_PATH);
        #[cfg(unix)]
        assert_eq!(
            std::fs::metadata(server.dir.join("ready.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert!(
            discovery(ready.port).contains(&format!("ws://127.0.0.1:{}{}", ready.port, WS_PATH)),
            "discovery must advertise the actual bound port"
        );
    }
    assert_ne!(first_ready.port, second_ready.port);
}

#[test]
fn unwritable_ready_path_fails_startup() {
    let missing_parent = temp_dir().join("missing").join("ready.json");
    let status = Command::new(env!("CARGO_BIN_EXE_obscura"))
        .args(["serve", "--port", "0", "--ready-file"])
        .arg(&missing_parent)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(!status.success());
    assert!(!Path::new(&missing_parent).exists());
}

#[test]
fn ready_file_rejects_multiple_workers() {
    let ready_file = temp_dir().join("ready.json");
    let output = Command::new(env!("CARGO_BIN_EXE_obscura"))
        .args(["serve", "--port", "0", "--workers", "2", "--ready-file"])
        .arg(&ready_file)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--ready-file"));
}

#[tokio::test]
async fn cached_scripts_execute_on_new_pages_and_after_restart() {
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{json, Value};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    use tokio_tungstenite::{connect_async, tungstenite::Message};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let scripts = Arc::new(AtomicUsize::new(0));
    let calls = scripts.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = String::new();
            let mut reader = tokio::io::BufReader::new(&mut stream);
            while !request.ends_with("\r\n\r\n")
                && reader.read_line(&mut request).await.unwrap() > 0
            {}
            if request.is_empty() {
                continue;
            }
            let (headers, body) = if request.starts_with("GET /app.js?v=1 ") {
                calls.fetch_add(1, Ordering::SeqCst);
                (
                    "Content-Type: text/javascript\r\nCache-Control: public, max-age=60",
                    "document.title = 'executed';",
                )
            } else {
                ("Content-Type: text/html\r\nCache-Control: no-store\r\nSet-Cookie: id=1; Path=/",
                 "<title>initial</title><script src='/app.js?v=1'></script>")
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\n{headers}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    });

    let profile = tempfile::tempdir().unwrap();
    for restart in [false, true] {
        let mut server = Server::spawn_with_args(&[
            "--allow-private-network",
            "--cache-scripts",
            "--storage-dir",
            profile.path().to_str().unwrap(),
        ]);
        let port = server.wait_ready().port;
        let (mut ws, _) = connect_async(format!("ws://127.0.0.1:{port}{WS_PATH}"))
            .await
            .unwrap();
        let mut id = 0u64;
        let mut call = async |session: &Value, method: &str, params: Value| {
            id += 1;
            let request = json!({"method":method, "params":params, "id":id, "sessionId":session});
            ws.send(Message::Text(request.to_string().into()))
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let Message::Text(text) = ws.next().await.unwrap().unwrap() else {
                        continue;
                    };
                    let reply: Value = serde_json::from_str(&text).unwrap();
                    if reply["id"] == id {
                        assert!(reply.get("error").is_none(), "{reply}");
                        break reply["result"].clone();
                    }
                }
            })
            .await
            .expect(method)
        };
        let target = call(
            &Value::Null,
            "Target.createTarget",
            json!({"url":"about:blank"}),
        )
        .await;
        let attached = call(
            &Value::Null,
            "Target.attachToTarget",
            json!({"targetId":target["targetId"], "flatten":true}),
        )
        .await;
        let session = &attached["sessionId"];
        for path in ["one", "two"] {
            call(
                session,
                "Page.navigate",
                json!({"url":format!("{origin}/{path}")}),
            )
            .await;
            let value = call(
                session,
                "Runtime.evaluate",
                json!({"expression":"document.title", "returnByValue":true}),
            )
            .await;
            assert_eq!(value["result"]["value"], "executed");
            assert_eq!(scripts.load(Ordering::SeqCst), 1);
        }
        if restart {
            call(
                session,
                "Network.setCacheDisabled",
                json!({"cacheDisabled":true}),
            )
            .await;
            call(
                session,
                "Page.navigate",
                json!({"url":format!("{origin}/bypass")}),
            )
            .await;
            assert_eq!(scripts.load(Ordering::SeqCst), 2);
        }
        ws.close(None).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !profile.path().join("classic-scripts-v1.json").exists() {
            assert!(Instant::now() < deadline, "missing profile snapshot");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
