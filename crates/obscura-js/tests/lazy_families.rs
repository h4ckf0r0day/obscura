use obscura_js::{frame::FrameRealm, runtime::ObscuraJsRuntime};
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(
        "<canvas width='2' height='2'></canvas>",
    ));
    runtime.set_url("http://example.com/");
    runtime.run_page_init();
    runtime
}

#[test]
fn first_canvas_use_preserves_bindings_and_caches_only_within_the_owner_realm() {
    let mut rt = runtime();
    let child = FrameRealm::new(
        &mut rt,
        77,
        0,
        "http://example.com/frame",
        "<canvas width='2' height='2'></canvas>",
    )
    .unwrap();
    child
        .evaluate(
            &mut rt,
            "(globalThis.childCanvas=document.querySelector('canvas'),true)",
        )
        .unwrap();
    let result = rt
        .evaluate(
            r#"(() => {
        const desc = (owner, name) => Object.getOwnPropertyDescriptor(owner, name);
        const p = HTMLCanvasElement.prototype;
        const method = desc(p, 'getContext');
        const binding = desc(globalThis, 'CanvasRenderingContext2D');
        const child = __obscura_frameObjects[77].window.childCanvas;
        const foreign = method.value.call(child, '2d');
        const first = document.querySelector('canvas');
        const a = first.getContext('2d');
        const b = document.createElement('canvas').getContext('2d');
        a.fillStyle = 'red';
        a.fillRect(0,0,1,1);
        const same = (d,e) => d.value === e.value && d.configurable === e.configurable &&
            d.enumerable === e.enumerable && d.writable === e.writable;
        return [
            same(binding, desc(globalThis, 'CanvasRenderingContext2D')),
            same(method, desc(p, 'getContext')),
            foreign === child.getContext('2d'),
            Object.getPrototypeOf(a) !== Object.getPrototypeOf(foreign),
            Object.getPrototypeOf(a) === Object.getPrototypeOf(b),
            a !== b && a === first.getContext('2d'),
            first.getContext('webgl') === null,
            Array.from(a.getImageData(0,0,1,1).data)
        ];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([true, true, true, true, true, true, true, [255, 0, 0, 255]])
    );
}

#[test]
fn css_indexes_preserve_names_descriptors_and_conditional_support() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const style = document.querySelector('canvas').style;
        const supports = CSS.supports;
        const before = Object.getOwnPropertyDescriptor(CSS, 'supports');
        const known = 'background-color' in style && 'backgroundColor' in style;
        const unknown = 'unimplementedStyleAlias' in style;
        const descriptor = Object.getOwnPropertyDescriptor(style, 'backgroundColor');
        const names = Object.keys(style);
        return [
            known, unknown, descriptor.enumerable, descriptor.configurable, descriptor.writable,
            names.includes('backgroundColor') && !names.includes('background-color'),
            supports('display','grid'),
            supports('(display: grid) and (color: red)'),
            supports('selector(:hover)'), supports('selector(:invalid-pseudo)'),
            supports('selector(:is(div))'),
            before.value === supports && CSS.supports === supports,
        ];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([
            true, false, true, true, true, true, true, true, true, false, true, true
        ])
    );
}
