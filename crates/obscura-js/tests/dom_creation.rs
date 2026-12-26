use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn dom_creation_lazy_text_keeps_identity_and_connected_sibling_order() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const item = document.createElement("DiV");
        item.textContent = "";
        if (item.firstChild) throw Error("empty text created a child");
        item.textContent = "naïve\0🌍";
        document.body.appendChild(item);
        const t = item.firstChild;
        const identity = t instanceof Text && t === item.childNodes[0] &&
            t.isConnected && t.parentNode === item && t.ownerDocument === document;
        t.before("before");
        t.after("after");
        t.replaceWith(document.createTextNode("middle"));
        const removed = item.replaceChild(new Text("last"), item.lastChild);
        return [item.tagName, identity, t.data, t.parentNode === null,
                removed.data, item.textContent, item.childNodes.length];
    })()"#).unwrap();
    assert_eq!(result, json!(["DIV", true, "naïve\0🌍", true, "after", "beforemiddlelast", 3]));
}

#[test]
fn dom_creation_observed_text_replacement_preserves_node_records() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const item = document.createElement('p');
        document.body.appendChild(item);
        const observer = new MutationObserver(() => {});
        observer.observe(item, {childList:true});
        item.textContent = "old";
        const old = item.firstChild;
        item.textContent = "new";
        const records = observer.takeRecords();
        return [records.length, records[0].addedNodes[0] === old,
                records[1].removedNodes[0] === old, old.parentNode === null,
                records[1].addedNodes[0] === item.firstChild, item.textContent];
    })()"#).unwrap();
    assert_eq!(result, json!([2, true, true, true, true, "new"]));
}

#[test]
fn detached_dom_build_preserves_order_reparenting_and_cycle_errors() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const list = document.createElement('ul');
        document.body.appendChild(list);
        for (let i = 0; i < 60; i++) {
            const item = document.createElement('li');
            const child = document.createElement('span');
            child.textContent = 'n' + i;
            child.setAttribute('DATA-label', 'α\0' + i);
            item.appendChild(child);
            if (child.isConnected) throw Error('premature connection');
            list.appendChild(item);
            if (!child.isConnected || child.parentNode !== item) throw Error('bad ancestry');
        }
        const first = list.firstChild, last = list.lastChild;
        const detached = document.createElement('div');
        detached.appendChild(first);
        let cycle;
        try { first.appendChild(detached); } catch (e) { cycle = e.name; }
        const valid = first.parentNode === detached && !first.firstChild.isConnected;
        list.appendChild(first);
        return [cycle, valid, list.children.length, first.previousSibling === last,
                first.firstChild.getAttribute('data-label'), last.textContent,
                list.querySelectorAll('li > span[data-label]').length];
    })()"#).unwrap();
    assert_eq!(result, json!(["HierarchyRequestError", true, 60, true, "α\x000", "n59", 60]));
}

#[test]
fn detached_attribute_and_child_writes_preserve_observers_and_reactions() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const calls = [];
        customElements.define('test-tile', class extends HTMLElement {
            static get observedAttributes() { return ['data-key']; }
            attributeChangedCallback(name, oldValue, value) { calls.push([oldValue,value]); }
            connectedCallback() { calls.push(this.isConnected); }
        });
        const tile = document.createElement('test-tile');
        const parent = document.createElement('section');
        const observer = new MutationObserver(() => {});
        observer.observe(parent, {childList:true, subtree:true, attributes:true, attributeOldValue:true});
        tile.setAttribute('data-key', 'one');
        parent.appendChild(tile);
        tile.setAttribute('data-key', 'two');
        document.body.appendChild(parent);
        const records = observer.takeRecords();
        return [calls, records.length, records[0].addedNodes[0] === tile,
                records[1].oldValue, records[1].target === tile];
    })()"#).unwrap();
    assert_eq!(result, json!([[[null,"one"],["one","two"],true],2,true,"one",true]));
}

#[test]
fn single_insertion_runs_nested_scripts_and_exposes_window_names() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const outer = document.createElement('section');
        const named = document.createElement('span');
        named.id = 'insertedMarker';
        outer.appendChild(named);
        document.body.appendChild(outer);
        const wrapper = document.createElement('div');
        const script = document.createElement('script');
        script.textContent = 'window.connectionCount=(window.connectionCount||0)+1';
        wrapper.appendChild(script);
        const before = window.connectionCount || 0;
        document.body.appendChild(wrapper);
        return [before, window.connectionCount, window.insertedMarker === named,
                document.getElementById('insertedMarker') === named];
    })()"#).unwrap();
    assert_eq!(result, json!([0,1,true,true]));
}

#[cfg(feature = "render")]
#[test]
fn table_viewport_capture_preserves_all_rows_scroll_and_geometry() {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_viewport(320.0, 160.0);
    let rows = (0..240).map(|i| format!("<tr><td>item {i}</td></tr>")).collect::<String>();
    runtime.set_dom(obscura_dom::parse_html(&format!("<!doctype html><table>{rows}</table>")));
    runtime.run_page_init();
    let capture = |rt: &ObscuraJsRuntime| rt.screenshot_prepared((320.0, 160.0), Some("about:blank")).unwrap();
    let first = capture(&runtime);
    let complete = runtime.evaluate(r#"(() => {
        const rows = document.querySelectorAll('tr');
        return rows.length === 240 && rows[239].getBoundingClientRect().top > 3000;
    })()"#).unwrap();
    assert_eq!(complete, json!(true));
    assert!(first == capture(&runtime));
    runtime.evaluate("window.scrollTo(0, 3000)").unwrap();
    assert!(first != capture(&runtime));
    runtime.evaluate("window.scrollTo(0, 0)").unwrap();
    runtime.evaluate("document.querySelector('td').textContent = 'changed'").unwrap();
    assert!(first != capture(&runtime));
}

#[test]
fn selector_lists_keep_document_order_identity_and_static_membership() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const parent = document.createElement("section");
        const fragment = document.createDocumentFragment();
        const children = Array.from({ length: 300 }, () => document.createElement("strong"));
        for (const el of children) fragment.appendChild(el);
        const detached = fragment.querySelectorAll("strong");
        parent.appendChild(fragment);
        document.body.appendChild(parent);
        const scoped = parent.querySelectorAll("strong");
        const all = document.querySelectorAll("section strong");
        children[0].remove();
        parent.prepend(children[42]);
        return [detached, scoped, all].every(list =>
            list instanceof NodeList && list.length === children.length &&
            list.item(300) === null && children.every((el, i) => list[i] === el)
        ) && fragment.querySelectorAll("strong").length === 0 &&
            document.querySelectorAll("section strong")[0] === children[42];
    })()"#).unwrap();
    assert_eq!(result, json!(true));
}
