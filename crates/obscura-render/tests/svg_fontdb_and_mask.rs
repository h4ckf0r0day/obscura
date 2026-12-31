#![cfg(feature = "paint")]

use obscura_dom::parse_html;
use obscura_render::{paint_dom, pixmap_into_rgba};

#[test]
fn inline_svg_bold_serif_empty_image_href_and_degenerate_clip_render_cleanly() {
    let html = r##"<!doctype html>
<html>
<body style="margin:0;background:#ffffff">
  <svg xmlns="http://www.w3.org/2000/svg" width="160" height="48" viewBox="0 0 160 48">
    <image href="" width="16" height="16" />
    <image href="/nonexistent/local/file.png" width="16" height="16" />
    <text x="8" y="34" font-family='"Georgia", "Times New Roman", serif' font-weight="bold" font-size="24" fill="#111111">Headline</text>
  </svg>
  <div style="width:64px;height:24px;background:#ff0000;clip-path:polygon(0px 0px, 64px 0px, 0px 0px)"></div>
</body>
</html>"##;

    let tree = parse_html(html);
    let pixmap = paint_dom(&tree, (200.0, 96.0), None).expect("paint svg and degenerate clip");
    let (width, height, rgba) = pixmap_into_rgba(pixmap);
    assert_eq!((width, height), (200, 96));

    // Verify bold serif text rasterized dark ink inside the SVG band (y < 48).
    let mut dark_svg_pixels = 0usize;
    let mut red_clipped_pixels = 0usize;
    for y in 0..height as usize {
        for x in 0..width as usize {
            let idx = (y * width as usize + x) * 4;
            let [r, g, b, a] = [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]];
            if y < 48 && a > 0 && r < 128 && g < 128 && b < 128 {
                dark_svg_pixels += 1;
            }
            if y >= 48 && r > 200 && g < 40 && b < 40 {
                red_clipped_pixels += 1;
            }
        }
    }
    assert!(
        dark_svg_pixels > 40,
        "expected bold serif SVG text to render ink pixels, got {dark_svg_pixels}"
    );
    assert_eq!(
        red_clipped_pixels, 0,
        "zero-area degenerate clip-path must not leak unclipped red pixels"
    );
}
