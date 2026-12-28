#![cfg(feature = "paint")]

use obscura_dom::parse_html;
use obscura_render::paint_dom;

#[test]
fn box_shadow_separable_blur_handles_outset_inset_negative_spread_and_overflow_clip() {
    let tree = parse_html(
        r#"<html style="margin:0"><body style="margin:0;background:white">
            <div style="position:absolute;left:20px;top:20px;width:40px;height:40px;
                        box-shadow:0 12px 10px -25px black"></div>
            <div style="position:absolute;left:90px;top:20px;width:40px;height:40px;
                        border-radius:10px;box-shadow:0 10px 12px -4px rgb(0,0,0)"></div>
            <div style="position:absolute;left:160px;top:20px;width:40px;height:40px;
                        overflow:hidden">
                <div style="position:absolute;left:8px;top:8px;width:24px;height:24px;
                            box-shadow:0 0 12px 2px black"></div>
            </div>
            <div style="position:absolute;left:220px;top:20px;width:40px;height:40px;
                        border-radius:10px;box-shadow:inset 8px 0 8px black"></div>
        </body></html>"#,
    );
    let scene = paint_dom(&tree, (280.0, 100.0), None).expect("shadow scene");

    // Collapsed negative spread (-25px on 40px box) paints nothing.
    let collapsed = scene.pixel(40, 64).expect("collapsed shadow");
    assert_eq!((collapsed.red(), collapsed.green(), collapsed.blue()), (255, 255, 255));

    // Rounded outset shadow blurs below the box while keeping the interior white.
    let interior = scene.pixel(110, 40).expect("interior");
    assert_eq!((interior.red(), interior.green(), interior.blue()), (255, 255, 255));
    let below = scene.pixel(110, 65).expect("below shadow");
    assert!(below.red() < 230, "blurred shadow should darken below box: {below:?}");

    // Ancestor overflow:hidden clips the blurred shadow strictly at left=160..200.
    let clipped_outside = scene.pixel(158, 40).expect("clipped outside");
    assert_eq!(
        (clipped_outside.red(), clipped_outside.green(), clipped_outside.blue()),
        (255, 255, 255)
    );
    let clipped_inside = scene.pixel(166, 40).expect("clipped inside");
    assert!(clipped_inside.red() < 245, "shadow should stay visible inside clip: {clipped_inside:?}");

    // Inset shadow darkens the inner left edge while staying strictly inside the box.
    let inset_left = scene.pixel(224, 40).expect("inset left");
    assert!(inset_left.red() < 200, "inset shadow should darken inner left edge: {inset_left:?}");
    let inset_outside = scene.pixel(218, 40).expect("inset outside");
    assert_eq!((inset_outside.red(), inset_outside.green(), inset_outside.blue()), (255, 255, 255));
}
