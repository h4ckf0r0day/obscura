#![cfg(feature = "paint")]

use obscura_dom::parse_html;
use obscura_render::{
    paint_dom, paint_dom_scrolled_at_animation_time_with_surface_color, pixmap_into_png,
    pixmap_into_rgba, AnimationSampleTime,
};

#[test]
fn pixmap_into_rgba_matches_encode_png_on_opaque_surface() {
    let tree = parse_html(
        "<!doctype html><html><body style='margin:0;background:#165dff'>\
         <div style='width:64px;height:32px;background:#00b42a;border:2px solid #ff7d00'></div>\
         </body></html>",
    );
    let pixmap = paint_dom(&tree, (96.0, 64.0), None).expect("opaque paint");
    let reference = image::load_from_memory_with_format(
        &pixmap.encode_png().expect("reference png"),
        image::ImageFormat::Png,
    )
    .expect("decode reference")
    .into_rgba8();

    let encoded = pixmap_into_png(pixmap.clone()).expect("encode screenshot");
    let decoded = image::load_from_memory_with_format(&encoded, image::ImageFormat::Png)
        .expect("decode screenshot");
    assert_eq!(decoded.as_rgba8(), Some(&reference));

    let (width, height, pixels) = pixmap_into_rgba(pixmap);
    assert_eq!((width, height), reference.dimensions());
    assert_eq!(pixels, reference.into_raw());
}

#[test]
fn pixmap_into_rgba_matches_encode_png_on_transparent_surface() {
    let tree = parse_html(
        "<!doctype html><html><body style='margin:0;background:transparent'>\
         <div style='width:48px;height:24px;background:rgba(255,128,64,0.5)'></div>\
         <div style='width:48px;height:24px;background:rgba(22,93,255,0.25)'></div>\
         </body></html>",
    );
    let pixmap = paint_dom_scrolled_at_animation_time_with_surface_color(
        &tree,
        (96.0, 64.0),
        None,
        (0.0, 0.0),
        AnimationSampleTime::default(),
        [0, 0, 0, 0],
    )
    .expect("transparent paint");
    let reference = image::load_from_memory_with_format(
        &pixmap.encode_png().expect("reference png"),
        image::ImageFormat::Png,
    )
    .expect("decode reference")
    .into_rgba8();

    let encoded = pixmap_into_png(pixmap.clone()).expect("encode screenshot");
    let decoded = image::load_from_memory_with_format(&encoded, image::ImageFormat::Png)
        .expect("decode screenshot");
    assert_eq!(decoded.as_rgba8(), Some(&reference));

    let (width, height, pixels) = pixmap_into_rgba(pixmap);
    assert_eq!((width, height), reference.dimensions());
    assert_eq!(pixels, reference.into_raw());
    // Confirm the surface genuinely exercised non-opaque alpha demultiplication.
    assert!(pixels.chunks_exact(4).any(|px| px[3] == 0));
    assert!(pixels.chunks_exact(4).any(|px| px[3] > 0 && px[3] < 255));
}
