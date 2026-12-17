//! Atomic inlines share the line baseline with text, and the line box keeps
//! the descent below it. Issue #933.

use obscura_dom::tree_sink::parse_html;
use obscura_render::layout_dom;

#[test]
fn images_align_on_the_baseline_and_the_line_keeps_its_descent() {
    let tree = parse_html(
        r##"<style>body{margin:0;font:20px monospace}</style>
        <div id="line"><img id="small" width="10" height="10"><img width="40" height="40"></div>"##,
    );
    let layout = layout_dom(&tree, (800.0, 600.0));
    let small = layout.rects[&tree.get_element_by_id("small").unwrap()];
    let line = layout.rects[&tree.get_element_by_id("line").unwrap()];
    // The 40px image sets the baseline at its bottom; the 10px one sits on it.
    assert_eq!(small.y, 30.0, "small image: {small:?}");
    // The strut descent below the baseline still belongs to the line box.
    assert!(line.height > 40.0, "line: {line:?}");
}

#[test]
fn a_short_atomic_inline_sits_on_the_shared_text_baseline() {
    let tree = parse_html(
        r##"<style>body{margin:0;font:20px monospace}</style>
        <div id="line">x<img id="image" width="30" height="30"></div>"##,
    );
    let layout = layout_dom(&tree, (800.0, 600.0));
    let image = layout.rects[&tree.get_element_by_id("image").unwrap()];
    let line = layout.rects[&tree.get_element_by_id("line").unwrap()];
    assert_eq!(image.y, 0.0, "image: {image:?}");
    assert!(line.height > 30.0, "line: {line:?}");
}
