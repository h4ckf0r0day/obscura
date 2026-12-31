use obscura_dom::tree_sink::parse_html;
use obscura_render::layout_dom;

#[test]
fn rc_inherited_fields_and_shadowless_traversal_preserve_styles_and_order() {
    let html = r#"<!doctype html>
    <style>
        body { margin: 0; font-family: "Georgia", serif; font-variation-settings: "wght" 650; }
        .outer { container-type: inline-size; container-name: card; width: 320px; }
        .inherit-name { container-name: inherit; }
        .reset-var { font-variation-settings: normal; }
        .row { display: flex; }
        .item { width: 40px; height: 20px; }
        table { width: 200px; border-collapse: collapse; }
        td.fixed { width: 50px; }
    </style>
    <div class="outer">
        <div id="child" class="inherit-name">
            <span id="leaf">hello</span>
        </div>
        <div id="reset" class="reset-var">
            <span id="reset-leaf">world</span>
        </div>
    </div>
    <div class="row">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
        <div id="c" class="item"></div>
    </div>
    <table><tr><td id="td1" class="fixed">A</td><td id="td2">B</td></tr></table>"#;

    let tree = parse_html(html);
    let layout = layout_dom(&tree, (400.0, 300.0));

    let child_id = tree.get_element_by_id("child").unwrap();
    let leaf_id = tree.get_element_by_id("leaf").unwrap();
    let reset_leaf_id = tree.get_element_by_id("reset-leaf").unwrap();

    assert_eq!(
        layout.styles[&leaf_id].font_family.as_deref(),
        Some("\"georgia\", serif")
    );
    assert_eq!(
        layout.styles[&leaf_id]
            .font_variation_settings
            .as_deref()
            .map(|s| s.len()),
        Some(1)
    );
    assert_eq!(
        layout.styles[&reset_leaf_id].font_variation_settings,
        Some(Vec::new())
    );
    assert_eq!(layout.styles[&child_id].container_names, vec!["card"]);

    // Verify shadowless child traversal preserves exact document sibling order.
    let ra = layout.rects[&tree.get_element_by_id("a").unwrap()];
    let rb = layout.rects[&tree.get_element_by_id("b").unwrap()];
    let rc = layout.rects[&tree.get_element_by_id("c").unwrap()];
    assert!(ra.x < rb.x && rb.x < rc.x, "expected a < b < c: {ra:?} {rb:?} {rc:?}");

    // Verify trailing auto table cell expands cleanly.
    let td1 = layout.rects[&tree.get_element_by_id("td1").unwrap()];
    let td2 = layout.rects[&tree.get_element_by_id("td2").unwrap()];
    assert!(td2.width > td1.width, "expected trailing auto cell to grow: td1={td1:?} td2={td2:?}");
}
