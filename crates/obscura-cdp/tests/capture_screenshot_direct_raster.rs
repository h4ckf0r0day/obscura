#![cfg(feature = "render")]

use base64::Engine as _;
use obscura_cdp::dispatch::{dispatch, CdpContext};
use obscura_cdp::types::CdpRequest;
use serde_json::{json, Value};

async fn cdp(
    ctx: &mut CdpContext,
    id: u64,
    method: &str,
    params: Value,
    session_id: Option<&str>,
) -> Value {
    let response = dispatch(
        &CdpRequest {
            id,
            method: method.into(),
            params,
            session_id: session_id.map(str::to_string),
        },
        ctx,
    )
    .await;
    assert!(
        response.error.is_none(),
        "{method} failed: {:?}",
        response.error
    );
    response.result.unwrap_or_else(|| json!({}))
}

async fn cdp_err(
    ctx: &mut CdpContext,
    id: u64,
    method: &str,
    params: Value,
    session_id: Option<&str>,
) -> String {
    let response = dispatch(
        &CdpRequest {
            id,
            method: method.into(),
            params,
            session_id: session_id.map(str::to_string),
        },
        ctx,
    )
    .await;
    response
        .error
        .expect("expected CDP error response")
        .message
}

fn data_html_url(html: &str) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(html.as_bytes());
    format!("data:text/html;base64,{encoded}")
}

fn decode_screenshot(result: &Value) -> (Vec<u8>, image::ImageFormat, image::RgbaImage) {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(result["data"].as_str().expect("screenshot data"))
        .expect("valid base64");
    let format = image::guess_format(&bytes).expect("image format");
    let raster = image::load_from_memory_with_format(&bytes, format)
        .expect("decode image")
        .into_rgba8();
    (bytes, format, raster)
}

