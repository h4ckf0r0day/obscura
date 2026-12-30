#![cfg(feature = "paint")]

use obscura_dom::parse_html;
use obscura_render::paint_dom;

#[test]
fn paint_dom_handles_zero_area_svg_viewbox_and_degenerate_dashed_borders() {
    let html = r##"<!doctype html><html><head><style>
        body { margin: 0; background: #ffffff; }
        .zero-dash { width: 0; height: 0; border: 1px dashed #333333; }
        .zero-dot { width: 0; height: 20px; border-top: 1px dotted #333333; }
        .valid-dash { width: 40px; height: 20px; border: 2px dashed #111111; }
    </style></head><body>
        <svg width="24" height="24" viewBox="0 0 0 0"><rect width="24" height="24" fill="#ff0000"/></svg>
        <svg width="24" height="24" viewBox="0 0  "><rect width="24" height="24" fill="#00ff00"/></svg>
        <svg width="24" height="24" viewBox="0 0 24 24"><rect width="24" height="24" fill="#0000ff"/></svg>
        <div class="zero-dash"></div>
        <div class="zero-dot"></div>
        <div class="valid-dash"></div>
    </body></html>"##;

    let tree = parse_html(html);
    let pixmap = paint_dom(&tree, (200.0, 200.0), None).expect("painted pixmap");
    assert_eq!(pixmap.width(), 200);
    assert_eq!(pixmap.height(), 200);

    // Valid blue SVG rect renders while zero/empty viewBox red/green SVGs are disabled.
    let has_blue = pixmap
        .pixels()
        .iter()
        .any(|px| px.blue() > 200 && px.red() < 20 && px.green() < 20);
    let has_red = pixmap
        .pixels()
        .iter()
        .any(|px| px.red() > 200 && px.green() < 20 && px.blue() < 20);
    let has_green = pixmap
        .pixels()
        .iter()
        .any(|px| px.green() > 200 && px.red() < 20 && px.blue() < 20);
    assert!(has_blue, "valid positive viewBox SVG must paint blue pixels");
    assert!(!has_red, "viewBox='0 0 0 0' SVG must disable rendering");
    assert!(!has_green, "empty/incomplete viewBox SVG must disable rendering");
}
