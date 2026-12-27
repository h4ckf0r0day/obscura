use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

const DOCUMENT: &str = "https://example.com/document";

async fn run(rt: &mut ObscuraJsRuntime, source: &str) {
    rt.load_inline_module(source, DOCUMENT, 1_000).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn blob_url_modules_load_a_graph_without_the_network() {
    let mut rt = ObscuraJsRuntime::with_base_url(DOCUMENT);
    // Module loaders rewrite each dependency to the object URL of its source.
    run(&mut rt, r#"
        const url = (source, type = 'text/javascript') =>
            URL.createObjectURL(new Blob([source], { type }));
        const child = url("globalThis.__runs=(globalThis.__runs||0)+1;export const value='\u2713';");
        const root = url(`import{value}from'${child}';export default [value,import.meta.url];`,
            'Text/JavaScript; charset=windows-1252');
        const first = await import(root);
        const again = await import(root);
        globalThis.__graph = [first.default[0], first.default[1] === root, first === again, __runs];
        const bom = url(new Uint8Array([0xef, 0xbb, 0xbf, ...new TextEncoder().encode('export default 7')]));
        globalThis.__fragment = (await import(bom + '#part')).default;
    "#).await;
    assert_eq!(rt.evaluate("__graph").unwrap(), json!(["\u{2713}", true, true, 1]));
    assert_eq!(rt.evaluate("__fragment").unwrap().as_f64(), Some(7.0));
    let events = rt.take_js_network_events();
    let events = events.iter().filter(|event| event.url.starts_with("blob:")).collect::<Vec<_>>();
    assert_eq!(events.len(), 3, "each module stays observable and is read once");
    assert!(events.iter().all(|event| event.status == 200 && event.error_text.is_none()));
}

#[tokio::test(flavor = "current_thread")]
async fn blob_url_modules_follow_revocation_and_the_module_map() {
    let mut rt = ObscuraJsRuntime::with_base_url(DOCUMENT);
    run(&mut rt, r#"
        const url = source => URL.createObjectURL(new Blob([source], { type: 'text/javascript' }));
        const kept = url('export default 1');
        await import(kept);
        URL.revokeObjectURL(kept);
        const gone = url('globalThis.__goneRan = true');
        URL.revokeObjectURL(gone);
        globalThis.__revoked = [
            (await import(kept)).default,
            await import(gone).then(() => 'loaded', error => error instanceof TypeError),
            typeof __goneRan,
        ];
    "#).await;
    assert_eq!(rt.evaluate("__revoked").unwrap(), json!([1, true, "undefined"]));
}

#[tokio::test(flavor = "current_thread")]
async fn blob_url_modules_reject_other_types_and_relative_imports() {
    let mut rt = ObscuraJsRuntime::with_base_url(DOCUMENT);
    run(&mut rt, r#"
        const source = 'globalThis.__invalidBlobModule = true;';
        const attempts = [
            [source, ''], [source, 'text/plain'], [source, 'application/json'],
            ["import './relative.js';" + source, 'text/javascript'],
        ].map(([body, type]) => URL.createObjectURL(new Blob([body], { type })));
        attempts.push('blob:https://example.com/00000000-0000-4000-8000-000000000000');
        globalThis.__rejected = [];
        for (const url of attempts) {
            __rejected.push(await import(url).then(() => false, () => true));
        }
    "#).await;
    assert_eq!(rt.evaluate("__rejected").unwrap(), json!([true, true, true, true, true]));
    assert_eq!(rt.evaluate("typeof __invalidBlobModule").unwrap(), json!("undefined"));
}

#[tokio::test(flavor = "current_thread")]
async fn blob_url_module_dependencies_keep_the_network_policy() {
    let mut rt = ObscuraJsRuntime::with_base_url(DOCUMENT);
    rt.set_http_client(std::sync::Arc::new(obscura_net::ObscuraHttpClient::with_full_options(
        std::sync::Arc::new(obscura_net::CookieJar::new()), None, false,
    )));
    run(&mut rt, r#"
        const url = URL.createObjectURL(new Blob(
            ["import 'http://127.0.0.1:9/private.js';globalThis.__privateModule = true;"],
            { type: 'text/javascript' }));
        globalThis.__policyError = await import(url).then(() => '', error => String(error.message));
    "#).await;
    let error = rt.evaluate("__policyError").unwrap();
    assert!(error.as_str().unwrap().contains("Access to private/internal IP address"), "{error}");
    assert_eq!(rt.evaluate("typeof __privateModule").unwrap(), json!("undefined"));
}

#[tokio::test(flavor = "current_thread")]
async fn blob_url_modules_enforce_the_module_body_limit() {
    let source = "export default 1;";
    // nextest runs each test in its own process, so the override cannot race.
    std::env::set_var("OBSCURA_FETCH_MAX_BODY_BYTES", source.len().to_string());
    let mut rt = ObscuraJsRuntime::with_base_url(DOCUMENT);
    // Keep the driver out of the module loader: it is over the limit itself.
    rt.evaluate(&format!(r#"(function() {{
        globalThis.__limit = [];
        for (const body of ['{source}', '{source} ']) {{
            import(URL.createObjectURL(new Blob([body], {{ type: 'text/javascript' }})))
                .then(() => __limit.push('loaded'), error => __limit.push(error.message));
        }}
    }})()"#)).unwrap();
    rt.run_event_loop().await.unwrap();
    let limit = rt.evaluate("__limit.sort((a, b) => a.length - b.length)").unwrap();
    assert_eq!(limit[0], json!("loaded"));
    assert!(limit[1].as_str().unwrap().contains("maximum module body size"), "{limit}");
    std::env::remove_var("OBSCURA_FETCH_MAX_BODY_BYTES");
}
