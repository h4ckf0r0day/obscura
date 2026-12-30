use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime_with(html: &str) -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(html));
    runtime.run_page_init();
    runtime
}

#[test]
fn inline_event_handler_uses_whatwg_lexical_scope_chain() {
    let mut runtime = runtime_with(
        r#"<!doctype html><html><head>
            <link id="css" rel="stylesheet" media="print" onload="media='all'">
        </head><body>
            <form id="f">
                <input id="field" name="field" value="before" onclick="value='ok'; return false;">
                <button id="btn" type="button" onclick="field.value='via-form'">Go</button>
            </form>
            <div id="bad" onclick="} {"></div>
        </body></html>"#,
    );

    let actual = runtime
        .evaluate(
            r#"(() => {
                const link = document.getElementById('css');
                const field = document.getElementById('field');
                const btn = document.getElementById('btn');
                const bad = document.getElementById('bad');

                link.dispatchEvent(new Event('load'));
                const fieldNotCancelled = field.dispatchEvent(new Event('click', { cancelable: true }));
                const valueAfterFieldClick = field.value;
                btn.dispatchEvent(new Event('click'));
                const valueAfterBtnClick = field.value;

                return {
                    linkMediaProp: link.media,
                    linkMediaAttr: link.getAttribute('media'),
                    windowMediaUndefined: typeof window.media === 'undefined',
                    fieldNotCancelled,
                    valueAfterFieldClick,
                    valueAfterBtnClick,
                    badHandlerNull: bad.onclick === null,
                };
            })()"#,
        )
        .expect("inline handler scope evaluation");

    assert_eq!(
        actual,
        json!({
            "linkMediaProp": "all",
            "linkMediaAttr": "all",
            "windowMediaUndefined": true,
            "fieldNotCancelled": false,
            "valueAfterFieldClick": "ok",
            "valueAfterBtnClick": "via-form",
            "badHandlerNull": true,
        })
    );
}

#[test]
fn dispatch_event_handles_getter_only_target_current_target_and_event_phase() {
    let mut runtime = runtime_with("<!doctype html><body><div id='host'></div></body>");

    let actual = runtime
        .evaluate(
            r#"(() => {
                class GetterOnlyEvent extends Event {
                    constructor(type, init) {
                        super(type, init);
                    }
                }
                Object.defineProperties(GetterOnlyEvent.prototype, {
                    target: { get() { return null; }, configurable: true },
                    currentTarget: { get() { return null; }, configurable: true },
                    eventPhase: { get() { return 0; }, configurable: true },
                });

                const host = document.getElementById('host');
                let domSeen = 0;
                let domTargetOk = false;
                host.addEventListener('ping', (e) => {
                    domSeen++;
                    domTargetOk = e.target === host && e.currentTarget === host && e.eventPhase === 2;
                });
                const domEv = new GetterOnlyEvent('ping', { bubbles: true });
                const domResult = host.dispatchEvent(domEv);

                const et = new EventTarget();
                let etSeen = 0;
                let etTargetOk = false;
                et.addEventListener('pong', (e) => {
                    etSeen++;
                    etTargetOk = e.target === et && e.currentTarget === et && e.eventPhase === 2;
                });
                const etEv = new GetterOnlyEvent('pong');
                const etResult = et.dispatchEvent(etEv);

                // Also test a non-Event custom wrapper object with getter-only prototype props.
                const wrapperProto = {};
                Object.defineProperties(wrapperProto, {
                    target: { get() { return null; }, configurable: true },
                    currentTarget: { get() { return null; }, configurable: true },
                    eventPhase: { get() { return 0; }, configurable: true },
                });
                const wrappedEv = Object.create(wrapperProto);
                wrappedEv.type = 'ping';
                wrappedEv.bubbles = true;
                const wrappedResult = host.dispatchEvent(wrappedEv);

                return {
                    domSeen,
                    domTargetOk,
                    domResult,
                    domPostPhase: domEv.eventPhase,
                    domPostCurrentTargetNull: domEv.currentTarget === null,
                    etSeen,
                    etTargetOk,
                    etResult,
                    etPostPhase: etEv.eventPhase,
                    etPostCurrentTargetNull: etEv.currentTarget === null,
                    wrappedResult,
                    wrappedPostPhase: wrappedEv.eventPhase,
                };
            })()"#,
        )
        .expect("getter-only event dispatch");

    assert_eq!(
        actual,
        json!({
            "domSeen": 2,
            "domTargetOk": true,
            "domResult": true,
            "domPostPhase": 0,
            "domPostCurrentTargetNull": true,
            "etSeen": 1,
            "etTargetOk": true,
            "etResult": true,
            "etPostPhase": 0,
            "etPostCurrentTargetNull": true,
            "wrappedResult": true,
            "wrappedPostPhase": 0,
        })
    );
}

