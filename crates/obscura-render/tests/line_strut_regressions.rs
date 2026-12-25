//! The line-box strut must not add height where Chrome does not.
//!
//! Each fixture mirrors a `render-repros` page whose Chromium geometry is
//! recorded in `render-repros/checks.json`, reduced to the element positions
//! the check measures.

#![cfg(feature = "paint")]

use obscura_dom::tree_sink::parse_html;
use obscura_render::layout_dom;

fn y_of(html: &str, id: &str) -> f32 {
    let tree = parse_html(html);
    let laid = layout_dom(&tree, (1000.0, 600.0));
    laid.rects[&tree.get_element_by_id(id).unwrap()].y
}

/// A native text input is a baseline participant whose baseline sits inside
/// its box, so a line holding only an input is as tall as the input.
#[test]
fn standards_form_contributes_only_native_control_height() {
    let html = r#"<!doctype html><style>html,body{margin:0}.w{width:300px}</style>
        <div class="w"><form><input size="17"></form><div id="m" style="height:20px"></div></div>"#;
    assert_eq!(y_of(html, "m"), 21.0);
}

/// Quirks mode adds the form's legacy one-em bottom margin to the same line.
#[test]
fn quirks_form_keeps_legacy_one_em_bottom_margin() {
    let html = r#"<style>html,body{margin:0}.w{width:300px}</style>
        <div class="w"><form><input size="17"></form><div id="m" style="height:20px"></div></div>"#;
    assert_eq!(y_of(html, "m"), 37.0);
}

/// The input row above the fixed table must stay 20px tall (the input's own
/// height), so the table starts at y=180.
#[test]
fn input_row_does_not_grow_for_the_strut() {
    let html = r#"<!doctype html><style>
        body{margin:20px;font:14px Arial}
        .row{display:flex;width:800px;margin-bottom:20px}
        input{box-sizing:border-box;width:calc(100% - 20px);height:20px;margin:0;padding:0;border:2px solid #7048e8}
        </style>
        <div class="row"><div><input placeholder="Search"></div></div>
        <div class="row" id="after"></div>"#;
    assert_eq!(y_of(html, "after"), 60.0);
}

/// A table cell holding an inline-block list of inline-block chips places the
/// chips at the table's top edge (header 120px + 20px margin).
#[test]
fn table_cell_inline_block_list_starts_at_the_cell_top() {
    let html = r#"<!doctype html><style>
        html,body{margin:0}
        #header{display:flex;width:650px;height:120px}
        #matrix{border-spacing:0;margin-top:20px;width:200px}
        #cell{padding:0}
        #chips{display:inline-block;margin:0;padding:0}
        #chips li{display:inline-block;width:30px;height:20px;margin:0;padding:0}
        </style>
        <header id="header"></header>
        <table id="matrix"><tbody><tr><td id="cell"><ul id="chips"><li id="alpha"></li><li id="beta"></li><li id="gamma"></li></ul></td></tr></tbody></table>"#;
    assert_eq!(y_of(html, "alpha"), 140.0);
}

/// An inline-block whose own line holds a shorter strut first reports the
/// line's shared baseline, not that baseline plus the strut's offset, so the
/// outer line stays 20px plus the strut descent (23.5, reported as 23).
#[test]
fn nested_inline_block_reports_its_line_baseline_once() {
    let html = r#"<!doctype html><style>html,body{margin:0}</style>
        <div id="w"><div style="display:inline-block"><span style="display:inline-block;width:30px;height:20px"></span></div></div>"#;
    let tree = parse_html(html);
    let laid = layout_dom(&tree, (1000.0, 600.0));
    let rect = laid.rects[&tree.get_element_by_id("w").unwrap()];
    assert_eq!(rect.height, 23.0);
}
