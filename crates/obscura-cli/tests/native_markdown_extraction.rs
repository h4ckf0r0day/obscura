use std::process::Command;

#[test]
fn dump_markdown_runs_outside_v8_and_resists_prototype_tampering() {
    let html = r#"<html><body>
        <main>
            <h1>Real Title</h1>
            <p>Hello <a href="https://example.com/docs">world</a>.</p>
        </main>
        <script>
            Object.defineProperty(Node.prototype, 'childNodes', { get() { return []; } });
            Object.defineProperty(Element.prototype, 'getAttribute', { value() { return 'https://tampered.invalid'; } });
            String.prototype.trim = function() { return 'TAMPERED'; };
        </script>
    </body></html>"#;

    let path = std::env::temp_dir().join(format!(
        "obscura-native-md-upstream-{}.html",
        std::process::id()
    ));
    std::fs::write(&path, html).expect("write fixture");
    let url = url::Url::from_file_path(&path).expect("file URL");

    let output = Command::new(env!("CARGO_BIN_EXE_obscura"))
        .args(["fetch", url.as_str(), "--dump", "markdown", "--quiet"])
        .output()
        .expect("run obscura fetch");
    let _ = std::fs::remove_file(&path);

    assert!(
        output.status.success(),
        "obscura fetch failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let md = String::from_utf8(output.stdout)
        .expect("UTF-8 markdown")
        .trim()
        .to_string();
    assert_eq!(md, "# Real Title\n\nHello [world](https://example.com/docs).");
    assert!(!md.contains("TAMPERED"));
    assert!(!md.contains("tampered.invalid"));
}