#[tokio::test]
async fn direct_raster_screenshot_paths_match_default_png_pixels() {
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session = format!("{page_id}-session");
    ctx.sessions.insert(session.clone(), page_id.clone());

    let html = r#"<!doctype html><html><body style="margin:0;background:transparent">
        <div style="display:flex;width:160px;height:80px">
            <div style="width:80px;height:80px;background:rgb(224,49,49)"></div>
            <div style="width:80px;height:80px;background:rgba(24,100,171,0.5)"></div>
        </div>
    </body></html>"#;

    let url = data_html_url(html);
    cdp(
        &mut ctx,
        1,
        "Emulation.setDeviceMetricsOverride",
        json!({"width": 160, "height": 80, "deviceScaleFactor": 1, "mobile": false}),
        Some(&session),
    )
    .await;
    cdp(
        &mut ctx,
        2,
        "Page.navigate",
        json!({"url": url}),
        Some(&session),
    )
    .await;

    // 1. Opaque viewport (region == None): default PNG vs optimizeForSpeed PNG vs WebP vs JPEG.
    let (default_bytes, default_fmt, default_rgba) = decode_screenshot(
        &cdp(&mut ctx, 3, "Page.captureScreenshot", json!({}), Some(&session)).await,
    );
    assert_eq!(default_fmt, image::ImageFormat::Png);
    assert_eq!(default_rgba.get_pixel(40, 40).0, [224, 49, 49, 255]);
    let native_png = ctx
        .get_session_page(&Some(session.clone()))
        .expect("page")
        .screenshot((160.0, 80.0))
        .expect("native png");
    assert_eq!(default_bytes, native_png);

    let (fast_bytes, fast_fmt, fast_rgba) = decode_screenshot(
        &cdp(
            &mut ctx,
            4,
            "Page.captureScreenshot",
            json!({"format": "png", "optimizeForSpeed": true}),
            Some(&session),
        )
        .await,
    );
    assert_eq!(fast_fmt, image::ImageFormat::Png);
    assert_eq!(fast_rgba, default_rgba);
    assert!(
        fast_bytes.len() < default_rgba.as_raw().len() / 2,
        "Up-filtered optimizeForSpeed PNG should compress flat surfaces well: {} bytes",
        fast_bytes.len()
    );

    let (_, webp_fmt, webp_rgba) = decode_screenshot(
        &cdp(
            &mut ctx,
            5,
            "Page.captureScreenshot",
            json!({"format": "webp"}),
            Some(&session),
        )
        .await,
    );
    assert_eq!(webp_fmt, image::ImageFormat::WebP);
    assert_eq!(webp_rgba, default_rgba);

    let (_, jpeg_fmt, jpeg_rgba) = decode_screenshot(
        &cdp(
            &mut ctx,
            6,
            "Page.captureScreenshot",
            json!({"format": "jpeg", "quality": 85}),
            Some(&session),
        )
        .await,
    );
    assert_eq!(jpeg_fmt, image::ImageFormat::Jpeg);
    assert_eq!(jpeg_rgba.dimensions(), (160, 80));

    // 2. Transparent capture (omitBackground): direct-raster path must match demultiplied alpha.
    cdp(
        &mut ctx,
        7,
        "Emulation.setDefaultBackgroundColorOverride",
        json!({"color": {"r": 0, "g": 0, "b": 0, "a": 0}}),
        Some(&session),
    )
    .await;
    let (_, _, trans_default_rgba) = decode_screenshot(
        &cdp(&mut ctx, 8, "Page.captureScreenshot", json!({}), Some(&session)).await,
    );
    let (_, _, trans_fast_rgba) = decode_screenshot(
        &cdp(
            &mut ctx,
            9,
            "Page.captureScreenshot",
            json!({"format": "png", "optimizeForSpeed": true}),
            Some(&session),
        )
        .await,
    );
    let (_, _, trans_webp_rgba) = decode_screenshot(
        &cdp(
            &mut ctx,
            10,
            "Page.captureScreenshot",
            json!({"format": "webp"}),
            Some(&session),
        )
        .await,
    );
    assert_eq!(trans_fast_rgba, trans_default_rgba);
    assert_eq!(trans_webp_rgba, trans_default_rgba);
    assert_eq!(trans_default_rgba.get_pixel(40, 40).0, [224, 49, 49, 255]);
    let right_alpha = trans_default_rgba.get_pixel(120, 40).0[3];
    assert!(
        right_alpha > 0 && right_alpha < 255,
        "expected semi-transparent pixel on right half, got alpha={right_alpha}"
    );

    // 3. Clipped & scaled region (region == Some): default PNG vs optimizeForSpeed PNG vs WebP.
    let clip = json!({"x": 40.0, "y": 10.0, "width": 80.0, "height": 40.0, "scale": 2.0});
    let (_, _, clip_default_rgba) = decode_screenshot(
        &cdp(
            &mut ctx,
            11,
            "Page.captureScreenshot",
            json!({"clip": clip}),
            Some(&session),
        )
        .await,
    );
    let (_, _, clip_fast_rgba) = decode_screenshot(
        &cdp(
            &mut ctx,
            12,
            "Page.captureScreenshot",
            json!({"clip": clip, "format": "png", "optimizeForSpeed": true}),
            Some(&session),
        )
        .await,
    );
    let (_, _, clip_webp_rgba) = decode_screenshot(
        &cdp(
            &mut ctx,
            13,
            "Page.captureScreenshot",
            json!({"clip": clip, "format": "webp"}),
            Some(&session),
        )
        .await,
    );
    assert_eq!(clip_default_rgba.dimensions(), (160, 80));
    assert_eq!(clip_fast_rgba, clip_default_rgba);
    assert_eq!(clip_webp_rgba, clip_default_rgba);

    // 4. DOM-only page (no JS runtime): direct-raster viewport capture and screencast fallback.
    let dom_only_id = ctx.create_page();
    let dom_only_session = format!("{dom_only_id}-session");
    ctx.sessions
        .insert(dom_only_session.clone(), dom_only_id.clone());
    {
        let page = ctx.get_page_mut(&dom_only_id).expect("dom-only page");
        page.viewport = (160.0, 80.0);
        page.js = None;
        page.dom = Some(obscura_dom::parse_html(html));
    }
    let (_, _, dom_default_rgba) = decode_screenshot(
        &cdp(
            &mut ctx,
            14,
            "Page.captureScreenshot",
            json!({}),
            Some(&dom_only_session),
        )
        .await,
    );
    assert_eq!(dom_default_rgba.get_pixel(40, 40).0, [224, 49, 49, 255]);
    let (_, _, dom_fast_rgba) = decode_screenshot(
        &cdp(
            &mut ctx,
            15,
            "Page.captureScreenshot",
            json!({"format": "png", "optimizeForSpeed": true}),
            Some(&dom_only_session),
        )
        .await,
    );
    let (_, dom_jpeg_fmt, dom_jpeg_rgba) = decode_screenshot(
        &cdp(
            &mut ctx,
            16,
            "Page.captureScreenshot",
            json!({"format": "jpeg", "quality": 80}),
            Some(&dom_only_session),
        )
        .await,
    );
    assert_eq!(dom_fast_rgba, dom_default_rgba);
    assert_eq!(dom_jpeg_fmt, image::ImageFormat::Jpeg);
    assert_eq!(dom_jpeg_rgba.dimensions(), (160, 80));

    ctx.pending_events.clear();
    cdp(
        &mut ctx,
        17,
        "Page.startScreencast",
        json!({"format": "png", "maxWidth": 160, "maxHeight": 80}),
        Some(&dom_only_session),
    )
    .await;
    let frame_event = ctx
        .pending_events
        .iter()
        .find(|event| event.method == "Page.screencastFrame")
        .expect("DOM-only startScreencast must emit a frame");
    let (_, frame_fmt, frame_rgba) = decode_screenshot(&frame_event.params);
    assert_eq!(frame_fmt, image::ImageFormat::Png);
    assert_eq!(frame_rgba, dom_default_rgba);
}

