//! Regression: an adblock detector reads the native accessor of
//! `HTMLIFrameElement.prototype.contentWindow` through
//! `Object.getOwnPropertyDescriptor` and calls `.get` on it (issue #40, defect 6).
//!
//! With the iframe members only inherited from `Element.prototype` the
//! descriptor was `undefined`, so the detector threw
//! "Cannot read properties of undefined (reading 'get')" and the site replaced
//! the document with an error modal.

use obscura_dom::parse_html;
use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn setup() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(parse_html("<html><head></head><body></body></html>"));
    rt.set_url("https://example.test/page");
    rt.set_title("Test Page");
    rt.run_page_init();
    rt
}

#[tokio::test(flavor = "current_thread")]
async fn html_iframe_element_owns_its_content_window_accessor() {
    let mut rt = setup();
    let result = rt
        .evaluate(
            r#"(() => {
                const frame = document.createElement('iframe');
                document.body.appendChild(frame);
                const own = Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, 'contentWindow');
                const ownDocument = Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, 'contentDocument');
                const ownSrc = Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, 'src');
                let win = null;
                if (own && typeof own.get === 'function') {
                    try { win = own.get.call(frame, window); } catch (error) { win = null; }
                }
                return {
                    hasOwn: !!own,
                    hasGet: !!(own && typeof own.get === 'function'),
                    hasContentDocument: !!(ownDocument && typeof ownDocument.get === 'function'),
                    hasSrc: !!(ownSrc && typeof ownSrc.get === 'function'),
                    genericElementHasFrameAccessors:
                        Object.prototype.hasOwnProperty.call(Element.prototype, 'contentWindow') ||
                        Object.prototype.hasOwnProperty.call(Element.prototype, 'contentDocument'),
                    divContentWindow: document.createElement('div').contentWindow || null,
                    windowIsObject: !!(win && typeof win === 'object'),
                    windowPresent: !!(win && win.window),
                    documentPresent: !!(win && win.document),
                };
            })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!({
            "hasOwn": true,
            "hasGet": true,
            "hasContentDocument": true,
            "hasSrc": true,
            "genericElementHasFrameAccessors": false,
            "divContentWindow": null,
            "windowIsObject": true,
            "windowPresent": true,
            "documentPresent": true,
        }),
    );
}
