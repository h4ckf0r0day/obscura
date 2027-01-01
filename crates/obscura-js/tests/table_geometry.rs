#![cfg(feature = "render")]

use obscura_js::runtime::ObscuraJsRuntime;

fn table(style: &str) -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    let rows = (0..312).map(|i| format!("<tr><td>row {i}</td></tr>")).collect::<String>();
    rt.set_dom(obscura_dom::parse_html(&format!(
        "<!doctype html><style>{style}</style><table><tbody>{rows}</tbody></table>"
    )));
    rt.set_viewport(720.0, 240.0);
    rt.run_page_init();
    rt
}

const BOXES: &str = r#"(() => {
    const rows = document.querySelectorAll("tr");
    const boxes = [];
    for (const index of [0, 2, 53, 133, rows.length - 1]) {
        for (const el of [rows[index], rows[index].firstChild]) {
            const r = el.getBoundingClientRect();
            const fragments = el.getClientRects();
            boxes.push([r.left, r.top, r.width, r.height, el.offsetWidth, el.offsetHeight,
                el.clientWidth, el.clientHeight, fragments.length, fragments[0].top]);
        }
    }
    return [document.documentElement.scrollHeight, document.body.scrollWidth, boxes];
})()"#;

fn compare_with_full(rt: &mut ObscuraJsRuntime) {
    let compact = rt.evaluate(BOXES).unwrap();
    assert!(rt.cold_table_document_size().is_some(), "unexpected full layout");
    rt.evaluate("document.body.getBoundingClientRect().width").unwrap();
    assert!(rt.cold_table_document_size().is_none());
    assert_eq!(rt.evaluate(BOXES).unwrap(), compact);
}

#[test]
fn table_geometry_preserves_cells_rows_and_cssom_metrics() {
    for css in ["", "table{border-spacing:4px 3px}td{padding:3px 7px}tr:nth-child(odd){background:#ddd}"] {
        compare_with_full(&mut table(css));
    }
}

#[test]
fn table_geometry_follows_edits_moves_and_resizes() {
    let mut rt = table("");
    let old = rt.evaluate(BOXES).unwrap();
    assert!(rt.cold_table_document_size().is_some());
    let new = rt.evaluate(r#"(() => {
        const parent = document.querySelector('tbody');
        const last = parent.lastChild;
        const w = last.getBoundingClientRect().width;
        last.firstChild.textContent = 'a much longer final cell';
        const wider = last.getBoundingClientRect().width > w;
        parent.insertBefore(last, parent.firstChild);
        const moved = last.getBoundingClientRect().top;
        parent.removeChild(parent.lastChild);
        return [wider, moved, document.documentElement.scrollHeight];
    })()"#).unwrap();
    assert_eq!(new[0], true);
    assert_eq!(new[1], old[2][0][1]);
    assert!(new[2].as_f64().unwrap() < old[0].as_f64().unwrap());
    rt.set_viewport(880.0, 260.0);
    assert_eq!(rt.evaluate("document.documentElement.scrollWidth").unwrap().as_f64(), Some(880.0));
    compare_with_full(&mut rt);
}

#[test]
fn table_geometry_falls_back_after_stylesheet_edit() {
    let mut rt = table("td{padding:2px}");
    let original = rt.evaluate("document.documentElement.scrollHeight").unwrap();
    assert!(rt.cold_table_document_size().is_some());
    rt.evaluate("document.querySelector('style').sheet.insertRule('td { height: 60px }', 0)").unwrap();
    let height = rt.evaluate("document.documentElement.scrollHeight").unwrap();
    assert!(height.as_f64().unwrap() > original.as_f64().unwrap());
    assert!(rt.cold_table_document_size().is_none());
}
