#![cfg(feature = "render")]

use std::sync::Arc;
use obscura_browser::{BrowserContext, Page};

fn make_page() -> Page {
    Page::new(
        "anim-scroll".into(),
        Arc::new(BrowserContext::with_storage_and_network(
            "anim-scroll".into(),
            None,
            false,
            None,
            None,
            true,
        )),
    )
}

#[tokio::test(flavor = "current_thread")]
async fn screenshot_scroll_offset_with_animation_sample_clamps_at_capture_sample() {
    let mut page = make_page();
    page.set_viewport((200.0, 200.0));
    let html = concat!(
        "data:text/html,",
        "<!doctype html><style>",
        "html,body{margin:0;padding:0}",
        "@keyframes collapse{from{height:2000px}to{height:100px}}",
        "#box{height:2000px;animation:collapse 1000ms linear forwards}",
        "</style><div id=box></div>"
    );
    page.navigate(html).await.unwrap();

    // Establish initial layout at t=0 and scroll down inside the 2000px box.
    let sample_0 = obscura_js::AnimationSample::document(0.0);
    assert_eq!(
        page.screenshot_scroll_offset_with_animation_sample(sample_0),
        (0.0, 0.0)
    );
    page.evaluate("window.scrollTo(0, 800)");
    assert_eq!(
        page.screenshot_scroll_offset_with_animation_sample(sample_0),
        (0.0, 800.0)
    );

    // Invalid animation samples must reject cleanly without mutating live scroll
    // or advancing the prepared sample.
    assert_eq!(
        page.screenshot_scroll_offset_with_animation_sample(obscura_js::AnimationSample::document(-1.0)),
        (0.0, 0.0)
    );
    assert_eq!(
        page.screenshot_scroll_offset_with_animation_sample(obscura_js::AnimationSample::document(f32::NAN)),
        (0.0, 0.0)
    );
    assert_eq!(
        page.screenshot_scroll_offset_with_animation_sample(sample_0),
        (0.0, 800.0)
    );

    // At t=1000ms the animation has collapsed #box to 100px (< 200px viewport),
    // so clamping at the capture sample must yield (0, 0) directly and let the
    // immediately following screenshot reuse the same prepared render.
    let sample_1000 = obscura_js::AnimationSample::document(1000.0);
    assert_eq!(
        page.screenshot_scroll_offset_with_animation_sample(sample_1000),
        (0.0, 0.0)
    );
    let png = page
        .screenshot_with_animation_sample((200.0, 200.0), sample_1000)
        .expect("screenshot at capture sample");
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
}
