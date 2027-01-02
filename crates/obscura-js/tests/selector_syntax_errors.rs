use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn page(html: &str) -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(html));
    rt.run_page_init();
    rt
}

#[test]
fn invalid_selectors_throw_a_syntax_error() {
    let mut rt = page("<!doctype html><body><p class='a'>one</p><input required></body>");
    let actual = rt.evaluate(r#"(() => {
        const roots = [document, document.body, document.createDocumentFragment(),
            document.implementation.createHTMLDocument(''), document.body.cloneNode(true)];
        const outcome = fn => { try { fn(); return 'none'; } catch (e) {
            return e instanceof DOMException && e.code === 12 ? e.name : String(e); } };
        const selectors = ['###', 'p[', '> p', 'p,,a', '', 'p:first', 'p:not(:first)', ':contains(one)',
            '::-moz-selection', 'svg|rect'];
        return selectors.map(s => [...new Set([
            ...roots.flatMap(root => [outcome(() => root.querySelector(s)), outcome(() => root.querySelectorAll(s))]),
            outcome(() => document.body.matches(s)), outcome(() => document.body.closest(s))])]);
    })()"#).unwrap();
    assert_eq!(actual, json!(vec![vec!["SyntaxError"]; 10]));
    assert_eq!(
        rt.evaluate("(() => { try { document.querySelectorAll('p:first'); } catch (e) { return e.message; } })()").unwrap(),
        json!("Failed to execute 'querySelectorAll' on 'Document': 'p:first' is not a valid selector.")
    );
}

#[test]
fn valid_selectors_never_throw() {
    let mut rt = page("<!doctype html><body><p class='a'>one</p><p>two</p><input required></body>");
    // Chromium accepts all of these. The second list is not implemented yet and matches nothing.
    let actual = rt.evaluate(r#"[
        ['p', 'p.a', 'p:not(.a)', 'body:has(p)', ':is(p, input)', 'P', '#none', 'p:nth-child(2)', 'INPUT:ENABLED', 'p:HOVER'],
        ['input:required', 'p:lang(en)', 'p:dir(ltr)', 'p::before', 'p:before', '::-webkit-scrollbar',
            'p:nth-child(2 of .a)', 'input:INVALID', ':popover-open', ':modal']
    ].map(list => list.map(s => {
        document.querySelector(s); document.body.matches(s); document.body.closest(s);
        return document.querySelectorAll(s).length;
    }))"#).unwrap();
    assert_eq!(actual, json!([[2, 1, 1, 1, 3, 2, 0, 1, 1, 0], [0, 0, 0, 0, 0, 0, 0, 0, 0, 0]]));
}

#[test]
fn name_lookups_do_not_parse_their_argument_as_a_selector_error() {
    let mut rt = page("<!doctype html><body><p name='a'>one</p></body>");
    let actual = rt.evaluate(r#"[document, document.body].flatMap(root => ['svg:rect', '', '###', 'p'].map(
        name => root.getElementsByTagName(name).length)).concat(
        [document.getElementsByName('a').length, document.getElementsByName('a\nb').length,
         document.getElementsByClassName('1:2').length, document.querySelector(null), document.querySelectorAll(undefined).length])"#).unwrap();
    assert_eq!(actual, json!([0, 0, 0, 1, 0, 0, 0, 1, 1, 0, 0, null, 0]));
}
