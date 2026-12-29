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

#[test]
fn typed_element_links_skip_non_elements_and_preserve_wrapper_identity() {
    let mut runtime = runtime();
    let value = runtime.evaluate(r#"(() => {
        const parent = document.createElement('div');
        const fragment = document.createDocumentFragment();
        for (const count of [0,1,2,7,8,9,64]) {
            parent.innerHTML = 'before' +
                Array.from({length:count}, (_,i) => '<!--x--><span id="v'+i+'">'+i+'</span> ').join('') +
                '<!--tail-->';
            const expected = Array.from(parent.querySelectorAll('span'));
            const check = root => {
                const children = root.children;
                if (!(children instanceof HTMLCollection) || children.length !== count ||
                    root.firstElementChild !== (expected[0] || null) ||
                    root.lastElementChild !== (expected[count-1] || null)) return false;
                return expected.every((el,i) => children[i] === el &&
                    children.item(i) === el && children.namedItem('v'+i) === el);
            };
            if (!check(parent)) return 'container '+count;
            while (parent.firstChild) fragment.appendChild(parent.firstChild);
            if (!check(fragment) || parent.children.length) return 'fragment '+count;
            while (fragment.firstChild) fragment.removeChild(fragment.firstChild);
        }
        return 'ok';
    })()"#).unwrap();
    assert_eq!(value, json!("ok"));
}

#[test]
fn children_create_the_right_interfaces_before_other_wrapper_lookups() {
    let mut runtime = runtime();
    let value = runtime.evaluate(r#"(() => {
        const parent = document.createElement('div');
        const source = 'one<b>b</b><!--x--><span>s</span>two<p>p</p><div>d</div>' +
            '<input><a></a><svg><circle/></svg><ul></ul>';
        for (const extra of ['', '<em>nine</em>', '']) {
            parent.innerHTML = source + extra;
            const children = parent.children;
            const types = [Element, HTMLSpanElement, HTMLParagraphElement, HTMLDivElement,
                HTMLInputElement, HTMLAnchorElement, SVGSVGElement, HTMLUListElement];
            if (extra) types.push(Element);
            if (children.length !== types.length) return 'length';
            for (let i = 0; i < types.length; i++) {
                if (Object.getPrototypeOf(children[i]) !== types[i].prototype) return 'type '+i;
            }
            if (!(children[6].children[0] instanceof SVGCircleElement)) return 'svg';
            if (children[1] !== parent.querySelector('span')) return 'identity';
            children[1].textContent = 'after';
            parent.insertBefore(children[1], children[0]);
            if (parent.children[0] !== children[1] || parent.firstElementChild.textContent !== 'after')
                return 'mutation';
        }
        return 'ok';
    })()"#).unwrap();
    assert_eq!(value, json!("ok"));
}

#[test]
fn child_collection_snapshots_survive_nested_reads_mutation_and_exceptions() {
    let mut runtime = runtime();
    let value = runtime.evaluate(r#"(() => {
        const parent = document.createElement('div');
        parent.innerHTML = '<b>one</b><!--gap--><span>two</span><i>three</i>';
        const other = document.createElement('div');
        other.innerHTML = '<a>4</a><a>5</a><a>6</a><a>7</a>';
        const expected = Array.from(parent.querySelectorAll('*'));
        const proto = HTMLCollection.prototype;
        const marker = {};
        let nested, outer, caught = false, phase = 'nested';
        Object.defineProperty(proto, '0', {configurable:true, set(node) {
            Object.defineProperty(this, '0', {
                value:node, configurable:true, enumerable:true, writable:true
            });
            if (phase === 'nested') {
                phase = 'inside';
                nested = other.children;
                parent.removeChild(expected[2]);
            } else if (phase === 'throw') {
                throw marker;
            }
        }});
        try {
            outer = parent.children;
            phase = 'throw';
            try { void other.children; } catch (e) { caught = e === marker; }
        } finally {
            delete proto[0];
        }
        return [
            outer.length, expected.every((node,i) => outer[i] === node),
            nested.length, nested[2].textContent, caught,
            parent.children.length, parent.children[1] === expected[1],
            other.children[3] === nested[3], expected[2].parentNode === null
        ];
    })()"#).unwrap();
    assert_eq!(value, json!([3, true, 4, "6", true, 2, true, true, true]));
}

