use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        "<!doctype html><body><svg><a class='first'></a></svg>",
    ));
    rt.run_page_init();
    rt
}

#[test]
fn svg_animated_string_is_a_live_branded_reflection() {
    let actual = runtime()
        .evaluate(
            r#"(() => {
                const link = document.querySelector('svg a');
                const value = link.className;
                const typeError = fn => {
                    try { fn(); return false; }
                    catch (ex) { return ex instanceof TypeError; }
                };
                const proto = SVGAnimatedString.prototype;
                const base = Object.getOwnPropertyDescriptor(proto, 'baseVal');
                const anim = Object.getOwnPropertyDescriptor(proto, 'animVal');
                const first = value.animVal;
                link._svgClassName = 'replacement';
                value._read = () => 'spoofed';
                value._el = document.body;
                value._attr = 'id';
                link.setAttribute('class', 'second');
                const second = value.baseVal;
                value.baseVal = 'third';
                return [
                    value instanceof SVGAnimatedString, link.href instanceof SVGAnimatedString,
                    value === link.className, value !== link.href,
                    Object.getOwnPropertyDescriptor(globalThis, 'SVGAnimatedString').enumerable,
                    Object.prototype.toString.call(value),
                    first, second, link.getAttribute('class'), value.animVal, document.body.id,
                    typeError(() => new SVGAnimatedString(link, 'class')),
                    typeError(() => base.get.call({_read: () => 'wrong'})),
                    typeError(() => base.set.call({_el: link, _attr: 'id'}, 'wrong')),
                    typeError(() => anim.get.call(Object.create(proto))),
                    typeError(() => { value.baseVal = Symbol(); }),
                    Reflect.set(value, 'animVal', 'wrong')
                ];
            })()"#,
        )
        .unwrap();
    assert_eq!(
        actual,
        json!([
            true,
            true,
            true,
            true,
            false,
            "[object SVGAnimatedString]",
            "first",
            "second",
            "third",
            "third",
            "",
            true,
            true,
            true,
            true,
            true,
            false
        ])
    );
}

#[test]
fn svg_animated_href_tracks_attribute_namespace_and_precedence() {
    let actual = runtime()
        .evaluate(
            r#"(() => {
                const link = document.querySelector('svg a');
                const xlink = 'http://www.w3.org/1999/xlink';
                const ref = link.href;
                const values = [];
                link.setAttribute('xlink:href', 'plain');
                values.push(ref.baseVal);
                link.removeAttribute('xlink:href');
                link.setAttributeNS(xlink, 'other:href', 'fallback');
                values.push(ref.baseVal);
                link.setAttribute('href', 'preferred');
                values.push(ref.animVal);
                ref.baseVal = 'updated';
                values.push(link.getAttribute('href'), link.getAttributeNS(xlink, 'href'));
                link.removeAttribute('href');
                ref.baseVal = 'changed';
                values.push(link.getAttribute('href'), link.getAttributeNS(xlink, 'href'));
                values.push(ref === link.href, typeof document.body.className);
                return values;
            })()"#,
        )
        .unwrap();
    assert_eq!(
        actual,
        json!([
            "",
            "fallback",
            "preferred",
            "updated",
            "fallback",
            null,
            "changed",
            true,
            "string"
        ])
    );
}
