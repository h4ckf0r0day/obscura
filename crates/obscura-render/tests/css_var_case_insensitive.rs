use obscura_dom::tree_sink::parse_html;
use obscura_render::layout_dom;

#[test]
fn layout_resolves_uppercase_and_mixed_case_css_var_functions() {
    let html = r#"<!doctype html>
    <style>
        body { margin: 0; }
        :root {
            --base-w: 120px;
            --derived-w: VAR(--base-w);
            --box-h: 48px;
        }
        #box {
            width: Var(--derived-w);
            height: vAr(--box-h);
        }
        #fallback {
            width: VAR(--Box-H, 72px);
            height: VAR(--missing, 20px);
        }
    </style>
    <div id="box"></div>
    <div id="fallback"></div>"#;

    let tree = parse_html(html);
    let layout = layout_dom(&tree, (400.0, 200.0));

    let box_id = tree.get_element_by_id("box").expect("box element");
    let box_rect = layout.rects[&box_id];
    assert_eq!(box_rect.width, 120.0);
    assert_eq!(box_rect.height, 48.0);

    // Custom property names remain case-sensitive (--Box-H != --box-h), so fallback applies.
    let fb_id = tree.get_element_by_id("fallback").expect("fallback element");
    let fb_rect = layout.rects[&fb_id];
    assert_eq!(fb_rect.width, 72.0);
    assert_eq!(fb_rect.height, 20.0);
}
