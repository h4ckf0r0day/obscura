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

/// The second glyph, moved by quarter pixels to each horizontal offset.
#[test]
fn a_thin_glyph_keeps_its_ink_at_each_quarter_pixel_offset() {
    let mut inks = Vec::new();
    let mut centers = Vec::new();
    for spacing in [6.0, 6.25, 6.5, 6.75] {
        let tree = parse_html(&format!(
            "<style>body{{margin:0;background:#fff}}</style>\
             <div style='font:16px sans-serif;padding:8px;letter-spacing:{spacing}px'>II</div>"
        ));
        let image = paint_dom(&tree, (60.0, 40.0), None).unwrap();
        let (mut ink, mut weighted) = (0.0f32, 0.0f32);
        for x in 16..60u16 {
            for y in 0..40 {
                let v = f32::from(255 - image.pixel(x.into(), y).unwrap().red()) / 255.0;
                ink += v;
                weighted += v * f32::from(x);
            }
        }
        inks.push(ink);
        centers.push(weighted / ink);
    }
    println!("ink {inks:?} centers {centers:?}");
    assert!(
        centers.windows(2).all(|w| w[1] > w[0]),
        "offsets not exercised: {centers:?}"
    );
    let min = inks.iter().copied().fold(f32::MAX, f32::min);
    let max = inks.iter().copied().fold(0.0, f32::max);
    assert!(min > 16.0, "glyph lost its ink: {inks:?}");
    assert!(max - min < 0.5, "ink varies with offset: {inks:?}");
}
