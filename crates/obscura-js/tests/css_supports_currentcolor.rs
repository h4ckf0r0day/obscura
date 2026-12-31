use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

#[test]
fn css_supports_accepts_currentcolor_for_color_properties() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    rt.run_page_init();

    let result = rt
        .evaluate(
            r#"([
                CSS.supports('color', 'currentColor'),
                CSS.supports('color', 'CURRENTCOLOR'),
                CSS.supports('background-color', 'currentColor'),
                CSS.supports('-webkit-text-fill-color', 'currentColor'),
                CSS.supports('border-color', 'currentColor'),
                CSS.supports('color: currentColor'),
                CSS.supports('(background-color: currentColor) and (color: transparent)'),
                CSS.supports('color', 'notacolor'),
                CSS.supports('background-color: notacolor')
            ])"#,
        )
        .unwrap();

    assert_eq!(
        result,
        json!([true, true, true, true, true, true, true, false, false])
    );
}
