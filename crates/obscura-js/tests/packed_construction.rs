use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(
        "<!doctype html><body><table><tbody id='rows'></tbody></table></body>",
    ));
    runtime.run_page_init();
    runtime
}

#[test]
fn connected_batches_reach_native_dom_before_the_next_script() {
    let mut runtime = runtime();
    runtime.evaluate_script(r#"(() => {
        const parent = document.getElementById('rows');
        window.pairs = [];
        for (let i = 0; i < 5000; i++) {
            const row = document.createElement('tr');
            const cell = document.createElement('td');
            cell.textContent = 'row ' + i;
            cell.setAttribute('data-i', String(i));
            row.appendChild(cell);
            parent.appendChild(row);
            pairs.push([row, cell]);
        }
    })()"#).unwrap();

    // A JS read could trigger materialization and mask a missing end-of-script flush.
    runtime.with_dom(|dom| {
        let rows = dom.children(dom.get_element_by_id("rows").unwrap());
        assert_eq!(rows.len(), 5000);
        for i in [0, 127, 1024, 4095, 4999] {
            let cells = dom.children(rows[i]);
            assert_eq!(cells.len(), 1);
            assert_eq!(dom.text_content(cells[0]), format!("row {i}"));
            let cell = dom.get_node(cells[0]).unwrap();
            assert_eq!(cell.get_attribute("data-i"), Some(i.to_string().as_str()));
        }
    }).unwrap();

    let result = runtime.evaluate_script(r#"(() => {
        const found = document.querySelectorAll('tbody > tr > td');
        for (let i = 0; i < pairs.length; i++) {
            const [row, cell] = pairs[i];
            if (found[i] !== cell || cell.parentNode !== row || !cell.isConnected ||
                cell.textContent !== 'row ' + i || cell.getAttribute('data-i') !== String(i))
                throw Error('lost cell ' + i);
        }
        const [row, cell] = pairs[2048];
        const text = cell.firstChild;
        row.remove();
        cell.textContent = 'edited';
        cell.setAttribute('data-i', 'changed');
        document.getElementById('rows').appendChild(row);
        return [found.length, found[2048] === cell, row.previousSibling === pairs[4999][0],
                text.parentNode === null, text.data, row.textContent, cell.dataset.i];
    })()"#).unwrap();
    assert_eq!(result, json!([5000, true, true, true, "row 2048", "edited", "changed"]));
}

#[test]
fn uninterrupted_writes_match_observed_non_table_construction() {
    let mut runtime = runtime();
    let result = runtime.evaluate_script(r#"(() => {
        function build(observe) {
            const list = document.body.appendChild(document.createElement('ul'));
            const observer = new MutationObserver(() => {});
            const values = [0, -0, false, true, 42n, null, undefined, '', 'é\0🍵', '<b>&'];
            const refs = [];
            for (const value of values) {
                const item = document.createElement('li');
                const label = document.createElement('span');
                if (observe) observer.observe(label, {attributes:true, childList:true});
                label.textContent = value;
                label.setAttribute('data-key', value);
                item.appendChild(label);
                list.appendChild(item);
                refs.push(label);
            }
            const records = observer.takeRecords();
            observer.disconnect();
            for (let i = 0; i < values.length; i++) {
                const label = refs[i], value = values[i], text = value == null ? '' : String(value);
                if (list.children[i].firstChild !== label || label.textContent !== text ||
                    label.childNodes.length !== Number(text !== '') ||
                    label.getAttribute('data-key') !== String(value))
                    throw Error('wrong value ' + i);
            }
            return [list.outerHTML, records.length];
        }
        const normal = build(false), observed = build(true);
        return [normal[0] === observed[0], normal[1], observed[1]];
    })()"#).unwrap();
    assert_eq!(result, json!([true, 0, 17]));
}

#[test]
fn abrupt_exit_keeps_completed_writes_and_detached_wrappers() {
    let mut runtime = runtime();
    let error = runtime.evaluate_script(r#"(() => {
        const rows = document.getElementById('rows');
        const row = document.createElement('tr');
        const cell = document.createElement('td');
        cell.textContent = 'saved';
        cell.setAttribute('data-i', '0');
        row.appendChild(cell);
        rows.appendChild(row);
        window.partial = document.createElement('td');
        partial.textContent = 'pending';
        partial.setAttribute('data-i', { toString() {
            if (rows.firstChild !== row || cell.firstChild.data !== 'saved')
                throw Error('reentrant read failed');
            partial.setAttribute('data-i', 'inner');
            throw Error('conversion interrupted');
        }});
    })()"#).unwrap_err();
    assert!(error.contains("conversion interrupted"), "{error}");
    runtime.with_dom(|dom| {
        let rows = dom.get_element_by_id("rows").unwrap();
        assert_eq!(dom.children(rows).len(), 1);
        assert_eq!(dom.text_content(rows), "saved");
    }).unwrap();

    let result = runtime.evaluate_script(r#"(() => {
        const row = document.getElementById('rows').firstChild;
        const before = [partial.isConnected, partial.parentNode, partial.dataset.i];
        const text = partial.firstChild;
        row.appendChild(partial);
        let cycle;
        try { partial.appendChild(row); } catch (e) { cycle = e.name; }
        return [before, cycle, row.lastChild === partial, partial.firstChild === text,
                text.isConnected, row.textContent];
    })()"#).unwrap();
    assert_eq!(result, json!([[false, null, "inner"], "HierarchyRequestError", true, true, true, "savedpending"]));
}

