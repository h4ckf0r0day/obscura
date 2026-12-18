use crate::runtime::ObscuraJsRuntime;
use serde_json::json;

/// A namespaced attribute write changes which rules match as any other does.
#[test]
fn computed_style_follows_namespaced_attribute_changes() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        r#"<!doctype html><html><head><style>.box { width: 120px } .gone { display: none }</style></head>
<body><div class="box" id="box">a</div><div class="gone" id="gone">b</div></body></html>"#,
    ));
    rt.set_url("http://style.test/");
    rt.run_page_init();
    let result = rt.evaluate(r#"(() => {
        const box = document.getElementById('box'), gone = document.getElementById('gone');
        const before = [getComputedStyle(box).display, getComputedStyle(gone).display, getComputedStyle(box).width];
        box.setAttributeNS(null, 'class', 'gone');
        gone.removeAttributeNS(null, 'class');
        return [before, [getComputedStyle(box).display, getComputedStyle(gone).display]];
    })()"#).unwrap();
    assert_eq!(result, json!([["block", "none", "120px"], ["none", "block"]]));
}
