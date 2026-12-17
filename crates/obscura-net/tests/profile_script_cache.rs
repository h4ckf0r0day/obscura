//! Network-level contract for a single persistent browser profile.
use obscura_net::{CookieJar, ObscuraHttpClient, ResourceRequest, ResourceType};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use url::Url;

async fn fixture(policy: &'static str) -> (Url, Arc<AtomicUsize>) {
    serve(policy, false).await
}

async fn serve(policy: &'static str, truncate_first: bool) -> (Url, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!(
        "http://{}/app.js?v=1",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = [0; 4096];
            if stream.read(&mut request).await.unwrap_or_default() == 0 {
                continue;
            }
            let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
            let body = format!("window.loaded={n};");
            let size = body.len() + usize::from(truncate_first && n == 1);
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\n\
                {policy}Content-Length: {size}\r\nConnection: close\r\n\r\n{body}"
            );
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    (url, count)
}

fn client(dir: &Path) -> ObscuraHttpClient {
    let client = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
    client
        .enable_profile_script_cache(dir, Default::default())
        .unwrap();
    client
}

async fn get(c: &ObscuraHttpClient, url: &Url, page: &str) -> obscura_net::Response {
    let request = ResourceRequest::subresource(ResourceType::Script, &url.join(page).unwrap());
    c.fetch_resource_with_callbacks(url, request, None)
        .await
        .unwrap()
}

