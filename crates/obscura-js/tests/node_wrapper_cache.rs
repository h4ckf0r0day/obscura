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
            const moved = children[1];
            parent.insertBefore(moved, children[0]);
            if (parent.children[0] !== moved || children[0] !== moved || parent.firstElementChild.textContent !== 'after')
                return 'mutation';
        }
        return 'ok';
    })()"#).unwrap();
    assert_eq!(value, json!("ok"));
}

#[test]
fn child_collections_are_live_without_invoking_inherited_index_setters() {
    let mut runtime = runtime();
    let value = runtime.evaluate(r#"(() => {
        const parent = document.createElement('div');
        parent.innerHTML = '<b>one</b><!--gap--><span>two</span><i>three</i>';
        const fragment = document.createDocumentFragment();
        const nested = fragment.children;
        const proto = HTMLCollection.prototype;
        let outer, calls = 0;
        Object.defineProperty(proto, '0', {configurable:true, set() { calls++; }});
        try {
            outer = parent.children;
            fragment.appendChild(outer[0]);
        } finally {
            delete proto[0];
        }
        const result = [calls, outer === parent.children, nested === fragment.children,
            outer.length, outer[0].textContent, nested.length, nested[0].textContent];
        parent.replaceChildren(fragment);
        const roots = document.children;
        return result.concat([outer.length, outer[0].textContent, nested.length,
            roots === document.children, roots[0] === document.documentElement]);
    })()"#).unwrap();
    assert_eq!(value, json!([0,true,true,2,"two",1,"one",1,"one",0,true,true]));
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
            desc.value === span, desc.enumerable, desc.configurable, !desc.writable,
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
fn bulk_element_reads_preserve_interface_identity_scope_and_iteration_order() {
    let mut runtime = runtime();
    let value = runtime.evaluate(r#"(() => {
        document.body.innerHTML = '<section>' + '<!--c--> text <span>x</span><i>y</i>'.repeat(150)
            + '<svg><circle/></svg><input id="last"></section><span>outside</span>';
        const root = document.querySelector('section');
        const saved = globalThis.Uint32Array;
        let snapshot, children;
        try {
            globalThis.Uint32Array = () => { throw Error('replaced'); };
            snapshot = document.querySelectorAll('section > *');
            children = root.children;
        } finally {
            globalThis.Uint32Array = saved;
        }
        const scoped = root.querySelectorAll('*');
        const last = children.last;
        root.removeChild(last);
        let conversions = 0;
        const matches = document.querySelectorAll({toString(){ conversions++; return 'span'; }});
        return [
            snapshot.length, children.length, scoped.length, root.children.length,
            Array.from(children).every((n, i) => snapshot[i] === n),
            snapshot[256] instanceof HTMLSpanElement, snapshot[300] instanceof SVGSVGElement,
            last instanceof HTMLInputElement, last === snapshot[301], last.parentNode === null,
            conversions, matches.length,
            (() => { try { return document.querySelectorAll('[').length; } catch (e) { return e.name; } })()
        ];
    })()"#).unwrap();
    assert_eq!(value, json!([302,301,303,301,true,true,true,true,true,true,1,151,"SyntaxError"]));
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

#[test]
fn text_content_tracks_leaf_changes_and_mixed_descendants() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const el = document.createElement('div');
        const leaf = el.appendChild(document.createTextNode('a\0ß🌿'));
        const first = el.textContent;
        leaf.data = '新';
        const changed = el.textContent;
        const comment = el.appendChild(document.createComment('not text'));
        el.appendChild(document.createElement('i')).textContent = 'é';
        const nested = el.textContent;
        el.replaceChildren();
        return [first, changed, comment.textContent, nested, el.textContent];
    })()"#).unwrap();
    assert_eq!(result, json!(["a\0ß🌿", "新", "not text", "新é", ""]));
}

#[test]
fn repeated_child_index_refreshes_after_mutation_and_expands_for_iteration() {
    let mut rt = runtime();
    let result = rt.evaluate(r#"(() => {
        const p = document.createElement('section');
        p.innerHTML = '<span>A</span><span>B</span>';
        const list = p.children;
        const first = list[1];
        const stable = list[1] === first;
        first.remove();
        const missing = list[1] === undefined;
        p.appendChild(document.createElement('i')).textContent = 'C';
        return [stable, missing, list[1].textContent, list[0].textContent,
            list.length, Array.from(list, e => e.textContent)];
    })()"#).unwrap();
    assert_eq!(result, json!([true, true, "C", "A", 2, ["A", "C"]]));
}

#[test]
fn retained_children_follow_native_edits_and_borrowed_getters() {
    let mut rt = runtime();
    let result = rt.evaluate(r#"(() => {
        document.body.innerHTML = '<section id=p><span id=x></span></section><div id=q></div>';
        const p = document.getElementById('p');
        const q = document.getElementById('q');
        const previous = globalThis.retained = p.children;
        const current = globalThis.destination = q.children;
        const frame = document.createElement('iframe');
        document.body.appendChild(frame);
        const foreign = frame.contentDocument.createElement('p');
        const getter = Object.getOwnPropertyDescriptor(Element.prototype, 'children').get;
        const borrowed = getter.call(foreign);
        foreign.innerHTML = '<i id=inside></i>';
        return [borrowed === foreign.children, borrowed.inside === foreign.firstElementChild,
            previous.length, previous.x === p.firstElementChild, current.length];
    })()"#).unwrap();
    assert_eq!(result, json!([true,true,1,true,0]));
    rt.with_dom(|dom| {
        dom.append_child(dom.get_element_by_id("q").unwrap(), dom.get_element_by_id("x").unwrap());
    }).unwrap();
    let result = rt.evaluate(r#"[retained.length, 'x' in retained, destination.length,
        destination.x === document.getElementById('x'), destination.item(0) === destination.x]"#).unwrap();
    assert_eq!(result, json!([0,false,1,true,true]));
}
