use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn script_attributes_preserve_frozen_wrappers_raw_strings_and_namespace_changes() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const a = document.createElement('div');
        a.setAttribute('DATA-key', 'first');
        a.setAttribute('data-blank', '');
        Object.freeze(a);
        const values = [a.getAttribute('data-key'), a.getAttribute('data-blank')];
        a.setAttribute('data-key', 'second');
        values.push(a.getAttribute('DATA-key'));
        a.removeAttribute('data-key');
        values.push(a.getAttribute('data-key'));
        const b = document.createElement('span');
        b.setAttribute('data-a', '\uD800');
        values.push(b.getAttribute('data-a').charCodeAt(0));
        b.setAttribute('title', 'old');
        b.setAttributeNS(null, 'title', 'new');
        values.push(b.getAttribute('title'));
        b.removeAttributeNS(null, 'title');
        values.push(b.getAttribute('title'));
        return values;
    })()"#).unwrap();
    assert_eq!(result, json!(["first","","second",null,55296,"new",null]));
}

#[test]
fn detached_append_preserves_nested_connection_script_order_and_cycles() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        window.calls = [];
        const outer = document.createElement('article');
        const nested = document.createElement('div');
        outer.appendChild(nested);
        const first = document.createElement('script');
        first.textContent = "window.calls.push('first')";
        nested.appendChild(first);
        const second = document.createElement('script');
        second.textContent = "window.calls.push('second')";
        outer.appendChild(second);
        let cycle = false;
        try { nested.appendChild(outer); } catch (e) { cycle = e.name === 'HierarchyRequestError'; }
        const before = [calls.length, first.isConnected, outer.parentNode === null];
        document.body.appendChild(outer);
        return [cycle, before, calls, nested.isConnected, first.isConnected,
                second.previousSibling === nested, nested.firstChild === first];
    })()"#).unwrap();
    assert_eq!(result, json!([true,[0,false,true],["first","second"],true,true,true,true]));
}
