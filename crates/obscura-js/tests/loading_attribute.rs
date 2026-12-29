use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(r#"<body><iframe loading="LAZY"></iframe><img loading="Eager"></body>"#));
    rt.run_page_init();
    rt
}

/// Chrome reflects `loading` on images and iframes as "lazy", "eager" or
/// "auto", and reports "auto" for a missing, empty or unknown value.
#[test]
fn loading_reflects_chrome_keywords_on_images_and_iframes() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const read = (tag, value) => {
            const element = document.createElement(tag);
            if (value !== null) element.setAttribute('loading', value);
            return element.loading;
        };
        const cases = [null, 'LAZY', 'EAGER', 'auto', 'bogus', ''];
        const frame = document.createElement('iframe');
        frame.loading = null;
        return [
            cases.map((value) => read('iframe', value)),
            cases.map((value) => read('img', value)),
            [document.querySelector('iframe').loading, document.querySelector('img').loading],
            frame.getAttribute('loading'),
        ];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([
            ["auto", "lazy", "eager", "auto", "auto", "auto"],
            ["auto", "lazy", "eager", "auto", "auto", "auto"],
            ["lazy", "eager"],
            "null",
        ])
    );
}

/// The accessor has Chrome's descriptor and rejects other receivers, which
/// fingerprinting scripts inspect directly.
#[test]
fn loading_accessor_matches_chrome_descriptor() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const descriptor = Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, 'loading');
        const error = (read) => { try { read(); return 'no error'; } catch (e) { return e.name; } };
        return [
            descriptor.enumerable, descriptor.configurable, descriptor.get.name,
            Function.prototype.toString.call(descriptor.get),
            error(() => HTMLIFrameElement.prototype.loading),
            error(() => descriptor.get.call(document.createElement('img'))),
        ];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([true, true, "get loading", "function get loading() { [native code] }", "TypeError", "TypeError"])
    );
}
