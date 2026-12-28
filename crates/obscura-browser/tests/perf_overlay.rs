use std::sync::Arc;

use obscura_browser::{BrowserContext, Page, PerfOverlayPosition};

#[tokio::test(flavor = "current_thread")]
async fn perf_overlay_composites_without_mutating_dom_and_reports_live_metrics() {
    // 1. Live snapshot counters on a static document.
    let mut page = Page::new(
        "page-1".to_string(),
        Arc::new(BrowserContext::new("perf-hud-test".to_string())),
    );
    page.set_viewport((480.0, 280.0));
    page.navigate(
        "data:text/html,<!doctype html><html><head><style>html,body{margin:0;background:%23ffffff;}</style></head><body><div id='host'>Hello</div><script>window.__arr = Array.from({length: 512}, (_, i) => i);</script></body></html>",
    )
    .await
    .expect("data url navigation");
    let nodes_before = page.with_dom(|dom| dom.len()).expect("dom present");

    page.set_perf_overlay_interactive_refs(Some(7));
    let initial_snap = page.perf_metrics_snapshot();
    assert!(initial_snap.dom_nodes >= 6);
    assert_eq!(initial_snap.stylesheet_count, 1);
    assert_eq!(initial_snap.frame_count, 1);
    assert_eq!(initial_snap.interactive_refs, Some(7));
    assert!(
        initial_snap.fps.is_none(),
        "static snapshot before compositing frames must have fps=None"
    );

    #[cfg(feature = "render")]
    {
        // Clean baseline capture with overlay disabled.
        let baseline = page
            .screenshot_raster_with_animation_sample((480.0, 280.0), page.live_animation_sample())
            .expect("baseline raster");

        // Enable overlay and capture: HUD pixels must appear with ZERO DOM nodes added.
        page.set_perf_overlay(true, PerfOverlayPosition::TopRight);
        page.set_perf_overlay_interactive_refs(Some(3));
        let with_hud = page
            .screenshot_raster_with_animation_sample((480.0, 280.0), page.live_animation_sample())
            .expect("hud raster");
        let nodes_after_hud = page.with_dom(|dom| dom.len()).expect("dom present");
        assert_eq!(
            nodes_before, nodes_after_hud,
            "compositor HUD must inject 0 DOM nodes"
        );
        assert_ne!(
            baseline.as_raw(),
            with_hud.as_raw(),
            "enabled perf overlay must visibly composite onto the framebuffer"
        );

        // Verify exact cyan hairline pixel at TopRight (x = 480 - 256 - 12 = 212, y = 12).
        let px = with_hud.get_pixel(212, 12).0;
        assert_eq!(
            px,
            [0x6E, 0xE2, 0xF5, 0xFF],
            "expected #6EE2F5 top-left accent pixel"
        );

        // PNG path succeeds with overlay enabled and increments frame count.
        let png_bytes = page.screenshot((480.0, 280.0)).expect("hud png");
        assert!(
            png_bytes.starts_with(&[137, 80, 78, 71]),
            "expected valid PNG header"
        );

        let snap = page.perf_metrics_snapshot();
        assert!(snap.fps.is_some(), "expected rolling FPS after >= 2 composited frames");
        assert!(snap.paint_count >= 2, "expected paint_count >= 2, got {}", snap.paint_count);
        assert!(snap.layout_count >= 1, "expected layout_count >= 1, got {}", snap.layout_count);
        assert!(snap.v8_heap_used_bytes > 0, "expected live V8 heap usage > 0");
        assert!(snap.v8_heap_total_bytes >= snap.v8_heap_used_bytes);
        assert_eq!(snap.interactive_refs, Some(3));

        // Disabling overlay restores exact clean pixels.
        page.set_perf_overlay(false, PerfOverlayPosition::TopRight);
        let after_disable = page
            .screenshot_raster_with_animation_sample((480.0, 280.0), page.live_animation_sample())
            .expect("post-disable raster");
        assert_eq!(
            baseline.as_raw(),
            after_disable.as_raw(),
            "disabling perf overlay must restore exact clean pixels"
        );
    }

    // 2. Context-inherited perf_overlay populates V8 heap stats on navigate without calling set_perf_overlay.
    let mut inherited_ctx = BrowserContext::new("perf-inherit-test".to_string());
    inherited_ctx.perf_overlay = (true, PerfOverlayPosition::BottomLeft);
    let mut page2 = Page::new("page-2".to_string(), Arc::new(inherited_ctx));
    assert!(page2.perf_overlay_enabled());
    assert_eq!(page2.perf_overlay_position(), PerfOverlayPosition::BottomLeft);
    page2
        .navigate("data:text/html,<!doctype html><html><body><div>ok</div></body></html>")
        .await
        .expect("data url navigation");
    let snap2 = page2.perf_metrics_snapshot();
    assert!(snap2.v8_heap_used_bytes > 0);
}
