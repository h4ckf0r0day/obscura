#![cfg(feature = "paint")]

use obscura_dom::tree_sink::parse_html;
use obscura_render::paint_dom;

#[test]
fn paint_dom_direct_rounded_rect_border_and_opacity_fast_paths_are_deterministic() {
    let html = r#"<!doctype html>
<html>
<head>
<style>
  html, body {
    margin: 0;
    padding: 0;
    background: #102030;
    font-family: sans-serif;
  }
  .card {
    position: absolute;
    left: 24px;
    top: 24px;
    width: 180px;
    height: 96px;
    background: #336699;
    border: 4px solid #ffcc00;
    border-radius: 12px;
    color: #ffffff;
    padding: 12px;
    box-sizing: border-box;
  }
  .translucent {
    position: absolute;
    left: 240px;
    top: 24px;
    width: 80px;
    height: 80px;
    background: #ffffff;
    opacity: 0.5;
  }
  .offscreen {
    position: absolute;
    left: 24px;
    top: 1600px;
    width: 120px;
    height: 80px;
    background: #ff0000;
    opacity: 0.5;
  }
  [data-theme="active"] .badge {
    color: #00ff88;
  }
</style>
</head>
<body data-theme="active">
  <div class="card"><span class="badge">Hello raster</span></div>
  <div class="translucent"></div>
  <div class="offscreen">Offscreen text</div>
</body>
</html>"#;

    let tree = parse_html(html);
    // Two consecutive stateless paint_dom passes exercise TLS StylesheetCache,
    // TextShapeCache, PaintBufferCache, and swash glyph caching; pixels must
    // match bit-for-bit across cold and warm passes.
    let first = paint_dom(&tree, (360.0, 200.0), None).expect("first pixmap");
    let second = paint_dom(&tree, (360.0, 200.0), None).expect("second pixmap");
    assert_eq!(first.data(), second.data());

    let px = |x: u32, y: u32| {
        let p = first.pixel(x, y).unwrap();
        (p.red(), p.green(), p.blue(), p.alpha())
    };

    // Opaque root background color (#102030).
    assert_eq!(px(4, 4), (0x10, 0x20, 0x30, 255));
    // Uniform rounded border (#ffcc00) at top edge midpoint of .card (x=114, y=25).
    assert_eq!(px(114, 25), (0xff, 0xcc, 0x00, 255));
    // Card interior fill (#336699) near bottom-right away from text.
    assert_eq!(px(180, 100), (0x33, 0x66, 0x99, 255));
    // 50% white over #102030 -> blended mid-blue-grey around (136, 144, 152).
    let (r, g, b, a) = px(280, 64);
    assert_eq!(a, 255);
    assert!((128..=145).contains(&r), "unexpected blended r={r}");
    assert!((136..=153).contains(&g), "unexpected blended g={g}");
    assert!((144..=161).contains(&b), "unexpected blended b={b}");
}
