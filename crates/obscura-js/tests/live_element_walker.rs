use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(
        "<!doctype html><main>txt<!-- c --><div>A<span>B</span></div>end<p>p</p></main><aside></aside>",
    ));
    runtime.run_page_init();
    runtime
}

#[test]
fn element_walk_rechecks_links_after_edits_and_repositioning() {
    let mut rt = runtime();
    let result = rt.evaluate(r#"(() => {
        const root = document.querySelector('main');
        const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
        const first = walker.nextNode();
        const span = first.firstElementChild;
        const inserted = document.createElement('strong');
        first.insertBefore(inserted, span);
        const next = walker.nextNode();
        span.remove();
        const last = walker.nextNode();
        const end = walker.nextNode();
        const stopped = walker.currentNode === last;
        walker.currentNode = root.firstChild;
        const restarted = walker.nextNode();
        const late = document.createElement('small');
        root.appendChild(late);
        walker.currentNode = last;
        return [first.tagName, next === inserted, last.tagName, end === null, stopped,
                restarted === first, walker.nextNode() === late, walker.nextNode() === null];
    })()"#).unwrap();
    assert_eq!(result, json!(["DIV",true,"P",true,true,true,true,true]));
}

#[test]
fn element_walk_preserves_filter_pruning_and_mask_semantics() {
    let mut rt = runtime();
    let result = rt.evaluate(r#"(() => {
        const root = document.querySelector('main');
        function collect(mask, filter) {
            const walker = document.createTreeWalker(root, mask, filter);
            const output = [];
            while (walker.nextNode()) output.push(walker.currentNode.nodeName);
            return output;
        }
        return [collect(1), collect(0), collect(5),
            collect(1, {acceptNode(n) { return n.tagName === 'DIV' ? 2 : 1; }}),
            collect(1, n => n.tagName === 'DIV' ? 3 : 1)];
    })()"#).unwrap();
    assert_eq!(result, json!([["DIV","SPAN","P"],[],
        ["#text","DIV","#text","SPAN","#text","#text","P","#text"],["P"],["SPAN","P"]]));
}

#[test]
fn element_walk_observes_new_shadow_roots_without_crossing_boundaries() {
    let mut rt = runtime();
    let result = rt.evaluate(r#"(() => {
        const host = document.querySelector('div');
        const other = document.querySelector('aside');
        const initiallyEmpty = host.shadowRoot === null && other.shadowRoot === null;
        const open = host.attachShadow({mode:'open'});
        const closed = other.attachShadow({mode:'closed'});
        open.innerHTML = '<b></b>';
        closed.innerHTML = '<i></i>';
        const walk = root => document.createTreeWalker(root, 1).nextNode();
        let rejected = false;
        try { other.attachShadow({mode:'open'}); } catch(e) { rejected = e.name === 'NotSupportedError'; }
        return [initiallyEmpty, host.shadowRoot === open, other.shadowRoot === null,
            open.mode, closed.mode, walk(host).tagName, walk(open).tagName, walk(closed).tagName, rejected];
    })()"#).unwrap();
    assert_eq!(result, json!([true,true,true,"open","closed","SPAN","B","I",true]));
}
