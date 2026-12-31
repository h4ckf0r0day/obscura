#![cfg(feature = "paint")]

use obscura_dom::parse_html;
use obscura_render::{
    paint_dom_scrolled_at_animation_time_with_surface_color_and_resources_and_iframes,
    AnimationSampleTime, CanvasSurface, IframeSurfaceSource, RenderResourceCache,
};

#[test]
fn iframe_surface_source_composites_pixels_into_iframe_content_box() {
    struct SingleIframeSurface {
        node: obscura_dom::tree::NodeId,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    }
    impl IframeSurfaceSource for SingleIframeSurface {
        fn surface(&self, node: obscura_dom::tree::NodeId) -> Option<CanvasSurface<'_>> {
            (node == self.node)
                .then(|| CanvasSurface::from_rgba8(self.width, self.height, &self.rgba))
                .flatten()
        }
    }

    let html = r#"<!doctype html><html><body style="margin:0;background:#ffffff">
        <iframe id="map-frame" style="display:block;width:100px;height:80px;border:5px solid #0000ff;padding:5px;box-sizing:border-box"></iframe>
    </body></html>"#;
    let tree = parse_html(html);
    let iframe_node = tree.get_element_by_id("map-frame").unwrap();
    let mut rgba = Vec::with_capacity(80 * 60 * 4);
    for _ in 0..(80 * 60) {
        rgba.extend_from_slice(&[0, 255, 0, 255]);
    }
    let source = SingleIframeSurface {
        node: iframe_node,
        width: 80,
        height: 60,
        rgba,
    };
    let mut resources = RenderResourceCache::default();
    let pixmap = paint_dom_scrolled_at_animation_time_with_surface_color_and_resources_and_iframes(
        &tree,
        (140.0, 120.0),
        None,
        (0.0, 0.0),
        AnimationSampleTime::default(),
        [255, 255, 255, 255],
        &mut resources,
        &source,
    )
    .expect("pixmap");

    // Border pixel at (2, 40) stays blue.
    let border = pixmap.pixel(2, 40).unwrap();
    assert!(
        border.blue() > 240 && border.green() < 20,
        "expected blue border, got {border:?}"
    );
    // Content box (10..90, 10..70) shows composited green iframe pixels.
    let inner = pixmap.pixel(50, 40).unwrap();
    assert!(
        inner.green() > 240 && inner.red() < 20 && inner.blue() < 20,
        "expected green iframe content, got {inner:?}"
    );
    // Outside pixel stays white.
    let outside = pixmap.pixel(120, 40).unwrap();
    assert_eq!(
        (outside.red(), outside.green(), outside.blue()),
        (255, 255, 255)
    );
}
