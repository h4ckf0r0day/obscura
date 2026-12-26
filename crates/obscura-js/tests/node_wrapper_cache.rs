use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn wrapper_identity_survives_page_boundaries_and_reparenting() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const parent = document.createElement('div');
        const nodes = [];
        for (let i = 0; i < 800; i++) {
            const item = document.createElement('span');
            item.marker = i;
            nodes.push(parent.appendChild(item));
        }
        const fragment = document.createDocumentFragment();
        fragment.appendChild(parent);
        document.body.appendChild(fragment);
        const found = document.querySelectorAll('span');
        const matches = nodes.every((n, i) => found[i] === n && n.marker === i &&
            n.parentNode === parent && parent.childNodes[i] === n);
        const moved = nodes[512];
        fragment.appendChild(moved);
        return [found.length, matches, fragment.firstChild === moved,
            moved.parentNode === fragment, nodes[511].nextSibling === nodes[513]];
    })()"#).unwrap();
    assert_eq!(result, json!([800,true,true,true,true]));
}

#[test]
fn wrapper_cache_ignores_inherited_indices_and_keeps_sparse_ids_distinct() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const make = () => document.createElement('div');
        const next = make()._nid + 1;
        let reads = 0, writes = 0, fresh, sparse;
        const trap = {
            configurable: true,
            get() { reads++; return {}; },
            set() { writes++; },
        };
        Object.defineProperty(Array.prototype, next, trap);
        Object.defineProperty(Object.prototype, next + 1, trap);
        try {
            fresh = make();
            sparse = make();
        } finally {
            delete Array.prototype[next];
            delete Object.prototype[next + 1];
        }
        const wrap = globalThis.__obscura_wrapNode;
        const high = wrap(0x7ffffe);
        const far = wrap(0xfffffffe);
        return [reads, writes, wrap(next) === fresh, wrap(next+1) === sparse,
            high !== far, wrap(0x7ffffe) === high, wrap(0xfffffffe) === far];
    })()"#).unwrap();
    assert_eq!(result, json!([0,0,true,true,true,true,true]));
}

#[test]
fn canonical_select_receiver_rejects_string_and_wrapping_numeric_ids() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const select = document.createElement('select');
        const id = select._nid;
        const rejected = [String(id), id + 2**32, id + 0.25].map(fake => {
            select._nid = fake;
            try { void select.length; return false; }
            catch (e) { return e instanceof TypeError; }
            finally { select._nid = id; }
        });
        return [rejected, select.length];
    })()"#).unwrap();
    assert_eq!(result, json!([[true,true,true],0]));
}