#[test]
fn observing_mid_build_preserves_mutation_order_and_live_lists() {
    let mut runtime = runtime();
    let result = runtime.evaluate_script(r#"(() => {
        const parent = document.getElementById('rows');
        const a = parent.appendChild(document.createElement('tr'));
        const row = document.createElement('tr');
        const cell = document.createElement('td');
        cell.textContent = 'first';
        cell.setAttribute('data-i', 'a');
        row.appendChild(cell);
        const live = parent.childNodes;
        const initial = live.length;
        const observer = new MutationObserver(() => {});
        observer.observe(parent, {subtree:true, childList:true, attributeOldValue:true});
        const same = parent.appendChild(row) === row && live[1] === row;
        const old = cell.firstChild;
        cell.setAttribute('DATA-I', 'b');
        cell.textContent = 'second';
        const end = document.createElement('tr');
        row.after(end);
        const records = observer.takeRecords();
        observer.disconnect();
        const [append, attr, replace, after] = records;
        row.before(end);
        a.replaceWith(row);
        const removed = parent.replaceChild(a, end);
        return [initial, same, records.length, append.target === parent,
                append.addedNodes[0] === row, append.previousSibling === a,
                attr.target === cell, attr.attributeName, attr.oldValue,
                replace.removedNodes[0] === old, replace.addedNodes[0] === cell.firstChild,
                after.previousSibling === row, after.addedNodes[0] === end,
                live.length, live[0] === row, live[1] === a, removed === end, cell.dataset.i];
    })()"#).unwrap();
    assert_eq!(result, json!([1, true, 4, true, true, true, true, "data-i", "a",
                              true, true, true, true, 2, true, true, true, "b"]));
}

#[test]
fn custom_element_reaction_reads_and_mutates_newly_connected_subtree() {
    let mut runtime = runtime();
    let result = runtime.evaluate_script(r#"(() => {
        const log = [];
        const box = document.createElement('section');
        const title = document.createElement('span');
        title.textContent = 'heading';
        title.setAttribute('data-value', 'ready');
        box.appendChild(title);
        customElements.define('construction-probe', class extends HTMLElement {
            static get observedAttributes() { return ['data-copy']; }
            connectedCallback() {
                const label = document.querySelector('section > span[data-value]');
                log.push(label === title, this.previousSibling === label, label.textContent);
                this.setAttribute('data-copy', label.dataset.value);
                const next = document.createElement('em');
                next.textContent = 'tail';
                box.appendChild(next);
            }
            attributeChangedCallback(name, old, value) {
                log.push(old, value, this.isConnected);
            }
        });
        const probe = document.createElement('construction-probe');
        box.appendChild(probe);
        const before = log.length;
        document.body.appendChild(box);
        return [before, log, box.lastChild === probe.nextSibling, box.textContent];
    })()"#).unwrap();
    assert_eq!(result, json!([0, [true, true, "heading", null, "ready", true], true, "headingtail"]));
}

#[test]
fn interleaved_detached_subtrees_survive_reads_cloning_and_fragment_transfer() {
    let mut runtime = runtime();
    let result = runtime.evaluate_script(r#"(() => {
        const left = document.createElement('article');
        const right = document.createElement('article');
        const a = document.createElement('span');
        const b = document.createElement('span');
        const refs = new WeakMap([[a, 'a'], [b, 'b']]);
        b.setAttribute('data-part', 'b');
        a.textContent = 'left';
        b.textContent = 'right';
        a.setAttribute('data-part', 'a');
        right.appendChild(b);
        left.appendChild(a);
        const fragment = document.createDocumentFragment();
        fragment.appendChild(right);
        const copy = left.cloneNode(true);
        fragment.appendChild(left);
        const found = fragment.querySelectorAll('article > span');
        const before = [a.isConnected, b.isConnected, refs.get(found[0]), refs.get(found[1])];
        const text = a.firstChild;
        a.setAttribute('data-part', 'edited');
        text.data = 'changed';
        document.body.appendChild(fragment);
        const original = document.querySelector('article > span[data-part="edited"]');
        return [before, fragment.childNodes.length, right.nextSibling === left,
                original === a, original.firstChild === text, text.isConnected,
                left.textContent, copy.firstChild !== a, copy.firstChild.dataset.part,
                copy.textContent, copy.isConnected];
    })()"#).unwrap();
    assert_eq!(result, json!([[false, false, "b", "a"], 0, true, true, true, true,
                              "changed", true, "a", "left", false]));
}