#[tokio::test]
async fn striped_full_page_direct_raster_and_non_png_limit_handling() {
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session = format!("{page_id}-session");
    ctx.sessions.insert(session.clone(), page_id.clone());

    // 1000 x 17000 = 17M pixels exceeds MAX_CAPTURE_PIXELS (16M), exercising
    // encode_long_full_page_png's direct-raster strip path.
    let html = r#"<!doctype html><html><body style="margin:0;background:rgb(255,255,255)">
        <div style="width:1000px;height:100px;background:rgb(224,49,49)"></div>
        <div style="width:1000px;height:16800px;background:rgb(242,243,245)"></div>
        <div style="width:1000px;height:100px;background:rgb(0,180,42)"></div>
    </body></html>"#;

    let url = data_html_url(html);
    cdp(
        &mut ctx,
        1,
        "Emulation.setDeviceMetricsOverride",
        json!({"width": 1000, "height": 400, "deviceScaleFactor": 1, "mobile": false}),
        Some(&session),
    )
    .await;
    cdp(
        &mut ctx,
        2,
        "Page.navigate",
        json!({"url": url}),
        Some(&session),
    )
    .await;

    let (fast_bytes, fast_fmt, fast_rgba) = decode_screenshot(
        &cdp(
            &mut ctx,
            3,
            "Page.captureScreenshot",
            json!({"format": "png", "captureBeyondViewport": true, "optimizeForSpeed": true}),
            Some(&session),
        )
        .await,
    );
    assert_eq!(fast_fmt, image::ImageFormat::Png);
    assert_eq!(fast_rgba.dimensions(), (1000, 17000));
    assert_eq!(fast_rgba.get_pixel(500, 50).0, [224, 49, 49, 255]);
    assert_eq!(fast_rgba.get_pixel(500, 16950).0, [0, 180, 42, 255]);
    assert!(
        fast_bytes.len() < 4 * 1024 * 1024,
        "Up-filtered striped optimizeForSpeed PNG should stay compact: {} bytes",
        fast_bytes.len()
    );

    // JPEG/WebP exceeding the single-surface allocation limit must error, not fall back to PNG.
    let jpeg_err = cdp_err(
        &mut ctx,
        4,
        "Page.captureScreenshot",
        json!({"format": "jpeg", "captureBeyondViewport": true}),
        Some(&session),
    )
    .await;
    assert!(
        jpeg_err.contains("too large") || jpeg_err.contains("limit"),
        "unexpected JPEG limit error: {jpeg_err}"
    );
}

#[tokio::test]
async fn adhoc_viewport_direct_raster_honors_emulated_print_media() {
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session = format!("{page_id}-session");
    ctx.sessions.insert(session.clone(), page_id.clone());

    let html = r#"<!doctype html><html><head><style>
        body { margin: 0; background: rgb(224, 49, 49); }
        @media print { body { background: rgb(0, 180, 42); } }
    </style></head><body></body></html>"#;

    let url = data_html_url(html);
    cdp(
        &mut ctx,
        1,
        "Emulation.setDeviceMetricsOverride",
        json!({"width": 160, "height": 80, "deviceScaleFactor": 1, "mobile": false}),
        Some(&session),
    )
    .await;
    cdp(
        &mut ctx,
        2,
        "Page.navigate",
        json!({"url": url}),
        Some(&session),
    )
    .await;
    // Exercise `paint_unprepared_with_retained_resources`'s non-Screen media branch
    // via an ad-hoc viewport (120x60 != prepared 160x80).
    let page = ctx.get_session_page(&Some(session)).expect("page");
    let previous = page
        .js
        .as_ref()
        .expect("js runtime")
        .set_render_media(obscura_js::CssMediaType::Print);
    let sample = page.live_animation_sample();
    let png = page
        .screenshot_with_animation_sample((120.0, 60.0), sample)
        .expect("print ad-hoc png");
    let reference = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .expect("decode print png")
        .into_rgba8();
    let direct = page
        .screenshot_raster_with_animation_sample((120.0, 60.0), sample)
        .expect("print ad-hoc direct raster");
    page.js.as_ref().expect("js runtime").set_render_media(previous);

    assert_eq!(direct.dimensions(), (120, 60));
    assert_eq!(direct, reference);
    assert_eq!(direct.get_pixel(60, 30).0, [0, 180, 42, 255]);
}

