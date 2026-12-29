use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn html_creation_keeps_distinct_names_owners_and_state_for_shared_interfaces() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const other = document.implementation.createHTMLDocument('');
        let conversions = 0;
        const name = {toString() { conversions++; return 'Th'; }};
        const header = other.createElement(name);
        const cell = document.createElement('TD');
        const another = document.createElement('th');
        header.setAttribute('data-name', 'header');
        const row = other.createElement('tr');
        row.appendChild(header);
        const before = row.ownerDocument === other && header.ownerDocument === other;
        document.body.appendChild(row);
        return [conversions, header.tagName, header.localName, cell.tagName,
            header instanceof HTMLTableCellElement, cell.constructor === header.constructor,
            before, header.ownerDocument === document, row.firstChild === header,
            another.getAttribute('data-name'), another !== header];
    })()"#).unwrap();
    assert_eq!(result, json!([1,"TH","th","TD",true,true,true,true,true,null,true]));
}

#[test]
fn html_creation_handles_nested_custom_construction_and_special_elements() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        class Panel extends HTMLElement {
            constructor() {
                super();
                this.titleNode = document.createElement('H2');
                this.captionNode = document.createElement('h3');
            }
        }
        customElements.define('creation-panel', Panel);
        const panel = document.createElement('creation-panel');
        const a = document.createElement('template'), b = document.createElement('template');
        a.content.appendChild(panel.titleNode);
        const select = document.createElement('select');
        select.appendChild(document.createElement('option'));
        return [panel instanceof Panel, panel.titleNode instanceof HTMLHeadingElement,
            panel.titleNode.tagName, panel.captionNode.tagName,
            a.content.firstChild === panel.titleNode, b.content.firstChild === null,
            select[0] === select.firstChild, document.createElement('select').length];
    })()"#).unwrap();
    assert_eq!(result, json!([true,true,"H2","H3",true,true,true,0]));
}

#[test]
fn html_creation_does_not_read_inherited_entries_on_an_empty_upgrade_stack() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        let reads = 0;
        Object.defineProperty(Array.prototype, '-1', {
            configurable: true, get() { reads++; return undefined; }
        });
        let element;
        try { element = document.createElement('div'); }
        finally { delete Array.prototype['-1']; }
        return [reads, element instanceof HTMLDivElement];
    })()"#).unwrap();
    assert_eq!(result, json!([0,true]));
}
