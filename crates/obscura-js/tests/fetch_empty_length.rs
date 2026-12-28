//! Inspect the actual HTTP/1.1 framing, including each hop of a redirect.

use std::sync::Arc;
use std::time::Duration;

use obscura_js::runtime::ObscuraJsRuntime;
use obscura_net::{CookieJar, ObscuraHttpClient};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

async fn serve(listener: TcpListener, requests: &[(&str, Option<&str>)]) {
    for &(request, body) in requests {
        let (socket, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(socket);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        assert_eq!(line.trim_end(), format!("{request} HTTP/1.1"));
        let mut lengths = Vec::new();
        loop {
            line.clear();
            assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (name, value) = line.split_once(':').unwrap();
            assert!(!name.eq_ignore_ascii_case("transfer-encoding"), "{request}");
            if name.eq_ignore_ascii_case("content-length") {
                lengths.push(value.trim().parse::<usize>().unwrap());
            }
        }
        assert_eq!(lengths, body.map(str::len).as_slice(), "{request}");
        if let Some(body) = body {
            let mut bytes = vec![0; body.len()];
            stream.read_exact(&mut bytes).await.unwrap();
            assert_eq!(bytes, body.as_bytes(), "{request}");
        }
        let status = match request {
            "POST /see-other" => "303 See Other\r\nLocation: /after-303",
            "POST /keep-method" => "307 Temporary Redirect\r\nLocation: /after-307",
            _ => "200 OK",
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn fetch_frames_empty_post_and_put_per_hop_without_triggering_preflight() {
    let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.set_url(&format!("http://{}/page", local.local_addr().unwrap()));
    runtime.set_http_client(Arc::new(ObscuraHttpClient::with_full_options(
        Arc::new(CookieJar::new()), None, true,
    )));
    runtime.run_page_init();
    let source = format!(r#"(async () => {{
        const post = {{method: 'POST'}};
        await fetch('/omitted', post);
        await fetch('/empty', {{method: 'POST', body: ''}});
        await fetch('/put', {{method: 'PUT'}});
        await fetch('/utf8', {{method: 'POST', body: 'π😀'}});
        await fetch('/get');
        await fetch('/see-other', post);
        await fetch('/keep-method', post);
        return (await fetch('http://{}/simple', post)).status;
    }})()"#, other.local_addr().unwrap());
    let requests = [
        ("POST /omitted", Some("")),
        ("POST /empty", Some("")),
        ("PUT /put", Some("")),
        ("POST /utf8", Some("π😀")),
        ("GET /get", None),
        ("POST /see-other", Some("")),
        ("GET /after-303", None),
        ("POST /keep-method", Some("")),
        ("POST /after-307", Some("")),
    ];
    tokio::time::timeout(Duration::from_secs(10), async {
        let (result, (), ()) = tokio::join!(
            runtime.evaluate_for_cdp(&source, true, true),
            serve(local, &requests),
            serve(other, &[("POST /simple", Some(""))]),
        );
        assert_eq!(result.unwrap().value.and_then(|v| v.as_f64()), Some(200.0));
    }).await.expect("local fetch did not complete");
}
