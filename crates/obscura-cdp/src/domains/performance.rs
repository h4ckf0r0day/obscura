use serde_json::{json, Value};

use crate::dispatch::CdpContext;

pub fn handle(
    method: &str,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    match method {
        "getMetrics" => {
            let page = ctx
                .get_session_page_mut(session_id)
                .ok_or_else(|| "No page for session".to_string())?;
            page.refresh_perf_v8_heap_stats_now();
            let snap = page.perf_metrics_snapshot();
            let mut metrics = vec![
                json!({ "name": "Redraws", "value": snap.paint_count as f64 }),
                json!({ "name": "Layouts", "value": snap.layout_count as f64 }),
                json!({ "name": "LayoutDurationMs", "value": snap.last_layout_ms }),
                json!({ "name": "PaintDurationMs", "value": snap.last_paint_ms }),
                json!({ "name": "FrameDurationMs", "value": snap.frame_ms }),
                json!({ "name": "DomMutations", "value": snap.dom_mutations as f64 }),
                json!({ "name": "Nodes", "value": snap.dom_nodes as f64 }),
                json!({ "name": "DomEstimatedBytes", "value": snap.dom_est_bytes as f64 }),
                json!({ "name": "Frames", "value": snap.frame_count as f64 }),
                json!({ "name": "ShadowRoots", "value": snap.shadow_root_count as f64 }),
                json!({ "name": "Stylesheets", "value": snap.stylesheet_count as f64 }),
                json!({ "name": "BytesIn", "value": snap.bytes_in as f64 }),
                json!({ "name": "BytesOut", "value": snap.bytes_out as f64 }),
                json!({ "name": "BytesInPerSec", "value": snap.bytes_in_per_sec as f64 }),
                json!({ "name": "BytesOutPerSec", "value": snap.bytes_out_per_sec as f64 }),
                json!({ "name": "RequestsCompleted", "value": snap.requests_completed as f64 }),
                json!({ "name": "RequestsInFlight", "value": f64::from(snap.requests_in_flight) }),
                json!({ "name": "RequestsBlocked", "value": snap.requests_blocked as f64 }),
                json!({ "name": "JSHeapUsedSize", "value": snap.v8_heap_used_bytes as f64 }),
                json!({ "name": "JSHeapTotalSize", "value": snap.v8_heap_total_bytes as f64 }),
            ];
            if let Some(fps) = snap.fps {
                metrics.push(json!({ "name": "FPS", "value": fps }));
            }
            if let Some(refs) = snap.interactive_refs {
                metrics.push(json!({ "name": "InteractiveRefs", "value": refs as f64 }));
            }
            if let Some(rss) = snap.rss_bytes {
                metrics.push(json!({ "name": "RssBytes", "value": rss as f64 }));
            }
            if let Some(peak) = snap.peak_rss_bytes {
                metrics.push(json!({ "name": "PeakRssBytes", "value": peak as f64 }));
            }
            if let Some(nav_ms) = snap.nav_ms {
                metrics.push(json!({ "name": "NavDurationMs", "value": nav_ms }));
            }
            Ok(json!({ "metrics": metrics }))
        }
        _ => Ok(json!({})),
    }
}
