use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

#[test]
fn evaluation_is_independent_of_page_json_overrides() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><body>"));
    rt.run_page_init();
    for change in [
        "JSON.stringify = () => '[9,9]'",
        "globalThis.JSON = null",
        "Object.defineProperty(globalThis,'JSON',{get(){throw Error('read')}})",
    ] {
        let expr = format!("(() => {{ {change}; return [1, {{key: 'value'}}]; }})()");
        assert_eq!(rt.evaluate(&expr).unwrap(), json!([1, {"key":"value"}]));
    }
}
