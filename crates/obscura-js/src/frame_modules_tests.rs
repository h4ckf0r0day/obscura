use std::collections::HashMap;
use std::sync::Arc;

use obscura_dom::parse_html;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::frame::FrameRealm;
use crate::runtime::ObscuraJsRuntime;

async fn spawn_module_server(
    routes: HashMap<&'static str, (&'static str, &'static str)>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let routes = Arc::new(routes);
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let routes = Arc::clone(&routes);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, content_type, body) = match routes.get(path) {
                    Some((ct, b)) => ("200 OK", *ct, *b),
                    None => ("404 Not Found", "text/plain", "not found"),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

fn make_runtime_with_http(url: &str, html: &str) -> ObscuraJsRuntime {
    let jar = Arc::new(obscura_net::CookieJar::new());
    let client = Arc::new(obscura_net::ObscuraHttpClient::with_full_options(
        jar, None, true,
    ));
    let mut rt = ObscuraJsRuntime::with_base_url(url);
    rt.set_http_client(client);
    rt.set_dom(parse_html(html));
    rt.set_url(url);
    rt.run_page_init();
    rt
}

#[tokio::test(flavor = "current_thread")]
async fn child_frame_executes_modules_importmap_dynamic_import_meta_and_preserves_isolation() {
    let mut routes = HashMap::new();
    routes.insert(
        "/app/dep.js",
        (
            "application/javascript",
            "globalThis.__depInitCount = (globalThis.__depInitCount || 0) + 1;\n\
             export const token = { id: 'singleton' };\n\
             export const depVal = 'dep-ok';\n\
             export const depMeta = import.meta.url;\n",
        ),
    );
    routes.insert(
        "/vendor/mapped.js",
        (
            "application/javascript",
            "export const mapped = 'mapped-ok';\n\
             export const mappedMeta = import.meta.url;\n",
        ),
    );
    routes.insert(
        "/app/subchunk.js",
        (
            "application/javascript",
            "export const sub = 'subchunk-ok';\n",
        ),
    );
    routes.insert(
        "/app/chunk.js",
        (
            "application/javascript",
            "import { sub } from './subchunk.js';\n\
             export const chunkVal = 'chunk+' + sub;\n\
             export const chunkMeta = import.meta.url;\n",
        ),
    );
    routes.insert(
        "/app/entry.js",
        (
            "application/javascript",
            "import { depVal, token, depMeta } from './dep.js';\n\
             import { mapped, mappedMeta } from 'pkg/mapped.js';\n\
             const dynDep = await import('./dep.js');\n\
             const chunk = await import('./chunk.js');\n\
             globalThis.__order.push('mod-ext');\n\
             globalThis.__childOnly = 'isolated';\n\
             globalThis.__results = {\n\
               depVal,\n\
               mapped,\n\
               chunkVal: chunk.chunkVal,\n\
               singletonSame: dynDep.token === token,\n\
               depInitCount: globalThis.__depInitCount,\n\
               entryMeta: import.meta.url,\n\
               depMeta,\n\
               mappedMeta,\n\
               chunkMeta: chunk.chunkMeta,\n\
               parentSecretSeen: typeof globalThis.__parentSecret,\n\
             };\n",
        ),
    );
    let base = spawn_module_server(routes).await;

    let mut parent = make_runtime_with_http(
        "https://parent.example/",
        "<!doctype html><html><body><div id='p'>parent</div></body></html>",
    );
    parent
        .execute_script("parent-init", "globalThis.__parentSecret = 'top-secret';")
        .unwrap();

    let frame_url = format!("{base}/app/frame.html");
    let frame_html = format!(
        r#"<!doctype html><html><head>
        <script type="importmap">{{"imports":{{"pkg/":"{base}/vendor/"}}}}</script>
        <script>globalThis.__order = ['classic-sync'];</script>
        <script defer src="{base}/app/deferred.js"></script>
        <script type="module" src="./entry.js"></script>
        <script type="module">
          import {{ depVal }} from './dep.js';
          globalThis.__order.push('mod-inline');
          globalThis.__inlineResult = {{ depVal, meta: import.meta.url }};
        </script>
        </head><body></body></html>"#
    );

    let frame = FrameRealm::new(&mut parent, 1, 0, &frame_url, &frame_html).unwrap();
    let deferred_url = format!("{base}/app/deferred.js");
    let problems = frame
        .run_document_scripts_async(&mut parent, |url| {
            if url == deferred_url {
                Some("globalThis.__order.push('classic-defer');".to_string())
            } else {
                None
            }
        })
        .await;
    assert!(problems.is_empty(), "unexpected frame script problems: {problems:?}");

    // Verify HTML spec ordering: non-deferred classic -> deferred classic -> modules in doc order.
    assert_eq!(
        frame.evaluate(&mut parent, "globalThis.__order").unwrap(),
        serde_json::json!(["classic-sync", "classic-defer", "mod-ext", "mod-inline"]),
    );

    // Verify module values, singleton identity, import.meta.url, and cross-origin isolation.
    assert_eq!(
        frame.evaluate(&mut parent, "globalThis.__results").unwrap(),
        serde_json::json!({
            "depVal": "dep-ok",
            "mapped": "mapped-ok",
            "chunkVal": "chunk+subchunk-ok",
            "singletonSame": true,
            "depInitCount": 1,
            "entryMeta": format!("{base}/app/entry.js"),
            "depMeta": format!("{base}/app/dep.js"),
            "mappedMeta": format!("{base}/vendor/mapped.js"),
            "chunkMeta": format!("{base}/app/chunk.js"),
            "parentSecretSeen": "undefined",
        }),
    );

    // Verify inline module import.meta.url equals frame document URL.
    assert_eq!(
        frame.evaluate(&mut parent, "globalThis.__inlineResult").unwrap(),
        serde_json::json!({
            "depVal": "dep-ok",
            "meta": frame_url,
        }),
    );

    // Classic author script calling dynamic import() must also resolve inside the child realm.
    frame
        .execute_script(
            &mut parent,
            "import('./chunk.js').then(m => { globalThis.__classicDyn = m.chunkVal; });",
        )
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), parent.run_event_loop())
        .await
        .expect("event loop timeout")
        .unwrap();
    assert_eq!(
        frame.evaluate(&mut parent, "globalThis.__classicDyn").unwrap(),
        serde_json::json!("chunk+subchunk-ok"),
    );

    // Parent realm must remain completely untouched by child modules.
    assert_eq!(
        parent.evaluate("typeof globalThis.__childOnly").unwrap(),
        serde_json::json!("undefined"),
    );
    assert_eq!(
        parent.evaluate("globalThis.__parentSecret").unwrap(),
        serde_json::json!("top-secret"),
    );
    assert_eq!(
        parent.loaded_module_specifiers_count(),
        0,
        "child-frame ES modules must never enter the main realm ModuleMap"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn child_frame_modules_reject_file_ssrf_and_non_js_data_mime() {
    let base = spawn_module_server(HashMap::new()).await;
    let mut parent = make_runtime_with_http(
        "https://parent.example/",
        "<!doctype html><html><body></body></html>",
    );
    let frame_url = format!("{base}/frame.html");
    let frame_html = r#"<!doctype html><html><head>
        <script type="module" src="file:///etc/passwd"></script>
        <script type="module">
          try {
            await import('file:///etc/passwd');
            globalThis.__fileDyn = 'UNEXPECTED';
          } catch (e) {
            globalThis.__fileDyn = String(e);
          }
          try {
            await import('data:text/plain,export default 1');
            globalThis.__mimeDyn = 'UNEXPECTED';
          } catch (e) {
            globalThis.__mimeDyn = String(e);
          }
        </script>
    </head><body></body></html>"#;

    let frame = FrameRealm::new(&mut parent, 1, 0, &frame_url, frame_html).unwrap();
    let problems = frame.run_document_scripts_async(&mut parent, |_| None).await;
    assert!(
        problems.iter().any(|p| p.contains("Blocked cross-scheme")),
        "expected file:// external module script to be blocked, got {problems:?}"
    );
    let file_dyn = frame.evaluate(&mut parent, "globalThis.__fileDyn").unwrap();
    assert!(
        file_dyn.as_str().is_some_and(|s| s.contains("Blocked cross-scheme")),
        "expected dynamic file:// import to fail closed, got {file_dyn:?}"
    );
    let mime_dyn = frame.evaluate(&mut parent, "globalThis.__mimeDyn").unwrap();
    assert!(
        mime_dyn.as_str().is_some_and(|s| s.contains("non-JavaScript MIME")),
        "expected non-JS data: MIME import to fail closed, got {mime_dyn:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn two_child_frames_isolate_module_caches_and_import_maps() {
    let mut routes = HashMap::new();
    routes.insert(
        "/shared.js",
        (
            "application/javascript",
            "globalThis.__hits = (globalThis.__hits || 0) + 1; export const n = globalThis.__hits;",
        ),
    );
    routes.insert(
        "/one.js",
        ("application/javascript", "export const who = 'frame-one';"),
    );
    routes.insert(
        "/two.js",
        ("application/javascript", "export const who = 'frame-two';"),
    );
    let base = spawn_module_server(routes).await;

    let mut parent = make_runtime_with_http(
        "https://parent.example/",
        "<!doctype html><html><body></body></html>",
    );

    let html_one = format!(
        r#"<!doctype html><html><head>
        <script type="importmap">{{"imports":{{"target":"{base}/one.js"}}}}</script>
        <script type="module">
          import {{ n }} from './shared.js';
          import {{ who }} from 'target';
          globalThis.__out = [n, who];
        </script>
        </head><body></body></html>"#
    );
    let html_two = format!(
        r#"<!doctype html><html><head>
        <script type="importmap">{{"imports":{{"target":"{base}/two.js"}}}}</script>
        <script type="module">
          import {{ n }} from './shared.js';
          import {{ who }} from 'target';
          globalThis.__out = [n, who];
        </script>
        </head><body></body></html>"#
    );

    let f1 = FrameRealm::new(&mut parent, 1, 0, &format!("{base}/f1.html"), &html_one).unwrap();
    let f2 = FrameRealm::new(&mut parent, 2, 0, &format!("{base}/f2.html"), &html_two).unwrap();
    assert!(f1.run_document_scripts_async(&mut parent, |_| None).await.is_empty());
    assert!(f2.run_document_scripts_async(&mut parent, |_| None).await.is_empty());

    assert_eq!(f1.evaluate(&mut parent, "globalThis.__out").unwrap(), serde_json::json!([1, "frame-one"]));
    assert_eq!(f2.evaluate(&mut parent, "globalThis.__out").unwrap(), serde_json::json!([1, "frame-two"]));
}

#[tokio::test(flavor = "current_thread")]
async fn retired_child_frame_dynamic_import_fails_closed() {
    let base = spawn_module_server(HashMap::new()).await;
    let mut parent = make_runtime_with_http(
        &format!("{base}/parent.html"),
        "<!doctype html><html><body></body></html>",
    );
    parent
        .execute_script(
            "retire-setup",
            r#"
            const iframe = document.createElement('iframe');
            document.body.appendChild(iframe);
            const script = iframe.contentDocument.createElement('script');
            script.textContent = 'window.__lateImport = () => import("./late.js");';
            iframe.contentDocument.body.appendChild(script);
            globalThis.__savedLateImport = iframe.contentWindow.__lateImport;
            iframe.remove();
            globalThis.__retiredResult = 'pending';
            globalThis.__savedLateImport().then(
              () => { globalThis.__retiredResult = 'UNEXPECTED_SUCCESS'; },
              (err) => { globalThis.__retiredResult = String(err); }
            );
            "#,
        )
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), parent.run_event_loop())
        .await
        .expect("event loop timeout")
        .unwrap();
    let res = parent.evaluate("globalThis.__retiredResult").unwrap();
    assert!(
        res.as_str()
            .is_some_and(|s| s.contains("TypeError") && s.contains("Frame was retired")),
        "expected retired frame dynamic import to fail closed with TypeError(\"Frame was retired\"), got {res:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn permission_status_is_event_target_and_worker_supports_remove_event_listener() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(parse_html("<!doctype html><html><body></body></html>"));
    rt.set_url("https://app.example/");
    rt.run_page_init();

    rt.execute_script(
        "perm-test",
        r#"
        (async () => {
          const status = await navigator.permissions.query({ name: 'geolocation' });
          let illegalThrew = false;
          try { new PermissionStatus(); } catch (e) { illegalThrew = e instanceof TypeError; }
          const events = [];
          const listener = (e) => events.push('add:' + e.type);
          status.addEventListener('change', listener);
          status.onchange = (e) => events.push('prop:' + e.type);
          status.dispatchEvent(new Event('change'));
          status.removeEventListener('change', listener);
          status.onchange = null;
          status.dispatchEvent(new Event('change'));
          globalThis.__permOut = {
            isPerm: status instanceof PermissionStatus,
            isTarget: status instanceof EventTarget,
            tag: Object.prototype.toString.call(status),
            name: status.name,
            state: status.state,
            illegalThrew,
            events,
          };
        })();
        "#,
    )
    .unwrap();

    rt.execute_script(
        "worker-test",
        r#"
        const workerSrc = `
          const received = [];
          function onMsg(e) {
            received.push(e.data);
            if (e.data === 'first') {
              self.removeEventListener('message', onMsg);
              self.postMessage('after-first:' + received.join(','));
            }
          }
          self.addEventListener('message', onMsg);
          self.addEventListener('message', (e) => {
            if (e.data === 'second') {
              self.postMessage('after-second:' + received.join(','));
            }
          });
        `;
        const blobUrl = URL.createObjectURL(new Blob([workerSrc], { type: 'application/javascript' }));
        const w = new Worker(blobUrl);
        globalThis.__workerReplies = [];
        w.onmessage = (e) => globalThis.__workerReplies.push(e.data);
        w.postMessage('first');
        w.postMessage('second');
        "#,
    )
    .unwrap();

    tokio::time::timeout(std::time::Duration::from_secs(2), rt.run_event_loop())
        .await
        .expect("event loop timeout")
        .unwrap();

    assert_eq!(
        rt.evaluate("globalThis.__permOut").unwrap(),
        serde_json::json!({
            "isPerm": true,
            "isTarget": true,
            "tag": "[object PermissionStatus]",
            "name": "geolocation",
            "state": "prompt",
            "illegalThrew": true,
            "events": ["add:change", "prop:change"],
        }),
    );
    assert_eq!(
        rt.evaluate("globalThis.__workerReplies").unwrap(),
        serde_json::json!(["after-first:first", "after-second:first"]),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn retired_child_frame_import_map_fails_closed_and_leaves_parent_untouched() {
    let mut routes = HashMap::new();
    routes.insert(
        "/poisoned.js",
        ("application/javascript", "export const v = 'poisoned';"),
    );
    let base = spawn_module_server(routes).await;
    let mut parent = make_runtime_with_http(
        &format!("{base}/parent.html"),
        "<!doctype html><html><body></body></html>",
    );

    parent
        .execute_script(
            "retire-importmap-test",
            &format!(
                r#"
                const iframe = document.createElement('iframe');
                document.body.appendChild(iframe);
                const childDoc = iframe.contentDocument;
                iframe.remove();
                const mapScript = childDoc.createElement('script');
                mapScript.type = 'importmap';
                mapScript.textContent = JSON.stringify({{
                  imports: {{ 'hijacked-pkg': '{base}/poisoned.js' }}
                }});
                childDoc.body.appendChild(mapScript);
                "#
            ),
        )
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), parent.run_event_loop())
        .await
        .expect("event loop timeout")
        .unwrap();

    // Parent's own ImportMap must NOT contain 'hijacked-pkg'.
    let err = parent
        .load_inline_module(
            "import { v } from 'hijacked-pkg'; globalThis.__hijacked = v;",
            &format!("{base}/parent.html"),
            1_000,
        )
        .await
        .expect_err("retired child importmap must not pollute parent ImportMap");
    assert!(
        err.contains("Bare module specifier") || err.contains("hijacked-pkg"),
        "expected unresolved bare specifier error on parent, got: {err}"
    );
    assert_eq!(
        parent.evaluate("typeof globalThis.__hijacked").unwrap(),
        serde_json::json!("undefined"),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn child_frame_callback_cap_fails_closed_without_escaping_to_parent_module_map() {
    let mut routes = HashMap::new();
    routes.insert(
        "/escape.js",
        ("application/javascript", "globalThis.__escaped = true; export const x = 1;"),
    );
    let base = spawn_module_server(routes).await;
    let mut parent = make_runtime_with_http(
        &format!("{base}/parent.html"),
        "<!doctype html><html><body></body></html>",
    );
    let frame = FrameRealm::new(
        &mut parent,
        1,
        0,
        &format!("{base}/child.html"),
        "<!doctype html><html><body></body></html>",
    )
    .unwrap();

    // Exhaust the per-frame dynamic-import callback cap (MAX_FRAME_MODULES + 16 = 272)
    // using distinct script referrer URLs.
    let cap = crate::frame_modules::MAX_FRAME_MODULES + 16;
    for idx in 0..cap {
        let referrer = format!("{base}/script-{idx}.js");
        parent
            .eval_in_realm_with_frame_origin(1, frame.context(), &referrer, "1;", false)
            .unwrap();
    }

    // One more distinct referrer exceeds the cap: dynamic import() MUST fail closed
    // with VM_DYNAMIC_IMPORT_MISSING instead of escaping into the main realm's ModuleMap.
    let overflow_referrer = format!("{base}/overflow.js");
    parent
        .eval_in_realm_with_frame_origin(
            1,
            frame.context(),
            &overflow_referrer,
            "globalThis.__capOutcome = 'pending'; \
             import('./escape.js').then(\
               () => { globalThis.__capOutcome = 'ESCAPED'; },\
               (e) => { globalThis.__capOutcome = String(e); }\
             );",
            false,
        )
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), parent.run_event_loop())
        .await
        .expect("event loop timeout")
        .unwrap();

    let outcome = frame.evaluate(&mut parent, "globalThis.__capOutcome").unwrap();
    assert!(
        outcome.as_str().is_some_and(|s| {
            s.contains("callback") || s.contains("ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING") || s.contains("TypeError")
        }),
        "expected callback-cap overflow to fail closed with VM_DYNAMIC_IMPORT_MISSING, got {outcome:?}"
    );
    assert_eq!(
        parent.loaded_module_specifiers_count(),
        0,
        "overflowed child frame must NEVER fall through to parent ModuleMap"
    );
    assert_eq!(
        parent.evaluate("typeof globalThis.__escaped").unwrap(),
        serde_json::json!("undefined"),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn dynamic_classic_script_calling_fetch_synchronously_does_not_abort() {
    let mut routes = HashMap::new();
    routes.insert("/api/ping", ("application/json", r#"{"pong":true}"#));
    let base = spawn_module_server(routes).await;
    let mut rt = make_runtime_with_http(
        &format!("{base}/index.html"),
        "<!doctype html><html><head></head><body></body></html>",
    );

    // Dynamically appending an inline classic <script> executes via
    // `op_execute_classic_script`. Calling `fetch()` synchronously inside it
    // invokes `op_fetch_cancel_handle(&mut OpState)` -- OpState MUST NOT remain
    // borrowed across `script.run(scope)`.
    rt.evaluate(
        r#"(() => {
            globalThis.__classicFetchResult = 'pending';
            const s = document.createElement('script');
            s.textContent = "fetch('/api/ping').then(r => r.json()).then(d => { globalThis.__classicFetchResult = d.pong ? 'ok' : 'bad'; }).catch(e => { globalThis.__classicFetchResult = 'err:' + e; });";
            document.head.appendChild(s);
        })()"#,
    )
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), rt.run_event_loop())
        .await
        .expect("event loop timeout")
        .unwrap();

    assert_eq!(
        rt.evaluate("globalThis.__classicFetchResult").unwrap(),
        serde_json::json!("ok"),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn child_frame_module_calling_fetch_synchronously_at_top_level_does_not_abort() {
    let mut routes = HashMap::new();
    routes.insert("/api/ping", ("application/json", r#"{"pong":42}"#));
    routes.insert(
        "/child-fetch.js",
        (
            "application/javascript",
            "globalThis.__modFetch = 'pending';\n\
             const p = fetch('/api/ping')\n\
               .then(r => r.json())\n\
               .then(d => { globalThis.__modFetch = d.pong; })\n\
               .catch(e => { globalThis.__modFetch = 'err:' + e; });\n\
             export const started = !!p;\n",
        ),
    );
    let base = spawn_module_server(routes).await;
    let mut parent = make_runtime_with_http(
        &format!("{base}/parent.html"),
        "<!doctype html><html><body></body></html>",
    );
    let frame = FrameRealm::new(
        &mut parent,
        1,
        0,
        &format!("{base}/child.html"),
        "<!doctype html><html><head></head><body></body></html>",
    )
    .unwrap();

    // Dynamic import inside the child frame triggers `op_frame_compile_module`
    // and `op_frame_eval_module`; synchronous top-level `fetch()` inside the
    // evaluated module invokes `op_fetch_cancel_handle(&mut OpState)` and MUST
    // NOT trip `RefCell already borrowed`.
    parent
        .eval_in_realm_with_frame_origin(
            1,
            frame.context(),
            &format!("{base}/child.html"),
            "globalThis.__modStarted = false;\n\
             import('./child-fetch.js').then(m => { globalThis.__modStarted = m.started; });",
            false,
        )
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), parent.run_event_loop())
        .await
        .expect("event loop timeout")
        .unwrap();

    assert_eq!(
        frame.evaluate(&mut parent, "globalThis.__modStarted").unwrap(),
        serde_json::json!(true),
    );
    assert_eq!(
        frame.evaluate(&mut parent, "globalThis.__modFetch").unwrap(),
        serde_json::json!(42),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn cross_origin_child_frame_module_allows_parent_location_identity_and_blocks_href_reads() {
    let mut routes = HashMap::new();
    routes.insert(
        "/xorigin-app.js",
        (
            "application/javascript",
            "const isEmbedded = window.location !== window.parent.location;\n\
             const stableIdentity = window.parent.location === window.parent.location;\n\
             const topMatchesParent = window.top.location === window.parent.location;\n\
             let hrefReadErr = 'none';\n\
             try { void window.parent.location.href; } catch (e) { hrefReadErr = e.name; }\n\
             let originReadErr = 'none';\n\
             try { void window.parent.location.origin; } catch (e) { originReadErr = e.name; }\n\
             let docReadErr = 'none';\n\
             try { void window.parent.document; } catch (e) { docReadErr = e.name; }\n\
             let propWriteErr = 'none';\n\
             try { window.parent.foo = 1; } catch (e) { propWriteErr = e.name; }\n\
             window.parent.location.replace('https://other.example/');\n\
             window.parent.location.href = 'https://other.example/';\n\
             window.parent.location = 'https://other.example/';\n\
             globalThis.__xoriginChecks = {\n\
               isEmbedded, stableIdentity, topMatchesParent,\n\
               hrefReadErr, originReadErr, docReadErr, propWriteErr,\n\
             };\n",
        ),
    );
    let base = spawn_module_server(routes).await;
    // Parent is on a distinct origin (https://parent.example) while child runs
    // on the local loopback server origin (http://127.0.0.1:<port>).
    let mut parent = make_runtime_with_http(
        "https://parent.example/page.html",
        "<!doctype html><html><body></body></html>",
    );
    let frame = FrameRealm::new(
        &mut parent,
        1,
        0,
        &format!("{base}/child.html"),
        "<!doctype html><html><head></head><body></body></html>",
    )
    .unwrap();

    parent
        .eval_in_realm_with_frame_origin(
            1,
            frame.context(),
            &format!("{base}/child.html"),
            "import('./xorigin-app.js');",
            false,
        )
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), parent.run_event_loop())
        .await
        .expect("event loop timeout")
        .unwrap();

    assert_eq!(
        frame.evaluate(&mut parent, "globalThis.__xoriginChecks").unwrap(),
        serde_json::json!({
            "isEmbedded": true,
            "stableIdentity": true,
            "topMatchesParent": true,
            "hrefReadErr": "SecurityError",
            "originReadErr": "SecurityError",
            "docReadErr": "SecurityError",
            "propWriteErr": "SecurityError",
        }),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn path2d_exposes_curve_methods_in_main_and_worker_realms() {
    let mut rt = ObscuraJsRuntime::with_base_url("https://app.example/index.html");
    rt.set_dom(obscura_dom::parse_html("<!doctype html><html><body></body></html>"));
    let main_ok = rt
        .evaluate(
            r#"(() => {
                const p = new Path2D();
                p.moveTo(0, 0);
                p.bezierCurveTo(1, 2, 3, 4, 5, 6);
                p.quadraticCurveTo(1, 2, 3, 4);
                p.arcTo(1, 2, 3, 4, 5);
                p.ellipse(1, 2, 3, 4, 0, 0, Math.PI * 2);
                p.roundRect(0, 0, 10, 10, 2);
                p.closePath();
                return ['bezierCurveTo', 'quadraticCurveTo', 'arcTo', 'ellipse', 'roundRect']
                    .every(m => typeof p[m] === 'function');
            })()"#,
        )
        .unwrap();
    assert_eq!(main_ok, serde_json::json!(true));

    rt.evaluate(
        r#"(() => {
            globalThis.__workerPath2d = 'pending';
            const blob = new Blob([`
                const p = new self.Path2D();
                p.bezierCurveTo(0, 0, 1, 1, 2, 2);
                p.quadraticCurveTo(0, 0, 1, 1);
                p.arcTo(0, 0, 1, 1, 2);
                p.ellipse(0, 0, 1, 1, 0, 0, 3);
                p.roundRect(0, 0, 4, 4, 1);
                postMessage(typeof self.Path2D === 'function' && typeof p.bezierCurveTo === 'function');
            `], { type: 'application/javascript' });
            const w = new Worker(URL.createObjectURL(blob));
            w.onmessage = (e) => { globalThis.__workerPath2d = e.data; };
            w.onerror = (e) => { globalThis.__workerPath2d = 'err:' + (e.message || e); };
        })()"#,
    )
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), rt.run_event_loop())
        .await
        .expect("event loop timeout")
        .unwrap();
    assert_eq!(
        rt.evaluate("globalThis.__workerPath2d").unwrap(),
        serde_json::json!(true),
    );
}

