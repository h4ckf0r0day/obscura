use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

// Expected values were recorded from Chrome.
fn eval(html: &str, script: &str) -> serde_json::Value {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(html));
    rt.run_page_init();
    rt.evaluate(&format!(
        "(() => {{ const $ = id => document.getElementById(id); const seen = []; \
         const log = el => ['click', 'input', 'change'].forEach(t => \
         el.addEventListener(t, e => seen.push([t, el.checked, e.isTrusted]))); {script} }})()"
    ))
    .unwrap()
}

#[test]
fn dispatched_mouse_and_pointer_clicks_toggle_a_checkbox() {
    for ctor in ["MouseEvent", "PointerEvent"] {
        let result = eval(
            "<body><input id=c type=checkbox></body>",
            &format!("log($('c')); const ok = $('c').dispatchEvent(new {ctor}('click', {{bubbles: true, cancelable: true}})); return [ok, $('c').checked, seen];"),
        );
        assert_eq!(
            result,
            json!([true, true, [["click", true, false], ["input", true, true], ["change", true, true]]]),
            "{ctor}"
        );
    }
}

#[test]
fn cancelled_dispatched_click_restores_the_previous_state() {
    let checkbox = eval(
        "<body><input id=c type=checkbox></body>",
        "const c = $('c'); c.indeterminate = true; log(c); c.addEventListener('click', e => e.preventDefault()); \
         const ok = c.dispatchEvent(new MouseEvent('click', {bubbles: true, cancelable: true})); return [ok, c.checked, c.indeterminate, seen];",
    );
    assert_eq!(checkbox, json!([false, false, true, [["click", true, false]]]));
    let radio = eval(
        "<body><input id=a type=radio name=g checked><input id=b type=radio name=g></body>",
        "$('b').onclick = e => e.preventDefault(); $('b').dispatchEvent(new MouseEvent('click', {cancelable: true})); return [$('a').checked, $('b').checked];",
    );
    assert_eq!(radio, json!([true, false]));
}

#[test]
fn dispatched_click_selects_a_radio_and_fires_change_once() {
    let result = eval(
        "<body><input id=a type=radio name=g checked><input id=b type=radio name=g></body>",
        "$('a').onchange = () => seen.push('a'); $('b').onchange = () => seen.push('b'); \
         for (let i = 0; i < 2; i++) $('b').dispatchEvent(new MouseEvent('click')); return [$('a').checked, $('b').checked, seen];",
    );
    assert_eq!(result, json!([false, true, ["b"]]));
}

#[test]
fn only_primary_button_mouse_clicks_activate() {
    let result = eval(
        "<body><input id=c type=checkbox><input id=d type=checkbox disabled></body>",
        "const c = $('c'), out = []; c.dispatchEvent(new Event('click', {bubbles: true})); out.push(c.checked); \
         c.dispatchEvent(new MouseEvent('click', {button: 2})); out.push(c.checked); \
         $('d').dispatchEvent(new MouseEvent('click')); out.push($('d').checked); $('d').click(); out.push($('d').checked); return out;",
    );
    assert_eq!(result, json!([false, false, true, true]));
}

#[test]
fn detached_checkbox_toggles_without_input_or_change() {
    let result = eval(
        "<body></body>",
        "const c = document.createElement('input'); c.type = 'checkbox'; c.onchange = () => seen.push('change'); \
         c.dispatchEvent(new MouseEvent('click')); return [c.checked, seen];",
    );
    assert_eq!(result, json!([true, []]));
}
