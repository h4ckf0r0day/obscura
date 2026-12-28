use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

#[test]
fn scoped_id_lookup_uses_native_tree_order_and_literal_values() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    rt.run_page_init();
    let actual = rt.evaluate(r#"(() => {
        const host = document.body.appendChild(document.createElement('div'));
        const detached = document.implementation.createHTMLDocument('');
        const shadow = host.attachShadow({mode:'open'});
        return [document.createDocumentFragment(), shadow, detached].map(root => {
            const doc = root === detached ? detached : document;
            const parent = root === detached ? doc.body : root;
            const box = parent.appendChild(doc.createElement('div'));
            const first = box.appendChild(doc.createElement('b'));
            const last = parent.appendChild(doc.createElement('i'));
            first.id = last.id = 'duplicate';
            const literal = box.appendChild(doc.createElement('span'));
            literal.id = 'a"\nb\\c';
            const typeError = fn => { try { fn(); } catch (e) { return e.name === 'TypeError'; } };
            const checks = [root.getElementById('') === null, root.getElementById('duplicate') === first,
                root.getElementById(literal.id) === literal, typeError(() => root.getElementById()),
                typeError(() => root.getElementById(Symbol()))];
            parent.insertBefore(last, box);
            let calls = 0;
            Object.defineProperty(last, 'id', {get() { calls++; return 'other'; }});
            checks.push(root.getElementById('duplicate') === last, calls === 0,
                document.getElementById('duplicate') === null);
            const namespaced = box.appendChild(doc.createElement('span'));
            namespaced.setAttributeNS('urn:custom', 'id', 'ns-only');
            checks.push(root.getElementById('ns-only') === null);
            const lookup = root.getElementById;
            if (root !== detached) Object.setPrototypeOf(root, null);
            checks.push(lookup.call(root, 'duplicate') === last);
            return checks;
        });
    })()"#).unwrap();
    assert_eq!(actual, json!(vec![vec![true; 10]; 3]));
}
