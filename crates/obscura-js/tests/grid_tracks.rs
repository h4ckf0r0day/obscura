#![cfg(feature = "render")]

use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

#[test]
fn grid_tracks_expose_live_used_lengths_without_gutters() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        r#"<!doctype html><style>
            #grid { display:grid; width:180px; height:70px; column-gap:5px;
                    grid-template-columns:20px 1fr 2fr; grid-template-rows:10px 1fr }
        </style><div id="grid"><div></div><div></div><div></div></div>"#,
    ));
    rt.run_page_init();
    let actual = rt.evaluate(r#"(() => {
        const grid = document.querySelector('#grid');
        const style = getComputedStyle(grid);
        const axes = () => [style.gridTemplateColumns, style.getPropertyValue('grid-template-rows')];
        const before = axes();
        grid.style.width = '270px';
        return [before, axes()];
    })()"#).unwrap();
    assert_eq!(
        actual,
        json!([
            ["20px 50px 100px", "10px 60px"],
            ["20px 80px 160px", "10px 60px"]
        ])
    );
}

#[test]
fn grid_tracks_include_implicit_rows_and_preserve_named_lines() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        r#"<!doctype html><div id="grid" style="display:grid;width:180px;height:60px;
               column-gap:5px;grid-template-columns:repeat(2,1fr)">
               <div></div><div></div><div></div><div></div><div></div></div>
           <div id="named" style="display:grid;grid-template-columns:[a] 20px [b] 25px [c];
               grid-template-rows:1fr;height:70px"><div></div></div>
           <table><tr><td>x</td></tr></table>"#,
    ));
    rt.run_page_init();
    let actual = rt
        .evaluate(
            r#"(() => {
        const axes = selector => {
            const style = getComputedStyle(document.querySelector(selector));
            return [style.gridTemplateColumns, style.gridTemplateRows];
        };
        return [axes('#grid'), axes('#named'), axes('table')];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        actual,
        json!([
            ["87.5px 87.5px", "20px 20px 20px"],
            ["[a] 20px [b] 25px [c]", "70px"],
            ["none", "none"]
        ])
    );
}
