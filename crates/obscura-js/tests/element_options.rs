use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

#[test]
fn options_belongs_to_selects_and_datalists_only() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        "<body><select id=s><option>a<option selected>b</select>\
         <datalist id=d><option>x<option>y<option>z</datalist><div id=v></div></body>",
    ));
    rt.run_page_init();
    let result = rt.evaluate(r#"(() => {
        'use strict';
        const div = document.getElementById('v');
        const select = document.getElementById('s');
        const list = document.getElementById('d');
        const config = {a: 1};
        const before = ['options' in div, 'selectedIndex' in div];
        div.options = config;
        div.selectedIndex = 7;
        let selectThrows = false;
        try { select.options = config; } catch (e) { selectThrows = e instanceof TypeError; }
        const index = select.selectedIndex;
        select.selectedIndex = 0;
        return {
            before,
            own: [div.options === config, div.selectedIndex],
            select: [select.options.length, index, select.options[0].selected, selectThrows],
            datalist: [list.options.length, 'selectedIndex' in list],
        };
    })()"#).unwrap();
    assert_eq!(result, json!({
        "before": [false, false],
        "own": [true, 7],
        "select": [2, 1, true, true],
        "datalist": [3, false],
    }));
}
