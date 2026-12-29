use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body><main></main><input></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn initial_attachment_connects_chains_branches_and_hosted_shadow_trees() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const target = document.querySelector('main');
        const input = document.querySelector('input');
        input.focus();
        const outer = document.createElement('section');
        let leaf = outer;
        for (let i = 0; i < 32; i++) {
            leaf = leaf.appendChild(document.createElement('div'));
        }
        const a = leaf.appendChild(document.createElement('span'));
        const b = leaf.appendChild(document.createElement('span'));
        a.textContent = 'left';
        b.textContent = 'right';
        const shadow = b.attachShadow({mode:'open'});
        const label = shadow.appendChild(document.createElement('em'));
        const nodes = [outer, leaf, a, b, a.firstChild, b.firstChild, shadow, label];
        const connected = () => nodes.every(n => n.isConnected);
        const disconnected = () => nodes.every(n => !n.isConnected);
        const before = disconnected();
        const same = target.appendChild(outer) === outer;
        const during = connected();
        let cycle = false;
        try { label.appendChild(outer); } catch (e) { cycle = e.name === 'HierarchyRequestError'; }
        target.removeChild(outer);
        const removed = disconnected();
        target.appendChild(document.createElement('aside'));
        target.insertBefore(outer, target.firstChild);
        return [before, same, during, cycle, removed, connected(), target.firstChild === outer,
                a.nextSibling === b, b.previousSibling === a, document.activeElement === input];
    })()"#).unwrap();
    assert_eq!(result, json!([true,true,true,true,true,true,true,true,true,true]));
}

#[test]
fn initial_attachment_preserves_form_ownership_and_live_child_nodes() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const target = document.querySelector('main');
        const form = target.appendChild(document.createElement('form'));
        const rows = form.childNodes;
        const before = [form.elements.length, rows.length];
        const field = document.createElement('input');
        const box = document.createElement('div');
        box.appendChild(field);
        const unowned = field.form === null;
        form.appendChild(box);
        const added = [field.form === form, form.elements.length, form.elements[0] === field,
                       rows.length, rows[0] === box];
        target.appendChild(box);
        return [before, unowned, added, field.form === null, form.elements.length, rows.length];
    })()"#).unwrap();
    assert_eq!(result, json!([[0,0],true,[true,1,true,1,true],true,0,0]));
}

#[test]
fn initial_text_rechecks_children_and_observers_after_value_coercion() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const el = document.createElement('div');
        el.textContent = 'first';
        const first = el.firstChild;
        el.textContent = {toString() {
            el.appendChild(document.createElement('span'));
            return 'second';
        }};
        const oneChild = first.parentNode === null && el.childNodes.length === 1;
        const second = el.firstChild;
        const observer = new MutationObserver(() => {});
        el.textContent = {toString() {
            observer.observe(el, {childList:true});
            return 'third';
        }};
        const records = observer.takeRecords();
        return [oneChild, second.data, records.length, records[0].removedNodes[0] === second,
                records[0].addedNodes[0] === el.firstChild, el.textContent];
    })()"#).unwrap();
    assert_eq!(result, json!([true,"second",1,true,true,"third"]));
}

#[test]
fn initial_attachment_keeps_template_content_inert_and_styles_live() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const target = document.querySelector('main');
        let missing = false;
        try { target.appendChild(); } catch (e) { missing = e instanceof TypeError; }
        const outer = document.createElement('div');
        const style = document.createElement('style');
        style.textContent = '.first { color: red }';
        outer.appendChild(style);
        const template = document.createElement('template');
        const marker = document.createElement('span');
        template.content.appendChild(marker);
        outer.appendChild(template);
        target.appendChild(outer);
        const first = style.sheet.cssRules[0].selectorText;
        style.textContent = '.second { color: blue }';
        return [missing, template.isConnected, marker.isConnected, marker.parentNode === template.content,
                first, style.sheet.cssRules[0].selectorText];
    })()"#).unwrap();
    assert_eq!(result, json!([true,true,false,true,".first",".second"]));
}

#[test]
fn nested_detached_appends_follow_connection_across_moves_and_reject_cycles() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const table = document.createElement('table');
        const body = table.appendChild(document.createElement('tbody'));
        const list = body.childNodes;
        const add = () => {
            const row = document.createElement('tr');
            const cell = row.appendChild(document.createElement('td'));
            cell.textContent = 'cell';
            return body.appendChild(row) === row && row.parentNode === body &&
                row.isConnected === body.isConnected && cell.isConnected === row.isConnected;
        };
        const detached = add() && !list[0].isConnected;
        let cycle;
        try { body.appendChild(table); } catch (error) { cycle = error.name; }
        document.querySelector('main').appendChild(table);
        const connected = add() && list[0].isConnected && list[1].isConnected;
        table.remove();
        const moved = add() && !list[0].isConnected && !list[2].isConnected;
        document.body.appendChild(table);
        return [detached, cycle, connected, moved, list.length, body.isConnected,
            table.firstChild === body, Array.from(list).every(row => row.firstChild.isConnected)];
    })()"#).unwrap();
    assert_eq!(result, json!([true,"HierarchyRequestError",true,true,3,true,true,true]));
}

#[test]
fn fresh_append_ancestry_survives_interleaved_reads_and_later_moves() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const target = document.querySelector('main');
        const detached = document.createElement('div');
        const list = [];
        for (let i = 0; i < 32; ++i) {
            const parent = i % 2 ? target : detached;
            const child = parent.appendChild(document.createElement('span'));
            if (child.parentNode !== parent || child.isConnected !== !!(i % 2)
                || parent.isConnected !== child.isConnected) return 'initial';
            list.push(child);
        }
        const check = () => list.every((child, i) =>
            child.parentNode === (i % 2 ? target : detached) &&
            child.isConnected === child.parentNode.isConnected);
        const before = check();
        target.appendChild(detached);
        const attached = check() && list.every(child => child.isConnected);
        detached.remove();
        const after = check() && !list[0].isConnected;
        const last = list[list.length - 1];
        detached.appendChild(last);
        const moved = last.parentNode === detached && !last.isConnected;
        target.appendChild(detached);
        return [before, attached, after, moved, last.isConnected, last.parentNode === detached];
    })()"#).unwrap();
    assert_eq!(result, json!([true,true,true,true,true,true]));
}
