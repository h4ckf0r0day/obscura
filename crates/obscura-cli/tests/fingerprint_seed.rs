use std::path::Path;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::process::Command;

const SEED: &str = "OBSCURA_FINGERPRINT_SEED";
const PROBE_PAGE: &str = r#"<body><script>
    {
        const read = win => [
            win.navigator.hardwareConcurrency, win.navigator.deviceMemory,
            win.screen.width, win.screen.height, new win.AudioContext().baseLatency,
        ];
        const frame = document.createElement('iframe');
        document.body.append(frame);
        const workerSource = 'postMessage([navigator.hardwareConcurrency, navigator.deviceMemory])';
        const url = URL.createObjectURL(new Blob([workerSource]));
        const worker = new Worker(url);
        worker.onmessage = event => {
            worker.terminate();
            URL.revokeObjectURL(url);
            window.seedProbe = {page: read(window), frame: read(frame.contentWindow), worker: event.data};
        };
    }
</script>"#;

async fn probe(seed: Option<&str>, url: &str, expression: &str) -> (Value, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_obscura"));
    if cfg!(feature = "stealth") {
        command.arg("--stealth");
    }
    command
        .env_remove(SEED)
        .env_remove("OBSCURA_ROTATE_PROFILE")
        .env("OBSCURA_PROFILE", "0")
        .env("RUST_LOG", "warn")
        .args([
            "--allow-private-network",
            "fetch",
            url,
            "--timeout",
            "5",
            "--quiet",
            "--eval",
            expression,
        ]);
    if let Some(seed) = seed {
        command.env(SEED, seed);
    }
    let output = command.output().await.unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "probe failed: {stderr}\n{stdout}");
    let value = serde_json::from_str(&stdout)
        .unwrap_or_else(|err| panic!("probe did not return JSON ({err}): {stderr}\n{stdout}"));
    (value, stderr.into_owned())
}

#[tokio::test]
async fn fingerprint_seed_matches_across_processes_frames_and_workers() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    // A worker needs a non-opaque origin to initialize its storage APIs.
    let server = tokio::spawn(async move {
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{PROBE_PAGE}",
            PROBE_PAGE.len()
        );
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            assert_ne!(stream.read(&mut request).await.unwrap(), 0);
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let (a, _) = probe(Some("0"), &url, "window.seedProbe").await;
    let (b, _) = probe(Some("0"), &url, "window.seedProbe").await;
    assert_eq!(a, b);
    assert_eq!(a["page"], a["frame"]);
    assert_eq!(
        a["worker"].as_array().unwrap(),
        &a["page"].as_array().unwrap()[..2]
    );
    assert!(a["page"][4].as_f64().unwrap() > 0.0);

    let (other, _) = probe(Some("4294967295"), &url, "window.seedProbe").await;
    server.abort();
    assert_ne!(a["page"], other["page"]);
    assert!(other["page"].is_array());
}

#[tokio::test]
async fn fingerprint_seed_never_indexes_past_the_screen_pool() {
    // This seed and the screen salt produce the maximum 32-bit hash.
    let (screen, _) = probe(
        Some("2594132974"),
        "data:text/html,<body>",
        "[screen.width, screen.height]",
    )
    .await;
    assert_eq!(screen, serde_json::json!([3840, 2160]));
}

#[tokio::test]
async fn invalid_fingerprint_seed_warns_and_preserves_randomization() {
    let expression = "new AudioContext().baseLatency";
    let url = "data:text/html,<body>";
    let (invalid, stderr) = probe(Some("4294967296"), url, expression).await;
    assert!(
        stderr.contains("Ignoring invalid OBSCURA_FINGERPRINT_SEED"),
        "{stderr}"
    );
    let (unset, stderr) = probe(None, url, expression).await;
    assert!(!stderr.contains(SEED), "{stderr}");
    let (again, _) = probe(None, url, expression).await;
    assert!(invalid.is_number() && unset.is_number() && again.is_number());
    assert!(invalid != unset || unset != again);
}

async fn identity_command(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_obscura"))
        .env("OBSCURA_IDENTITIES_DIR", root)
        .env("OBSCURA_FINGERPRINT_SEED", "123")
        .env("OBSCURA_PROFILE", "0")
        .env_remove("OBSCURA_PROXY")
        .env_remove("OBSCURA_TEST_IDENTITY_MISSING_PROXY_PASSWORD")
        .args(args)
        .output()
        .await
        .unwrap()
}

fn output_json(output: std::process::Output) -> Value {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|err| panic!("{err}: {}", String::from_utf8_lossy(&output.stdout)))
}

