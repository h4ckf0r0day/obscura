use obscura_js::runtime::ObscuraJsRuntime;

#[test]
fn direct_v8_lifecycle_hooks_and_prehidden_globals_preserve_semantics() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><html><body></body></html>"));
    rt.run_page_init();

    // Direct V8 property helpers match script execution semantics.
    rt.set_global_string("__documentReadyState__", "loading");
    assert_eq!(
        rt.evaluate("document.readyState").unwrap(),
        serde_json::json!("loading")
    );

    rt.set_global_string("__obscura_registerLinkedStylesheet", "temp");
    rt.delete_global_property("__obscura_registerLinkedStylesheet");
    assert_eq!(
        rt.evaluate("typeof globalThis.__obscura_registerLinkedStylesheet").unwrap(),
        serde_json::json!("undefined")
    );

    // Pre-compiled lifecycle hooks dispatch DOMContentLoaded and load cleanly.
    rt.evaluate(
        r#"(() => {
        globalThis.__events = [];
        document.addEventListener('DOMContentLoaded', () => globalThis.__events.push('doc:dcl'));
        window.addEventListener('DOMContentLoaded', () => globalThis.__events.push('win:dcl'));
        window.addEventListener('load', () => globalThis.__events.push('win:load:' + document.readyState));
        })()"#,
    )
    .unwrap();
    rt.call_lifecycle_hook("__obscura_dispatchDomContentLoaded").unwrap();
    rt.call_lifecycle_hook("__obscura_dispatchLoadEvent").unwrap();
    assert_eq!(
        rt.evaluate("globalThis.__events").unwrap(),
        serde_json::json!(["doc:dcl", "win:dcl", "win:load:complete"])
    );

    // Pre-hidden internals remain non-enumerable on globalThis.
    let leaked = rt
        .evaluate(
            r#"Object.keys(globalThis).filter(k =>
                k === '__obscura_dispatchDomContentLoaded'
                || k === '__obscura_dispatchLoadEvent'
                || k === '__obscura_language'
                || k === '__obscura_geo_lat'
                || k === '__obscura_geo_lon'
                || k === '__obscura_initialFrame'
                || k === '__virtualUrl'
            )"#,
        )
        .unwrap();
    assert_eq!(leaked, serde_json::json!([]));

    // Lazy default screen dimensions resolve without requiring eager fingerprint cache init.
    let screen_ok = rt
        .evaluate("screen.width > 0 && screen.height > 0 && Number.isFinite(screen.width)")
        .unwrap();
    assert_eq!(screen_ok, serde_json::json!(true));
}

#[test]
#[cfg(all(feature = "native-webgl", target_os = "linux"))]
fn batch_webgl_prototype_binding_preserves_descriptors_and_non_constructible_methods() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><html><body></body></html>"));
    rt.run_page_init();

    let res = rt
        .evaluate(
            r#"(() => {
                const checks = [];
                for (const [proto, name] of [
                    [WebGLRenderingContext.prototype, 'getParameter'],
                    [WebGLRenderingContext.prototype, 'texImage2D'],
                    [WebGL2RenderingContext.prototype, 'texSubImage2D'],
                    [HTMLCanvasElement.prototype, 'getContext'],
                ]) {
                    const d = Object.getOwnPropertyDescriptor(proto, name);
                    let ctorErr = null;
                    try { Reflect.construct(d.value, []); } catch (e) { ctorErr = e.name; }
                    checks.push([name, d.value.name, d.value.length, d.enumerable, ctorErr]);
                }
                const wd = Object.getOwnPropertyDescriptor(HTMLCanvasElement.prototype, 'width');
                checks.push(['width', wd.get.name, wd.get.length, wd.set.name, wd.set.length, wd.enumerable]);
                return checks;
            })()"#,
        )
        .unwrap();

    assert_eq!(
        res,
        serde_json::json!([
            ["getParameter", "getParameter", 1, true, "TypeError"],
            ["texImage2D", "texImage2D", 6, true, "TypeError"],
            ["texSubImage2D", "texSubImage2D", 7, true, "TypeError"],
            ["getContext", "getContext", 1, true, "TypeError"],
            ["width", "get width", 0, "set width", 1, true]
        ])
    );
}
