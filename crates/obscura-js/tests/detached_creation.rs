use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn builtin_creation_keeps_names_interfaces_and_wrappers() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        let conversions = 0;
        const names = ['span', 'h1', 'h4', 'td', 'th', 'tr', 'div'];
        const elements = names.map(name => document.createElement(name));
        const heading = document.createElement({toString() { conversions++; return 'H2'; }});
        const correct = elements.every((el, i) =>
            el.localName === names[i] && el.tagName === names[i].toUpperCase() &&
            el.namespaceURI === 'http://www.w3.org/1999/xhtml' &&
            el.parentNode === null && !el.isConnected &&
            el.childNodes === el.childNodes && el.ownerDocument === document);
        const body = document.body;
        elements.forEach(el => body.appendChild(el));
        const attached = elements.every(el =>
            el.isConnected && el.parentNode === body && body.querySelector(el.localName) === el);
        let illegal = false;
        try { new HTMLTableCellElement(); } catch (e) { illegal = e instanceof TypeError; }
        return [conversions, correct, attached, illegal,
            elements[3] instanceof HTMLTableCellElement, elements[4] instanceof HTMLTableCellElement,
            elements[5] instanceof HTMLTableRowElement, heading instanceof HTMLHeadingElement,
            heading.localName, document.createElement('template').content.nodeType];
    })()"#).unwrap();
    assert_eq!(result, json!([1,true,true,true,true,true,true,true,"h2",11]));
}

#[test]
fn detached_attributes_keep_mirrors_and_dom_strings() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const el = document.createElement('div');
        el.setAttribute('data-key', 'first');
        const first = el.getAttribute('data-key');
        el.setAttribute('DATA-KEY', 'next');
        el.setAttribute('title', 'a\u0000b');
        el.setAttribute('data-x', 'é😀');
        const raw = document.createElement('span');
        raw.setAttribute('data-raw', '\ud800');
        const lone = raw.getAttribute('data-raw') === '\ud800';
        raw.setAttribute('data-raw', 'ok');
        document.body.appendChild(el);
        return [first, el.getAttribute('data-key'), el.getAttribute('title') === 'a\u0000b',
            el.getAttribute('data-x'), lone, raw.getAttribute('data-raw'), el.attributes.length];
    })()"#).unwrap();
    assert_eq!(result, json!(["first","next",true,"é😀",true,"ok",3]));
}

#[test]
fn replacing_initialized_text_preserves_live_lists_and_records() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const el = document.createElement('p');
        const list = el.childNodes;
        el.textContent = 'first';
        const old = list[0];
        const observer = new MutationObserver(() => {});
        observer.observe(el, {childList:true, attributes:true, attributeOldValue:true});
        el.textContent = {toString() { return 'second'; }};
        el.setAttribute('title', 'one');
        el.setAttribute('title', 'two');
        const records = observer.takeRecords();
        observer.disconnect();
        return [list === el.childNodes, list.length, list[0].data, old.parentNode,
            records.length, records[0].removedNodes[0] === old,
            records[0].addedNodes[0] === el.firstChild, records[2].oldValue];
    })()"#).unwrap();
    assert_eq!(result, json!([true,1,"second",null,3,true,true,"one"]));
}