#[tokio::test]
async fn table_viewport_metrics_and_clip_preserve_live_geometry() {
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session = format!("{page_id}-session");
    ctx.sessions.insert(session.clone(), page_id);
    let sid = Some(session.clone());
    let html = format!(
        "<!doctype html><table><tbody>{}<tr><td>A wider last cell</td><td>end</td></tr></tbody></table>",
        "<tr><td>data</td><td>value</td></tr>".repeat(200)
    );
    cdp(&mut ctx, 1, "Emulation.setDeviceMetricsOverride",
        json!({"width":400,"height":160,"deviceScaleFactor":1,"mobile":false}), Some(&session)).await;
    cdp(&mut ctx, 2, "Page.navigate", json!({"url":data_html_url(&html)}), Some(&session)).await;
    let metrics = cdp(&mut ctx, 3, "Page.getLayoutMetrics", json!({}), Some(&session)).await;
    assert_eq!(metrics["cssContentSize"], metrics["contentSize"]);
    assert_eq!(metrics["layoutViewport"]["pageY"].as_f64(), Some(0.0));
    let clip = json!({"clip":{"x":0,"y":0,"width":400,"height":160,"scale":1}});
    let (_, _, first) = decode_screenshot(
        &cdp(&mut ctx, 4, "Page.captureScreenshot", clip.clone(), Some(&session)).await);
    assert_eq!(first.dimensions(), (400, 160));
    let page = ctx.get_session_page(&sid).unwrap();
    // Neither the metrics request nor the explicit viewport clip should
    // have populated the live layout. Now force a full layout as a reference.
    let cold = page.js.as_ref().unwrap().cold_table_document_size().expect("still cold");
    assert!(cold.1 > 3000.0);
    assert_eq!(page.prepared_content_size(), Some(cold));
    let full = cdp(&mut ctx, 5, "Page.getLayoutMetrics", json!({}), Some(&session)).await;
    assert_eq!(metrics, full);
    let (_, _, second) = decode_screenshot(
        &cdp(&mut ctx, 6, "Page.captureScreenshot", clip, Some(&session)).await);
    assert!(first == second);
    ctx.get_session_page_mut(&sid).unwrap().evaluate(
        "document.querySelector('td').style.height = '200px'");
    let changed = cdp(&mut ctx, 7, "Page.getLayoutMetrics", json!({}), Some(&session)).await;
    assert!(changed["cssContentSize"]["height"].as_f64().unwrap() > f64::from(cold.1));
}

#[tokio::test]
async fn table_geometry_scrolled_metrics_and_document_clips() {
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session = format!("{page_id}-session");
    ctx.sessions.insert(session.clone(), page_id);
    let sid = Some(session.clone());
    let mut html = String::from("<!doctype html><table><tbody>");
    for i in 0..600 {
        html.push_str(&format!("<tr><td>item {i}</td></tr>"));
    }
    cdp(&mut ctx, 1, "Emulation.setDeviceMetricsOverride",
        json!({"width":400,"height":160,"deviceScaleFactor":1,"mobile":false}), Some(&session)).await;
    cdp(&mut ctx, 2, "Page.navigate", json!({"url":data_html_url(&html)}), Some(&session)).await;
    let capture = |y: u32| json!({"clip":{"x":0,"y":y,"width":400,"height":160,"scale":1}});
    let (_, _, top) = decode_screenshot(
        &cdp(&mut ctx, 3, "Page.captureScreenshot", capture(0), Some(&session)).await);
    ctx.get_session_page_mut(&sid).unwrap().evaluate("window.scrollTo(0, 3300)");
    let metrics = cdp(&mut ctx, 4, "Page.getLayoutMetrics", json!({}), Some(&session)).await;
    assert_eq!(metrics["layoutViewport"]["pageY"].as_f64(), Some(3300.0));
    let (_, _, live) = decode_screenshot(
        &cdp(&mut ctx, 5, "Page.captureScreenshot", json!({}), Some(&session)).await);
    let (_, _, clip) = decode_screenshot(
        &cdp(&mut ctx, 6, "Page.captureScreenshot", capture(3300), Some(&session)).await);
    assert!(live == clip && live != top);
    let (_, _, origin) = decode_screenshot(
        &cdp(&mut ctx, 7, "Page.captureScreenshot", capture(0), Some(&session)).await);
    assert!(origin == top);
    let full = cdp(&mut ctx, 8, "Page.getLayoutMetrics", json!({}), Some(&session)).await;
    assert_eq!(metrics, full);
    let (_, _, reference) = decode_screenshot(
        &cdp(&mut ctx, 9, "Page.captureScreenshot", json!({}), Some(&session)).await);
    assert!(live == reference);
}
