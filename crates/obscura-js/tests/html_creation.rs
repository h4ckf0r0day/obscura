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

#[test]
fn constructing_a_registered_custom_element_creates_its_node() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const log = [];
        class Badge extends HTMLElement {
            static observedAttributes = ['tone'];
            constructor(options) {
                super(options);
                this.internals = this.attachInternals();
                this.attachShadow({mode: 'open'}).innerHTML = '<slot></slot>';
                this.label = options.label;
            }
            attributeChangedCallback(name, before, after) { log.push(`${name}:${before}>${after}`); }
            connectedCallback() { log.push('connected'); }
            disconnectedCallback() { log.push('disconnected'); }
        }
        customElements.define('user-badge', Badge);
        const badge = new Badge({label: 'new'}), second = new Badge({label: 'second'});
        const detached = badge.parentNode === null && !badge.isConnected
            && badge.ownerDocument === document;
        badge.setAttribute('tone', 'warm');
        badge.appendChild(document.createElement('p'));
        document.body.append(badge, second);
        const found = document.querySelector('user-badge') === badge
            && badge.nextSibling === second && badge.firstChild.parentNode === badge;
        second.remove();
        return [badge.localName, badge.tagName, badge instanceof Badge, badge.label,
            badge.shadowRoot.host === badge, detached, found, log, document.body.innerHTML];
    })()"#).unwrap();
    assert_eq!(result, json!(["user-badge","USER-BADGE",true,"new",true,true,true,
        ["tone:null>warm","connected","connected","disconnected"],
        "<user-badge tone=\"warm\"><p></p></user-badge>"]));
}

#[test]
fn constructing_a_custom_element_inside_an_upgrade_keeps_both_elements() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        class Item extends HTMLElement {}
        class List extends HTMLElement {
            constructor() { super(); this.item = new Item(); }
        }
        customElements.define('my-item', Item);
        document.body.innerHTML = '<my-list></my-list>';
        const list = document.body.firstChild;
        customElements.define('my-list', List);
        list.appendChild(list.item);
        return [list instanceof List, list.item !== list, document.body.innerHTML];
    })()"#).unwrap();
    assert_eq!(result, json!([true,true,"<my-list><my-item></my-item></my-list>"]));
}

#[test]
fn constructing_a_custom_element_allows_page_accessors_named_like_engine_fields() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        class Card extends HTMLElement {
            #lname = 0;
            get _tagName() { return 'mine'; }
            get _lname() { return this.#lname; }
            set _lname(value) { this.#lname = value; }
        }
        customElements.define('my-card', Card);
        const card = new Card();
        document.body.append(card);
        return [card instanceof Card, card.localName, document.body.innerHTML];
    })()"#).unwrap();
    assert_eq!(result, json!([true,"my-card","<my-card></my-card>"]));
}

#[test]
fn registering_a_built_in_interface_keeps_its_ordinary_elements() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const markup = '<div>a</div><img alt="b"><canvas></canvas><ul><li>c</li></ul>';
        [HTMLDivElement, HTMLImageElement, HTMLCanvasElement, HTMLLIElement]
            .forEach((Interface, i) => customElements.define(`built-in${i}`, Interface));
        document.body.innerHTML = markup;
        const parsed = [...document.body.querySelectorAll('*')].map(e => e.localName);
        const created = ['div', 'img', 'canvas', 'li'].map(n => document.createElement(n).localName);
        return [parsed, created, document.body.innerHTML === markup];
    })()"#).unwrap();
    assert_eq!(result, json!([["div","img","canvas","ul","li"],["div","img","canvas","li"],true]));
}
