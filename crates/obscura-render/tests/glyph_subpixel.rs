#![cfg(feature = "paint")]

use obscura_dom::parse_html;
use obscura_render::paint_dom;

/// A glyph must keep all of its ink at every sub-pixel position (#2075).
#[test]
fn repeated_thin_glyphs_keep_the_same_ink_at_every_subpixel_offset() {
    let tree = parse_html(
        "<style>body{margin:8px;background:#fff}</style>\
         <div style='font:16px sans-serif;letter-spacing:6.13px'>IIIIIIIIIIIIIIII</div>",
    );
    let image = paint_dom(&tree, (400.0, 40.0), None).unwrap();
    let mut glyphs = Vec::new();
    let mut ink = 0.0;
    for x in 0..400 {
        let column: f32 = (0..40)
            .map(|y| f32::from(255 - image.pixel(x, y).unwrap().red()) / 255.0)
            .sum();
        if column > 0.05 {
            ink += column;
        } else if ink > 0.0 {
            glyphs.push(ink);
            ink = 0.0;
        }
    }
    assert_eq!(glyphs.len(), 16, "{glyphs:?}");
    let min = glyphs.iter().copied().fold(f32::MAX, f32::min);
    let max = glyphs.iter().copied().fold(0.0, f32::max);
    assert!(max - min < 0.5, "ink varies with position: {glyphs:?}");
}
