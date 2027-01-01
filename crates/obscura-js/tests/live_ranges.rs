use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn static_range_validates_dictionary_members_before_node_types() {
    let result = runtime().evaluate(r#"(() => {
        const pi = document.createProcessingInstruction('demo', 'abc');
        const init = {startContainer:pi, startOffset:1, endContainer:pi, endOffset:1};
        const seen = [];
        const fixed = new StaticRange(new Proxy(init, {
            get(target, key) { seen.push(key); return target[key]; }
        }));
        pi.data = '';
        const error = callback => { try { callback(); } catch (e) { return e.name; } };
        return [fixed instanceof AbstractRange, new Range() instanceof AbstractRange,
            fixed.startContainer === pi, fixed.collapsed, fixed.startOffset, seen,
            error(() => new AbstractRange()),
            ...[{startOffset:undefined}, {endOffset:undefined}, {startContainer:{}},
                {startContainer:document.doctype, endOffset:undefined},
                {startContainer:document.doctype}, {endContainer:document.createAttribute('x')}]
                .map(change => error(() => new StaticRange({...init, ...change})))];
    })()"#).unwrap();
    assert_eq!(result, json!([true, true, true, true, 1,
        ["endContainer", "endOffset", "startContainer", "startOffset"],
        "TypeError", "TypeError", "TypeError", "TypeError", "TypeError",
        "InvalidNodeTypeError", "InvalidNodeTypeError"]));
}

#[test]
fn range_string_uses_the_selected_tree_interval_and_intrinsic_text() {
    let result = runtime().evaluate(r#"(() => {
        const root = document.createElement('div');
        root.innerHTML = 'before<b>ab😀</b><i></i><!--ignored--><em>ef</em>after';
        const start = root.querySelector('b').firstChild;
        const end = root.querySelector('em').firstChild;
        const pi = document.createProcessingInstruction('demo', 'ignored');
        root.insertBefore(pi, end.parentNode);
        const fail = () => { throw new Error('author getter invoked'); };
        Object.defineProperty(start, 'data', {get:fail});
        Object.defineProperty(root, 'childNodes', {get:fail});
        const r = document.createRange();
        r.selectNodeContents(root);
        const full = String(r);
        r.setStart(start, 1); r.setEnd(end, 1);
        const split = String(r);
        r.setEnd(pi, 2);
        const prefix = String(r);
        r.setStart(root, 2); r.setEnd(root, 5);
        const empty = String(r);
        r.collapse(true);
        return [full, split, prefix, empty, String(r)];
    })()"#).unwrap();
    assert_eq!(result, json!(["beforeab😀efafter", "b😀e", "b😀", "", ""]));
}

#[test]
fn live_boundaries_follow_insertions_moves_and_removals() {
    let result = runtime().evaluate(r#"(() => {
        const make = () => {
            const host = document.createElement('main');
            host.innerHTML = '<b>ABCD</b><i>EFGH</i><em>IJKL</em>';
            const r = new Range();
            r.setStart(host, 1);
            r.setEnd(host, 2);
            return [host, r, ...host.children];
        };
        return [
            host => host.append('x'), host => host.prepend('x'),
            (_, a, b) => b.before('x'), (_, a, b) => b.after('x'),
            (host, a, b, c) => host.insertBefore(c, a), (host, a) => host.append(a),
            (_, a) => a.remove(), (_, a, b) => b.remove(), host => host.replaceChildren()
        ].map(change => {
            const [host, r, a, b, c] = make();
            change(host, a, b, c);
            return [r.startOffset, r.endOffset, String(r)];
        });
    })()"#).unwrap();
    assert_eq!(result, json!([
        [1, 2, "EFGH"], [2, 3, "EFGH"], [1, 3, "xEFGH"], [1, 2, "EFGH"],
        [2, 3, "EFGH"], [0, 1, "EFGH"], [0, 1, "EFGH"], [1, 1, ""], [0, 0, ""]
    ]));
}

#[test]
fn removed_subtrees_retarget_live_ranges_and_leave_static_points_alone() {
    let result = runtime().evaluate(r#"(() => {
        return ['remove', 'move', 'replace', 'markup', 'text'].map(change => {
            const host = document.createElement('div');
            const branch = document.createElement('section');
            branch.innerHTML = '<b>abc</b>';
            const text = branch.firstChild.firstChild;
            const r = document.createRange();
            r.selectNodeContents(text);
            const clone = r.cloneRange();
            const fixed = new StaticRange({startContainer:text, startOffset:0, endContainer:text, endOffset:3});
            host.append('prefix');
            host.appendChild(branch);
            if (change === 'remove') branch.remove();
            if (change === 'move') host.appendChild(branch);
            if (change === 'replace') branch.outerHTML = '<i>xyz</i>';
            if (change === 'markup') host.innerHTML = '<i>xyz</i>';
            if (change === 'text') host.textContent = 'xyz';
            const result = [r.startContainer === host && r.collapsed, r.startOffset,
                clone.startContainer === host && clone.collapsed, fixed.endContainer === text && fixed.endOffset === 3];
            host.prepend('x');
            return [...result, r.startOffset];
        });
    })()"#).unwrap();
    assert_eq!(result, json!([
        [true, 1, true, true, 2], [true, 1, true, true, 2], [true, 1, true, true, 2],
        [true, 0, true, true, 0], [true, 0, true, true, 0]
    ]));
}

#[test]
fn character_data_updates_boundaries_by_replaced_utf16_span() {
    let result = runtime().evaluate(r#"(() => {
        return [
            t => t.insertData(1, 'xy'), t => t.deleteData(0, 2), t => t.replaceData(0, 2, 'xy'),
            t => t.data = 'xy', t => t.appendData('x'), t => t.insertData(0, '🍵'),
            t => t.textContent = '', t => t.nodeValue = 'other'
        ].map(change => {
            const t = document.createTextNode('EFGH');
            const r = new Range();
            r.setStart(t, 1); r.setEnd(t, 3);
            change(t);
            return [r.startOffset, r.endOffset, String(r)];
        });
    })()"#).unwrap();
    assert_eq!(result, json!([
        [1, 5, "xyFG"], [0, 1, "G"], [0, 3, "xyG"], [0, 0, ""],
        [1, 3, "FG"], [3, 5, "FG"], [0, 0, ""], [0, 0, ""]
    ]));
}

#[test]
fn split_and_normalize_transfer_text_and_parent_boundaries() {
    let result = runtime().evaluate(r#"(() => {
        const host = document.createElement('div');
        const head = host.appendChild(document.createTextNode('EFGH'));
        const selected = new Range(), after = new Range(), seam = new Range();
        selected.setStart(head, 1); selected.setEnd(head, 3);
        after.setStart(host, 1); after.collapse(true);
        const tail = head.splitText(2);
        const split = [selected.startContainer === head, selected.endContainer === tail,
            selected.endOffset, String(selected), after.startOffset];
        seam.setStart(host, 1); seam.collapse(true);
        const last = new Range();
        last.selectNodeContents(tail);
        host.normalize();
        return [split, selected.endContainer === head, selected.endOffset, String(selected),
            seam.startContainer === head, seam.startOffset, after.startOffset,
            last.startContainer === head, last.startOffset, last.endOffset, String(last)];
    })()"#).unwrap();
    assert_eq!(result, json!([[true, true, 1, "FG", 2], true, 3, "FG", true, 2, 1, true, 2, 4, "GH"]));
}
