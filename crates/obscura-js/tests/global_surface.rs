use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    rt.run_page_init();
    rt
}

#[test]
fn global_functions_are_named_after_their_global_properties() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const unnamed = [];
        for (const k of Object.getOwnPropertyNames(globalThis)) {
            let v; try { v = globalThis[k]; } catch (e) { continue; }
            if (typeof v === 'function' && v.name === '') unnamed.push(k);
        }
        return {
            unnamed,
            timeout: setTimeout.name,
            fetchName: fetch.name,
            fetchSource: Function.prototype.toString.call(fetch),
        };
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!({
            "unnamed": [],
            "timeout": "setTimeout",
            "fetchName": "fetch",
            "fetchSource": "function fetch() { [native code] }",
        })
    );
}

#[test]
fn navigator_has_no_own_properties() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const proto = Object.getPrototypeOf(navigator);
        const connection = navigator.connection;
        const source = fn => fn ? Function.prototype.toString.call(fn) : null;
        return {
            own: Object.getOwnPropertyNames(navigator),
            keys: Object.keys(navigator),
            json: JSON.stringify(navigator),
            onLine: navigator.onLine,
            connectionStable: connection === navigator.connection,
            connectionGetter: source((Object.getOwnPropertyDescriptor(proto, 'connection') || {}).get),
            userAgentGetter: source((Object.getOwnPropertyDescriptor(proto, 'userAgent') || {}).get),
            userAgent: typeof navigator.userAgent === 'string' && navigator.userAgent.length > 0,
        };
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!({
            "own": [],
            "keys": [],
            "json": "{}",
            "onLine": true,
            "connectionStable": true,
            "connectionGetter": "function get connection() { [native code] }",
            "userAgentGetter": "function get userAgent() { [native code] }",
            "userAgent": true,
        })
    );
}
