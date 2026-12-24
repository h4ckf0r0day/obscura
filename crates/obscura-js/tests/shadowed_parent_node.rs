use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

// Fragment emulations such as vue-fragment redefine `parentNode` on the nodes
// they manage. The tree, not that property, decides what a child is.
#[test]
fn dom_mutations_ignore_a_redefined_parent_node() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<body></body>"));
    rt.run_page_init();
    let result = rt.evaluate(r#"(() => {
        const make = () => {
            const parent = document.createElement('div');
            parent.innerHTML = '<i></i><b></b><u></u>';
            return [parent, parent.children[1]];
        };
        const fake = (node, value) =>
            Object.defineProperty(node, 'parentNode', {get: () => value, configurable: true});
        const run = action => { try { return action(); } catch (e) { return e.name; } };
        const el = tag => document.createElement(tag);
        const out = {};
        for (const [name, value] of [['null', null], ['other', el('section')]]) {
            out[name] = [
                run(() => { const [p, c] = make(); fake(c, value); p.insertBefore(el('a'), c); return p.innerHTML; }),
                run(() => { const [p, c] = make(); fake(c, value); p.removeChild(c); return p.innerHTML; }),
                run(() => { const [p, c] = make(); fake(c, value); p.replaceChild(el('a'), c); return p.innerHTML; }),
                run(() => { const [p, c] = make(); fake(c, value); p.appendChild(c); return p.innerHTML; }),
            ];
        }
        const [parent] = make();
        const stranger = el('a');
        fake(stranger, parent);
        out.stranger = [run(() => parent.removeChild(stranger)), run(() => parent.insertBefore(el('p'), stranger)),
            run(() => parent.replaceChild(el('p'), stranger)), parent.innerHTML];
        return out;
    })()"#).unwrap();
    let mutated = json!([
        "<i></i><a></a><b></b><u></u>",
        "<i></i><u></u>",
        "<i></i><a></a><u></u>",
        "<i></i><u></u><b></b>",
    ]);
    assert_eq!(result, json!({
        "null": mutated,
        "other": mutated,
        "stranger": ["NotFoundError", "NotFoundError", "NotFoundError", "<i></i><b></b><u></u>"],
    }));
}