#[test]
fn attribute_old_values_are_sampled_after_reentrant_conversion() {
    let mut runtime = runtime();
    let result = runtime.evaluate_script(r#"(() => {
        const cell = document.createElement('td');
        cell.setAttribute('data-i', 'first');
        const observer = new MutationObserver(() => {});
        let calls = 0;
        cell.setAttribute('data-i', { toString() {
            calls++;
            observer.observe(cell, {attributes:true, attributeOldValue:true});
            return 'second';
        }});
        cell.setAttribute('data-i', { toString() {
            calls++;
            cell.setAttribute('data-i', 'third');
            return 'last';
        }});
        const records = observer.takeRecords();
        observer.disconnect();
        return [calls, records.map(r => r.oldValue), cell.dataset.i];
    })()"#).unwrap();
    assert_eq!(result, json!([2, ["first", "second", "third"], "last"]));
}

#[test]
fn symbols_throw_before_mutating_text_or_attributes() {
    let mut runtime = runtime();
    let result = runtime.evaluate_script(r#"(() => {
        const cell = document.createElement('td');
        cell.textContent = 'kept';
        cell.setAttribute('data-i', 'original');
        const text = cell.firstChild;
        const errors = [];
        try { cell.textContent = Symbol('text'); } catch (e) { errors.push(e instanceof TypeError); }
        try { cell.setAttribute('data-i', Symbol('value')); } catch (e) { errors.push(e instanceof TypeError); }
        return [errors, text === cell.firstChild, cell.textContent, cell.dataset.i];
    })()"#).unwrap();
    assert_eq!(result, json!([[true, true], true, "kept", "original"]));
}

#[test]
fn sealed_detached_wrappers_keep_their_identity_after_insertion() {
    let mut runtime = runtime();
    let result = runtime.evaluate_script(r#"(() => {
        const row = Object.seal(document.createElement('tr'));
        const cell = Object.seal(document.createElement('td'));
        cell.textContent = 'sealed';
        cell.setAttribute('data-i', '1');
        row.appendChild(cell);
        document.getElementById('rows').appendChild(row);
        const found = document.querySelector('td');
        return [found === cell, found.parentNode === row, found.firstChild.isConnected,
                found.textContent, found.getAttribute('data-i')];
    })()"#).unwrap();
    assert_eq!(result, json!([true, true, true, "sealed", "1"]));
}

#[test]
fn packet_rollover_and_earlier_reads_keep_each_wrapper_and_payload_distinct() {
    let mut runtime = runtime();
    let result = runtime.evaluate_script(r#"(() => {
        // Fill a word with the high bit set, then read the first wrapper of
        // the next word while its last wrapper still has a pending payload.
        const tags = ['div', 'span', 'p', 'ul', 'table', 'thead', 'tbody', 'tfoot',
                      'tr', 'td', 'th', 'caption', 'h1', 'h2', 'pre'];
        const nodes = tags.map(tag => document.createElement(tag));
        const tail = nodes[14];
        tail.textContent = 'last';
        tail.setAttribute('data-index', '14');
        const earlier = nodes[8].childNodes;
        const extra = document.createElement('h4');
        nodes[8].appendChild(extra);
        const fragment = document.createDocumentFragment();
        for (const node of nodes) fragment.appendChild(node);
        for (let i = 0; i < nodes.length; i++) {
            const found = fragment.querySelector(tags[i]);
            if (found !== nodes[i] || found.getAttribute('data-index') !== (i === 14 ? '14' : null))
                throw Error('wrong node or payload at ' + i);
        }
        return [fragment.childNodes.length, earlier.length, earlier[0] === extra,
                extra instanceof HTMLHeadingElement, tail.firstChild.data, fragment.textContent];
    })()"#).unwrap();
    assert_eq!(result, json!([15, 1, true, true, "last", "last"]));
}

#[test]
fn frozen_wrappers_can_be_moved_with_an_observer_registered_mid_build() {
    let mut runtime = runtime();
    let result = runtime.evaluate_script(r#"(() => {
        const container = Object.freeze(document.createElement('div'));
        const leaf = Object.freeze(document.createElement('span'));
        leaf.textContent = 'ready';
        const observer = new MutationObserver(() => {});
        observer.observe(container, {childList: true});
        container.appendChild(leaf);
        document.body.appendChild(container);
        const first = leaf.isConnected && leaf.parentNode === container;
        container.removeChild(leaf);
        const removed = !leaf.isConnected && leaf.parentNode === null;
        container.appendChild(leaf);
        return [first, removed, container.firstChild === leaf, leaf.textContent,
                observer.takeRecords().map(r => [r.addedNodes.length, r.removedNodes.length])];
    })()"#).unwrap();
    assert_eq!(result, json!([true, true, true, "ready", [[1, 0], [0, 1], [1, 0]]]));
}
