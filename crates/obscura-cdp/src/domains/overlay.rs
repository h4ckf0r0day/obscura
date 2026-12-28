use serde_json::{json, Value};

use crate::dispatch::CdpContext;

pub fn handle(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    match method {
        "setShowFPSCounter" => {
            let show = params
                .get("show")
                .and_then(Value::as_bool)
                .ok_or_else(|| "Overlay.setShowFPSCounter requires boolean 'show'".to_string())?;
            let page = ctx
                .get_session_page_mut(session_id)
                .ok_or_else(|| "No page for session".to_string())?;
            let pos = page.perf_overlay_position();
            page.set_perf_overlay(show, pos);
            Ok(json!({}))
        }
        "setShowPerfOverlay" => {
            let show = params
                .get("show")
                .and_then(Value::as_bool)
                .ok_or_else(|| "Overlay.setShowPerfOverlay requires boolean 'show'".to_string())?;
            let page = ctx
                .get_session_page_mut(session_id)
                .ok_or_else(|| "No page for session".to_string())?;
            let pos = match params.get("position") {
                None | Some(Value::Null) => page.perf_overlay_position(),
                Some(val) => {
                    let raw = val.as_str().ok_or_else(|| {
                        "Overlay.setShowPerfOverlay 'position' must be a string".to_string()
                    })?;
                    obscura_browser::PerfOverlayPosition::parse(raw).ok_or_else(|| {
                        format!(
                            "Invalid Overlay.setShowPerfOverlay position '{raw}': expected top-right, top-left, bottom-right, or bottom-left"
                        )
                    })?
                }
            };
            page.set_perf_overlay(show, pos);
            Ok(json!({}))
        }
        _ => Ok(json!({})),
    }
}