#[test]
fn document_create_event_uses_captured_native_constructors_under_custom_event_polyfill() {
    let mut runtime = runtime_with("<!doctype html><body><div id='box'></div></body>");

    let actual = runtime
        .evaluate(
            r#"(() => {
                // Classic legacy CustomEvent polyfill that delegates to document.createEvent.
                window.CustomEvent = function CustomEventPolyfill(event, params) {
                    params = params || { bubbles: false, cancelable: false, detail: null };
                    const evt = document.createEvent('CustomEvent');
                    evt.initCustomEvent(event, params.bubbles, params.cancelable, params.detail);
                    return evt;
                };

                const box = document.getElementById('box');
                let receivedDetail = null;
                box.addEventListener('ready', (e) => { receivedDetail = e.detail; });
                const ev = new CustomEvent('ready', { bubbles: true, detail: { count: 42 } });
                box.dispatchEvent(ev);
                return {
                    type: ev.type,
                    bubbles: ev.bubbles,
                    receivedDetail,
                };
            })()"#,
        )
        .expect("createEvent under CustomEvent polyfill");

    assert_eq!(
        actual,
        json!({
            "type": "ready",
            "bubbles": true,
            "receivedDetail": { "count": 42 },
        })
    );
}

#[tokio::test]
async fn worker_scope_exposes_image_data_and_standard_web_api_constructors() {
    let mut runtime = runtime_with("<!doctype html><body></body>");
    let eval = runtime
        .evaluate_for_cdp(
            r#"(async () => {
                const src = `
                    const img = new ImageData(1, 1);
                    postMessage({
                        imageDataInstance: img instanceof ImageData,
                        offscreen2dCtor: typeof OffscreenCanvasRenderingContext2D === 'function',
                        fileReaderCtor: typeof FileReader === 'function',
                        cryptoKeyCtor: typeof CryptoKey === 'function',
                        subtleCryptoCtor: typeof SubtleCrypto === 'function',
                        performanceCtor: typeof Performance === 'function',
                        domRectCtor: typeof DOMRect === 'function',
                        domRectReadOnlyCtor: typeof DOMRectReadOnly === 'function',
                        webglCtor: typeof WebGLRenderingContext === 'function',
                        webgl2Ctor: typeof WebGL2RenderingContext === 'function',
                    });
                `;
                const blob = new Blob([src], { type: 'application/javascript' });
                const url = URL.createObjectURL(blob);
                return await new Promise((resolve, reject) => {
                    const w = new Worker(url);
                    w.onmessage = (e) => { w.terminate(); resolve(e.data); };
                    w.onerror = (e) => { w.terminate(); reject(new Error(e.message || 'worker error')); };
                });
            })()"#,
            true,
            true,
        )
        .await
        .expect("evaluate worker globals test");

    let actual = eval.value.expect("expected worker message");
    assert_eq!(
        actual,
        json!({
            "imageDataInstance": true,
            "offscreen2dCtor": true,
            "fileReaderCtor": true,
            "cryptoKeyCtor": true,
            "subtleCryptoCtor": true,
            "performanceCtor": true,
            "domRectCtor": true,
            "domRectReadOnlyCtor": true,
            "webglCtor": true,
            "webgl2Ctor": true,
        })
    );
}