#[tokio::test]
async fn named_identity_reuses_platform_and_seed_in_fetch_and_scrape_workers() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    for (name, seed) in [("alpha", "0"), ("beta", "4294967295")] {
        let add = identity_command(
            root,
            &["identity", "add", name, "--platform", "macos", "--stealth", "--fingerprint-seed", seed],
        )
        .await;
        assert!(add.status.success(), "{}", String::from_utf8_lossy(&add.stderr));
    }

    let url = "data:text/html,<title>Identity</title>";
    let expr = "[navigator.platform, screen.width, new AudioContext().baseLatency]";
    let fetch = |name| async move {
        output_json(identity_command(
            root,
            &["--identity", name, "fetch", url, "--quiet", "--eval", expr],
        ).await)
    };
    let alpha = fetch("alpha").await;
    assert_eq!(alpha, fetch("alpha").await);
    assert_ne!(alpha, fetch("beta").await);
    if cfg!(feature = "stealth") {
        assert_eq!(alpha[0], "MacIntel");
        let overridden = output_json(identity_command(
            root,
            &["--identity", "alpha", "fetch", url, "--quiet", "--eval", expr, "--platform", "linux"],
        ).await);
        assert_eq!(overridden[0], "Linux x86_64");
        assert_eq!(overridden[1], alpha[1]);
        assert_eq!(overridden[2], alpha[2]);
    }
    let results = output_json(identity_command(
        root,
        &["--identity", "alpha", "scrape", url, url, "--concurrency", "2", "--quiet", "--eval", expr],
    ).await);
    let workers = results["results"].as_array().unwrap();
    assert_eq!(workers.len(), 2);
    for result in workers {
        assert_eq!(result["eval"], alpha, "{result}");
    }
}

#[tokio::test]
#[cfg(feature = "stealth")]
async fn android_fits_desktop_documents_and_respects_device_width() {
    let root = tempfile::tempdir().unwrap();
    for (url, width) in [
        ("data:text/html,<body>Desktop</body>", 980),
        ("data:text/html,<meta name=viewport content='width=device-width'><body>Mobile</body>", 412),
    ] {
        let result = output_json(identity_command(root.path(), &[
            "--stealth", "--platform", "android", "fetch", url, "--quiet", "--eval",
            "[Math.round(innerWidth), Math.round(visualViewport.width*visualViewport.scale), screen.width, outerWidth]",
        ]).await);
        assert_eq!(result, serde_json::json!([width, 412, 412, 412]), "{url}");
    }
}

#[tokio::test]
async fn saved_android_platform_reaches_scrape_workers_and_frames() {
    let root = tempfile::tempdir().unwrap();
    let add = identity_command(root.path(), &[
        "identity", "add", "phone", "--platform", "android", "--stealth",
    ]).await;
    assert!(add.status.success(), "{}", String::from_utf8_lossy(&add.stderr));
    let url = "data:text/html,<body></body>";
    let expr = r#"(() => {
        const frame = document.body.appendChild(document.createElement('iframe'));
        return [window, frame.contentWindow].map(w =>
            [w.navigator.userAgentData.platform, w.navigator.userAgentData.mobile,
             w.navigator.maxTouchPoints, w.matchMedia('(pointer: coarse)').matches,
             w.devicePixelRatio, w.screen.orientation.type]);
    })()"#;
    let result = output_json(identity_command(root.path(), &[
        "--identity", "phone", "scrape", url, url, "--concurrency", "2", "--quiet", "--eval", expr,
    ]).await);
    let pages = result["results"].as_array().unwrap();
    assert_eq!(pages.len(), 2);
    let expected = if cfg!(feature = "stealth") {
        serde_json::json!(["Android", true, 1, true, 2.625, "portrait-primary"])
    } else {
        serde_json::json!(["Windows", false, 0, false, 1, "landscape-primary"])
    };
    for page in pages {
        assert_eq!(page["eval"], serde_json::json!([expected, expected]), "{page}");
    }
}

#[tokio::test]
async fn identity_proxy_errors_redact_credentials_and_explicit_proxy_wins() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let add = identity_command(
        root,
        &["identity", "add", "alpha", "--proxy",
            "http://example-secret-user:example-secret-pass${OBSCURA_TEST_IDENTITY_MISSING_PROXY_PASSWORD}@localhost:1"],
    ).await;
    assert!(add.status.success(), "{}", String::from_utf8_lossy(&add.stderr));
    let shown = output_json(identity_command(root, &["identity", "show", "alpha"]).await);
    assert_eq!(shown["proxy"], "http://***@localhost:1");

    let url = "data:text/html,<title>Identity</title>";
    let rejected = identity_command(root, &["--identity", "alpha", "fetch", url]).await;
    assert!(!rejected.status.success());
    let stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(stderr.contains("OBSCURA_TEST_IDENTITY_MISSING_PROXY_PASSWORD"));
    assert!(!stderr.contains("example-secret"), "{stderr}");

    let overridden = output_json(identity_command(
        root,
        &["--identity", "alpha", "--proxy", "http://localhost:1", "fetch", url,
            "--quiet", "--eval", "[document.title]"],
    ).await);
    assert_eq!(overridden, serde_json::json!(["Identity"]));
}
