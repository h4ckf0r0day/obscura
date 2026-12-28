use obscura_cdp::dispatch::{dispatch, CdpContext};
use obscura_cdp::types::CdpRequest;
use serde_json::json;

#[tokio::test(flavor = "current_thread")]
async fn overlay_and_performance_domains_toggle_hud_and_report_live_metrics() {
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session = Some("perf-sess".to_string());
    ctx.sessions.insert(session.clone().unwrap(), page_id);
    let page = ctx.get_session_page_mut(&session).expect("session page");
    page.navigate(
        "data:text/html,<html><head><style>body{margin:0}</style></head><body><p>Hello</p></body></html>",
    )
    .await
    .expect("data url navigation");

    let fps_on = dispatch(
        &CdpRequest {
            id: 1,
            method: "Overlay.setShowFPSCounter".into(),
            params: json!({ "show": true }),
            session_id: session.clone(),
        },
        &mut ctx,
    )
    .await;
    assert!(fps_on.error.is_none());
    assert!(ctx.get_session_page(&session).unwrap().perf_overlay_enabled());

    let pos_set = dispatch(
        &CdpRequest {
            id: 2,
            method: "Overlay.setShowPerfOverlay".into(),
            params: json!({ "show": true, "position": "bottom-left" }),
            session_id: session.clone(),
        },
        &mut ctx,
    )
    .await;
    assert!(pos_set.error.is_none());
    assert_eq!(
        ctx.get_session_page(&session).unwrap().perf_overlay_position(),
        obscura_browser::PerfOverlayPosition::BottomLeft
    );

    let bad_pos = dispatch(
        &CdpRequest {
            id: 3,
            method: "Overlay.setShowPerfOverlay".into(),
            params: json!({ "show": true, "position": "middle" }),
            session_id: session.clone(),
        },
        &mut ctx,
    )
    .await;
    assert!(bad_pos.error.is_some());

    let metrics_resp = dispatch(
        &CdpRequest {
            id: 4,
            method: "Performance.getMetrics".into(),
            params: json!({}),
            session_id: session.clone(),
        },
        &mut ctx,
    )
    .await;
    assert!(metrics_resp.error.is_none());
    let metrics = metrics_resp
        .result
        .unwrap()
        .get("metrics")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .expect("metrics array");
    let find_metric = |name: &str| -> Option<f64> {
        metrics.iter().find_map(|entry| {
            (entry.get("name").and_then(serde_json::Value::as_str) == Some(name))
                .then(|| entry.get("value").and_then(serde_json::Value::as_f64))
                .flatten()
        })
    };
    assert!(find_metric("Nodes").unwrap_or(0.0) >= 4.0);
    assert!(find_metric("Stylesheets").unwrap_or(0.0) >= 1.0);
    assert!(find_metric("Frames").unwrap_or(0.0) >= 1.0);
    assert!(find_metric("DomEstimatedBytes").unwrap_or(0.0) > 0.0);
    assert!(find_metric("JSHeapUsedSize").unwrap_or(0.0) > 0.0);

    let fps_off = dispatch(
        &CdpRequest {
            id: 5,
            method: "Overlay.setShowFPSCounter".into(),
            params: json!({ "show": false }),
            session_id: session.clone(),
        },
        &mut ctx,
    )
    .await;
    assert!(fps_off.error.is_none());
    assert!(!ctx.get_session_page(&session).unwrap().perf_overlay_enabled());
}
