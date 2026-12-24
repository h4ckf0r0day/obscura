#[cfg(not(feature = "render"))]
use std::collections::HashMap;

use obscura_browser::accessibility::build_ax_nodes_with_styles;
use serde_json::{json, Value};

use crate::dispatch::CdpContext;

pub async fn handle(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    match method {
        "enable" => Ok(json!({})),
        "getFullAXTree" => {
            let page = ctx.get_session_page(session_id).ok_or("No page")?;
            let requested = params
                .get("frameId")
                .and_then(Value::as_str)
                .filter(|frame| !frame.is_empty())
                .unwrap_or(&page.frame_id)
                .to_string();
            #[cfg(feature = "render")]
            let styles = page.js.as_ref().map(|js| js.accessibility_styles()).unwrap_or_default();
            #[cfg(not(feature = "render"))]
            let styles = HashMap::new();

            let nodes = if requested == page.frame_id {
                page.with_dom(|dom| build_ax_nodes_with_styles(dom, &styles))
                    .ok_or("No document")?
            } else {
                let child_id = crate::domains::page::parse_child_frame_id(&page.frame_id, &requested)
                    .ok_or_else(|| format!("No frame with id {requested}"))?;
                let frame = page
                    .frames
                    .iter()
                    .find(|frame| frame.frame_id() == child_id)
                    .ok_or_else(|| format!("No frame with id {requested}"))?;
                frame
                    .with_dom(|dom| build_ax_nodes_with_styles(dom, &Default::default()))
                    .ok_or_else(|| format!("No document for frame {requested}"))?
            };
            Ok(json!({"nodes": nodes}))
        }
        _ => Ok(json!({})),
    }
}
