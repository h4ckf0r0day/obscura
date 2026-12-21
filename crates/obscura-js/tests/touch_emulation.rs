use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    rt.run_page_init();
    rt
}

#[tokio::test]
async fn touch_emulation_updates_media_queries_and_max_touch_points() {
    let mut rt = runtime();
    rt.evaluate(
        r#"(() => {
            const f = document.createElement('iframe');
            document.body.appendChild(f);
            globalThis.child = f.contentWindow;
        })()"#,
    )
    .unwrap();
    let probe = "[matchMedia('(pointer:coarse)').matches,\
        matchMedia('(any-pointer:coarse)').matches,\
        matchMedia('(hover:none)').matches,\
        matchMedia('(any-hover:none)').matches,\
        navigator.maxTouchPoints,\
        child.matchMedia('(pointer:coarse)').matches,\
        child.navigator.maxTouchPoints]";
    assert_eq!(
        rt.evaluate(probe).unwrap(),
        json!([false, false, false, false, 0, false, 0])
    );

    rt.set_touch_emulation(true, 5);
    assert_eq!(
        rt.evaluate(probe).unwrap(),
        json!([true, true, true, true, 5, true, 5])
    );
    // A document created after the override inherits the shared state.
    assert_eq!(
        rt.evaluate(
            "(() => { const f = document.createElement('iframe'); document.body.appendChild(f);\
             return [f.contentWindow.matchMedia('(pointer:coarse)').matches,\
                     f.contentWindow.navigator.maxTouchPoints]; })()"
        )
        .unwrap(),
        json!([true, 5])
    );

    rt.set_touch_emulation(false, 0);
    assert_eq!(
        rt.evaluate(probe).unwrap(),
        json!([false, false, false, false, 0, false, 0])
    );
}
