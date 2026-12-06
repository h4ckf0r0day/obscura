use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<body></body>"));
    rt.set_url("https://example.com/");
    rt.run_page_init();
    rt
}

/// Obscura documents are never cross-origin isolated. Like Chrome in that
/// case, the page and its frames report crossOriginIsolated as false and have
/// no SharedArrayBuffer global, while Atomics stays available.
#[test]
fn documents_are_not_cross_origin_isolated() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const frame = document.createElement('iframe');
        document.body.appendChild(frame);
        const isolated = Object.getOwnPropertyDescriptor(window, 'crossOriginIsolated');
        return [
            [crossOriginIsolated, typeof SharedArrayBuffer, 'SharedArrayBuffer' in globalThis, typeof Atomics],
            [frame.contentWindow.crossOriginIsolated, typeof frame.contentWindow.SharedArrayBuffer],
            [isolated.get.name, isolated.set, isolated.enumerable, isolated.configurable],
        ];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([[false, "undefined", false, "object"], [false, "undefined"], ["get crossOriginIsolated", null, true, true]])
    );
}

/// Shared WebAssembly memory still creates SharedArrayBuffer instances, and
/// cloning one throws as it does in a Chrome document that is not isolated.
#[test]
fn structured_clone_rejects_shared_memory() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const buffer = new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true }).buffer;
        let error = null;
        try { structuredClone(buffer); } catch (e) { error = e.name; }
        return [Object.prototype.toString.call(buffer), error, structuredClone({ list: [1] }).list[0]];
    })()"#,
        )
        .unwrap();
    assert_eq!(result, json!(["[object SharedArrayBuffer]", "DataCloneError", 1]));
}

/// A dedicated worker inherits the document's lack of cross-origin isolation.
#[tokio::test(flavor = "current_thread")]
async fn worker_scope_is_not_cross_origin_isolated() {
    let mut rt = runtime();
    rt.execute_script(
        "worker",
        r#"
        const source = 'postMessage([typeof SharedArrayBuffer, typeof self.SharedArrayBuffer, self.crossOriginIsolated]);';
        const worker = new Worker(URL.createObjectURL(new Blob([source], { type: 'text/javascript' })));
        worker.onmessage = (event) => { globalThis.__workerState = event.data; };
    "#,
    )
    .unwrap();
    rt.run_event_loop_bounded(100).await.unwrap();
    assert_eq!(rt.evaluate("__workerState").unwrap(), json!(["undefined", "undefined", false]));
}
