use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        "<!doctype html><body><main></main></body>",
    ));
    rt.run_page_init();
    rt
}

#[test]
fn replace_children_rejects_detached_ancestors_before_removing_anything() {
    let result = runtime()
        .evaluate(
            r#"(() => {
        const parent = document.createElement('div');
        const inner = parent.appendChild(document.createElement('span'));
        const child = inner.appendChild(document.createElement('i'));
        const observer = new MutationObserver(() => {});
        observer.observe(inner, {childList: true});
        let error;
        try { inner.replaceChildren(parent); } catch (e) { error = e.name; }
        return [error, inner.firstChild === child, child.parentNode === inner,
                parent.firstChild === inner, observer.takeRecords().length];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!(["HierarchyRequestError", true, true, true, 0])
    );
}

#[test]
fn connected_mutations_use_tree_links_and_node_kinds_despite_page_overrides() {
    let result = runtime()
        .evaluate(
            r#"(() => {
        const main = document.querySelector('main');
        const el = name => document.createElement(name);
        const child = main.appendChild(el('b'));
        Object.defineProperty(child, 'parentNode', {value: document});
        child.before(el('i'));
        child.after(el('u'));
        child.replaceWith(el('s'));
        const order = main.innerHTML;
        const old = main.lastChild;
        const nested = old.appendChild(el('b'));
        Object.defineProperty(old, 'nextSibling', {value: nested});
        main.replaceChild(el('em'), old);
        const after = [main.innerHTML, old.innerHTML];
        Object.defineProperty(nested, 'nodeType', {value: 9});
        main.appendChild(nested);
        Object.defineProperty(nested, 'parentNode', {value: null});
        nested.remove();
        return [order, after, main.innerHTML, old.innerHTML, nested.isConnected];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([
            "<i></i><s></s><u></u>",
            ["<i></i><s></s><em></em>", "<b></b>"],
            "<i></i><s></s><em></em>",
            "",
            false
        ])
    );
}

#[test]
fn reinserting_a_node_reports_its_actual_neighbors() {
    let result = runtime()
        .evaluate(
            r#"(() => {
        const main = document.querySelector('main');
        main.innerHTML = '<a></a><b></b><i></i>';
        const [a, b, i] = main.childNodes;
        const observer = new MutationObserver(() => {});
        observer.observe(main, {childList: true});
        return [
            () => main.insertBefore(b, b), () => b.before(b), () => b.after(b),
            () => main.appendChild(i)
        ].map((move, index) => {
            move();
            const [removal, insertion] = observer.takeRecords();
            const moved = index === 3 ? i : b;
            return removal.removedNodes[0] === moved && insertion.addedNodes[0] === moved
                && insertion.previousSibling === (index === 3 ? b : a)
                && insertion.nextSibling === (index === 3 ? null : i);
        });
    })()"#,
        )
        .unwrap();
    assert_eq!(result, json!([true, true, true, true]));
}

#[test]
fn moving_existing_siblings_converts_object_arguments_only_once() {
    let result = runtime()
        .evaluate(
            r#"(() => {
        const main = document.querySelector('main');
        return ['append', 'prepend', 'before', 'after'].map(method => {
            main.innerHTML = '<a></a><b></b><i></i>';
            const [a, b] = main.childNodes;
            let calls = 0;
            const obj = {toString() { calls++; return 'x'; }};
            const target = method === 'before' || method === 'after' ? b : main;
            target[method](obj, b, a);
            return [calls, main.innerHTML];
        });
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([
            [1, "<i></i>x<b></b><a></a>"],
            [1, "x<b></b><a></a><i></i>"],
            [1, "x<b></b><a></a><i></i>"],
            [1, "x<b></b><a></a><i></i>"]
        ])
    );
}

#[test]
fn document_replace_children_excludes_outgoing_children_from_validation() {
    let result = runtime()
        .evaluate(
            r#"(() => {
        return ['element', 'fragment', 'doctype', 'pair', 'text'].map(kind => {
            const doc = document.implementation.createHTMLDocument('title');
            const original = doc.documentElement;
            const doctype = doc.doctype;
            const el = doc.createElement('a');
            let node = el;
            if (kind === 'doctype') node = doctype.cloneNode();
            if (kind === 'text') node = doc.createTextNode('invalid');
            if (kind === 'fragment' || kind === 'pair') {
                node = doc.createDocumentFragment();
                node.appendChild(el);
                if (kind === 'pair') node.appendChild(doc.createElement('b'));
            }
            try {
                doc.replaceChildren(node);
                return [doc.childNodes.length, doc.firstChild === (kind === 'doctype' ? node : el)];
            } catch (e) {
                return [e.name, doc.documentElement === original && doc.doctype === doctype];
            }
        });
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([
            [1, true],
            [1, true],
            [1, true],
            ["HierarchyRequestError", true],
            ["HierarchyRequestError", true]
        ])
    );
}

#[test]
fn outer_html_replaces_in_parent_context_and_keeps_scripts_inert() {
    let result = runtime()
        .evaluate(
            r#"(() => {
        const main = document.querySelector('main');
        main.innerHTML = '<table><tbody><tr id="old"><td>before</td></tr></tbody></table>';
        const old = document.getElementById('old'), parent = old.parentNode;
        const observer = new MutationObserver(() => {});
        observer.observe(parent, {childList: true});
        old.outerHTML = '<tr id="new"><td>after</td></tr><tr><td>end</td></tr>';
        const rows = parent.children;
        const records = observer.takeRecords();
        old.outerHTML = '<p>ignored</p>';
        const replacement = document.getElementById('new');
        replacement.firstChild.outerHTML = '<td><script>globalThis.executed = true</script></td>';
        replacement.outerHTML = null;
        let error;
        try { document.documentElement.outerHTML = ''; } catch (e) { error = e.name; }
        return [old.textContent, old.isConnected, document.getElementById('old') === null,
            records.length, records[0].removedNodes[0] === old, records[0].addedNodes.length,
            records[0].addedNodes[0] === replacement, replacement.localName, !!globalThis.executed,
            document.getElementById('new') === null, rows.length, rows[0].textContent, error];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!(["before", false, true, 1, true, 2, true, "tr", false, true, 1, "end", "NoModificationAllowedError"])
    );
}

#[test]
fn frozen_eager_and_parsed_nodes_keep_live_tree_state_during_replacement() {
    let result = runtime()
        .evaluate(
            r#"(() => {
        const main = document.querySelector('main');
        main.innerHTML = '<span></span>';
        const rows = [main.firstChild, document.createElement('input'), document.createTextNode('text')];
        return rows.map(node => {
            Object.freeze(node);
            main.appendChild(node);
            const attached = node.isConnected && node.parentNode === main;
            if (node.nodeType === 1) node.outerHTML = '<i></i>';
            else main.replaceChild(document.createElement('i'), node);
            const detached = !node.isConnected && node.parentNode === null;
            const replaced = main.lastChild.localName === 'i';
            main.appendChild(node);
            return attached && detached && replaced && main.lastChild === node &&
                node.isConnected && node.parentNode === main;
        });
    })()"#,
        )
        .unwrap();
    assert_eq!(result, json!([true, true, true]));
}
