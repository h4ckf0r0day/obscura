use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn builtin_wrappers_keep_the_public_interface_and_live_child_list() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const cases = [['span', HTMLSpanElement], ['div', HTMLDivElement],
            ['h1', HTMLHeadingElement], ['h6', HTMLHeadingElement],
            ['th', HTMLTableCellElement], ['td', HTMLTableCellElement]];
        const childNodes = Object.getOwnPropertyDescriptor(Node.prototype, 'childNodes').get;
        const first = document.createElement('div'), second = document.createElement('div');
        return cases.every(([name, Interface]) => {
            const el = document.createElement(name.toUpperCase());
            const list = childNodes.call(el);
            if (list.length !== 0 || list !== el.childNodes) return false;
            first.appendChild(el);
            el.textContent = 'hello';
            const text = list[0];
            second.appendChild(el);
            if (list !== el.childNodes || list.length !== 1 || text !== el.firstChild) return false;
            el.replaceChildren();
            let illegal = false;
            try { new Interface(); } catch (e) { illegal = e instanceof TypeError; }
            return illegal && el.constructor === Interface && el instanceof Node &&
                Object.getPrototypeOf(el) === Interface.prototype &&
                el.localName === name && el.tagName === name.toUpperCase() &&
                el.parentNode === second && list === childNodes.call(el) && list.length === 0;
        });
    })()"#).unwrap();
    assert_eq!(result, json!(true));
}

#[test]
fn builtin_creation_during_upgrade_and_in_foreign_documents_keeps_identity() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const pending = document.createElement('x-wrapper');
        document.body.appendChild(pending);
        let child;
        class Wrapper extends HTMLElement {
            constructor() {
                super();
                child = document.createElement('span');
                this.appendChild(child);
            }
        }
        customElements.define('x-wrapper', Wrapper);
        const other = document.implementation.createHTMLDocument('');
        const el = other.createElement('button');
        const list = el.childNodes;
        el.textContent = 'one';
        const owner = el.ownerDocument === other;
        document.body.appendChild(el);
        return [pending instanceof Wrapper, pending.firstChild === child,
            child instanceof HTMLSpanElement, el instanceof HTMLButtonElement,
            owner, el.ownerDocument === document, list === el.childNodes, list[0].data];
    })()"#).unwrap();
    assert_eq!(result, json!([true,true,true,true,true,true,true,"one"]));
}