#[test]
fn child_collection_keeps_index_descriptors_named_proxy_and_intrinsic_wrappers() {
    let mut runtime = runtime();
    let value = runtime.evaluate(r#"(() => {
        const parent = document.createElement('div');
        parent.innerHTML = '<p id="first">x</p><span id="namedItem">y</span><a name="next">z</a>';
        const p = parent.firstChild;
        const span = p.nextSibling;
        const children = parent.children;
        const desc = Object.getOwnPropertyDescriptor(children, '1');
        const names = children.first === p && children.next === children[2] &&
            'first' in children && children.namedItem('namedItem') === span;
        const keys = Object.keys(children).join(',');
        const other = document.createDocumentFragment();
        other.appendChild(span);
        const moved = other.children[0];
        return [
            p instanceof HTMLParagraphElement, span instanceof HTMLSpanElement,
            p === parent.firstElementChild, moved === span, names,
            desc.value === span, desc.enumerable, desc.configurable, desc.writable,
            keys, parent.children.length, children.item(3)
        ];
    })()"#).unwrap();
    assert_eq!(value, json!([true, true, true, true, true, true, true, true, true, "0,1,2", 2, null]));
}

#[test]
fn parsed_wrappers_use_intrinsic_classes_even_with_replaced_globals() {
    let mut runtime = runtime();
    let value = runtime.evaluate(r#"(() => {
        const parent = document.createElement('div');
        parent.innerHTML = '<ol><li><strong>foo</strong><span>bar</span></li></ol>' +
            '<div><p><a>go</a></p><ul></ul></div>' +
            '<table><tbody><tr><th>h</th><td>d</td></tr></tbody></table>';
        const tags = {
            ol:HTMLOListElement, li:HTMLLIElement, strong:Element, span:HTMLSpanElement,
            div:HTMLDivElement, p:HTMLParagraphElement, a:HTMLAnchorElement,
            ul:HTMLUListElement, tbody:HTMLTableSectionElement, tr:HTMLTableRowElement,
            td:HTMLTableCellElement, th:HTMLTableCellElement,
        };
        const C = HTMLCollection;
        const names = ['HTMLCollection', 'HTMLLIElement', 'HTMLSpanElement', 'HTMLDivElement'];
        const saved = names.map(name => globalThis[name]);
        try {
            for (const name of names) globalThis[name] = () => { throw Error(name); };
            for (const [tag,ctor] of Object.entries(tags)) {
                const el = parent.querySelector(tag);
                if (Object.getPrototypeOf(el) !== ctor.prototype ||
                    !(el.children instanceof C) ||
                    parent.querySelectorAll(tag)[0] !== el) return tag;
            }
        } finally {
            names.forEach((name,i) => globalThis[name] = saved[i]);
        }
        const foreign = document.createElementNS('urn:example', 'span').cloneNode();
        return foreign instanceof HTMLSpanElement ? 'foreign' : 'ok';
    })()"#).unwrap();
    assert_eq!(value, json!("ok"));
}

#[test]
fn plain_inner_html_keeps_observers_and_removes_old_window_names() {
    let mut runtime = runtime();
    let value = runtime.evaluate(r#"(() => {
        const box = document.body.appendChild(document.createElement('div'));
        box.innerHTML = '<div id="oldNamedChild">old</div>';
        const old = window.oldNamedChild;
        const observer = new MutationObserver(() => {});
        observer.observe(box, {childList:true});
        box.innerHTML = '<div><span>new</span></div>';
        const records = observer.takeRecords();
        return [old.textContent, old.isConnected, 'oldNamedChild' in window, records.length,
            records[0].removedNodes[0] === old, records[0].addedNodes[0] === box.children[0],
            box.firstElementChild.firstElementChild.textContent];
    })()"#).unwrap();
    assert_eq!(value, json!(["old", false, false, 1, true, true, "new"]));
}

#[test]
fn repeated_markup_gets_fresh_controls_and_inert_scripts() {
    let mut runtime = runtime();
    let value = runtime.evaluate(r#"(() => {
        const box = document.body.appendChild(document.createElement('div'));
        const source = '<form><input value="initial"></form><script>globalThis.unexpectedRun=1</script>'
            + '<span>' + 'x'.repeat(1200) + '</span>';
        const observer = new MutationObserver(() => {});
        box.innerHTML = source;
        const old = box.firstElementChild;
        const input = old.elements[0];
        input.value = 'changed';
        observer.observe(box, {childList:true});
        box.innerHTML = source;
        const records = observer.takeRecords();
        const fresh = box.firstElementChild;
        const control = fresh.querySelector('input');
        document.body.appendChild(box.querySelector('script'));
        return [old !== fresh, input !== control, old.isConnected, control.value,
            input.value, control.form === fresh, fresh.elements[0] === control,
            records.length, records[0].removedNodes[0] === old, records[0].addedNodes[0] === fresh,
            'unexpectedRun' in globalThis];
    })()"#).unwrap();
    assert_eq!(value, json!([true, true, false, "initial", "changed", true, true, 1, true, true, false]));
}