#[tokio::test]
async fn persistent_scripts_are_private_to_the_profile_and_keep_no_cookie_headers() {
    let (url, count) =
        fixture("Cache-Control: public, max-age=3600\r\nVary: Accept-Encoding\r\n").await;
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let c = client(a.path());
    let session = |c: &ObscuraHttpClient, value: &str| {
        c.cookie_jar
            .set_cookie(&format!("session={value}; Path=/; HttpOnly"), &url);
    };
    c.cookie_jar.set_cookie("theme=light; Path=/", &url);
    session(&c, "fixture-secret");
    let first = get(&c, &url, "/first").await;
    let next = get(&c, &url, "/second").await;
    assert_eq!(next.body, first.body);
    assert_eq!(next.content_type(), first.content_type());
    assert!(next.header("set-cookie").is_none());
    c.save_profile_script_cache().unwrap();
    drop(c);
    let path = a.path().join("classic-scripts-v1.json");
    let stored = std::fs::read_to_string(&path).unwrap();
    assert!(!stored.contains("fixture-secret") && !stored.contains("127.0.0.1"));
    std::fs::copy(&path, b.path().join("classic-scripts-v1.json")).unwrap();
    let again = client(a.path());
    session(&again, "fixture-secret");
    again.cookie_jar.set_cookie("theme=light; Path=/", &url);
    assert_eq!(get(&again, &url, "/third").await.body, first.body);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let different = client(b.path());
    session(&different, "fixture-secret");
    different.cookie_jar.set_cookie("theme=light; Path=/", &url);
    assert_ne!(get(&different, &url, "/first").await.body, first.body);
    session(&again, "other");
    assert_ne!(get(&again, &url, "/first").await.body, first.body);
    session(&again, "fixture-secret");
    assert_eq!(get(&again, &url, "/first").await.body, first.body);
    let mut changed = url.clone();
    changed.set_query(Some("v=2"));
    assert_ne!(get(&again, &changed, "/first").await.body, first.body);
    assert_eq!(count.load(Ordering::SeqCst), 4);
    std::fs::write(&path, "broken").unwrap();
    let repaired = client(a.path());
    assert_ne!(get(&repaired, &url, "/first").await.body, first.body);
    repaired.save_profile_script_cache().unwrap();
    assert_eq!(
        get(&client(a.path()), &url, "/second").await.text(),
        "window.loaded=5;"
    );
    assert_eq!(count.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn persistent_scripts_miss_on_unsafe_or_stale_response_policies() {
    for policy in [
        "Cache-Control: custom=\"x, public, max-age=3600, y\"\r\n",
        "Cache-Control: max-age=3600\r\n",
        "Cache-Control: public, private, max-age=3600\r\n",
        "Cache-Control: public, max-age=3600, max-age=30\r\n",
        "Cache-Control: public\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n",
        "Cache-Control: public, max-age=3600\r\nDate: Wed, 21 Oct 2015 07:28:00 GMT\r\n",
        "Cache-Control: public, max-age=3600\r\nSet-Cookie: changed=1\r\n",
        "Cache-Control: public, max-age=3600\r\nCache-Control: no-store\r\n",
        "Cache-Control: public, max-age=3600\r\nVary: *\r\n",
        "Cache-Control: public, max-age=3600\r\nContent-Range: bytes 0-5/10\r\n",
        "Cache-Control: private, max-age=3600\r\n",
        "Cache-Control: public, max-age=3600, no-store\r\n",
        "Cache-Control: public, max-age=3600, no-cache\r\n",
        "Cache-Control: public, max-age=20\r\nAge: 99\r\n",
        "Cache-Control: public, max-age=3600\r\nVary: Cookie\r\n",
        "Cache-Control: public, max-age=3600\r\nVary: Referer\r\n",
    ] {
        let (url, count) = fixture(policy).await;
        let dir = tempfile::tempdir().unwrap();
        let c = client(dir.path());
        get(&c, &url, "/first").await;
        get(&c, &url, "/first").await;
        c.save_profile_script_cache().unwrap();
        get(&client(dir.path()), &url, "/other").await;
        assert_eq!(count.load(Ordering::SeqCst), 3, "{policy}");
    }
}

#[tokio::test]
async fn persistent_scripts_skip_cross_origin_and_explicit_authorization() {
    let (url, count) = fixture("Cache-Control: public, max-age=3600\r\n").await;
    let dir = tempfile::tempdir().unwrap();
    let c = client(dir.path());
    get(&c, &url, "/first").await;
    get(&c, &url, "http://other.example.test/other").await;
    c.set_extra_headers(HashMap::from([(
        "Authorization".into(),
        "Bearer fixture".into(),
    )]))
    .await;
    get(&c, &url, "/first").await;
    assert_eq!(count.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn persistent_scripts_expire_at_the_original_deadline_after_restart() {
    let (url, count) = fixture("Cache-Control: public, max-age=1\r\n").await;
    let dir = tempfile::tempdir().unwrap();
    let c = client(dir.path());
    get(&c, &url, "/first").await;
    c.save_profile_script_cache().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(
        get(&client(dir.path()), &url, "/first").await.text(),
        "window.loaded=2;"
    );
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn incomplete_responses_and_caller_limits_cannot_be_bypassed() {
    let (url, count) = serve("Cache-Control: public, max-age=3600\r\n", true).await;
    let dir = tempfile::tempdir().unwrap();
    let c = client(dir.path());
    let mut request =
        ResourceRequest::subresource(ResourceType::Script, &url.join("/page").unwrap());
    assert!(c
        .fetch_resource_with_callbacks(&url, request.clone(), None)
        .await
        .is_err());
    c.save_profile_script_cache().unwrap();
    assert!(!dir.path().join("classic-scripts-v1.json").exists());
    assert_eq!(get(&c, &url, "/other").await.text(), "window.loaded=2;");
    request.max_response_bytes = 4;
    assert!(c
        .fetch_resource_with_callbacks(&url, request, None)
        .await
        .is_err());
    assert_eq!(count.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn disabling_the_cache_also_bypasses_the_anonymous_memory_cache() {
    let (url, count) = fixture("Cache-Control: public, max-age=3600\r\n").await;
    let dir = tempfile::tempdir().unwrap();
    let c = client(dir.path());
    c.set_script_cache_disabled(true);
    get(&c, &url, "/same").await;
    get(&c, &url, "/same").await;
    assert_eq!(count.load(Ordering::SeqCst), 2);
    c.set_script_cache_disabled(false);
    get(&c, &url, "/same").await;
    get(&c, &url, "/same").await;
    assert_eq!(count.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn duplicate_cold_loads_share_only_cacheable_responses() {
    for (policy, expected) in [
        ("Cache-Control: public, max-age=60\r\n", 1),
        ("Cache-Control: private, max-age=60\r\n", 2),
    ] {
        let (url, count) = fixture(policy).await;
        let dir = tempfile::tempdir().unwrap();
        let c = client(dir.path());
        let (a, b) = tokio::join!(get(&c, &url, "/one"), get(&c, &url, "/one"));
        assert_eq!(count.load(Ordering::SeqCst), expected);
        assert_eq!(a.body == b.body, expected == 1);
    }
}
