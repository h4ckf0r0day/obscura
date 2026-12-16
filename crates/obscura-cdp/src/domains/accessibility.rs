#[cfg(not(feature = "render"))]
use std::collections::HashMap;
use std::collections::HashSet;

use obscura_browser::accessibility::build_ax_nodes_with_styles;
use obscura_browser::Page;
use obscura_dom::NodeId;
use serde_json::{json, Value};

use crate::dispatch::CdpContext;

fn ax_nodes(page: &Page) -> Vec<Value> {
    #[cfg(feature = "render")]
    let styles = page.js.as_ref().map(|js| js.accessibility_styles()).unwrap_or_default();
    #[cfg(not(feature = "render"))]
    let styles = HashMap::new();
    page.with_dom(|dom| build_ax_nodes_with_styles(dom, &styles)).unwrap_or_default()
}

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
            Ok(json!({"nodes": ax_nodes(page)}))
        }
        "getRootAXNode" => {
            let page = ctx.get_session_page(session_id).ok_or("No page")?;
            let nodes = ax_nodes(page);
            let root = nodes
                .iter()
                .find(|node| node["role"]["value"] == "RootWebArea")
                .or_else(|| nodes.first())
                .ok_or("No accessibility root")?;
            Ok(json!({"node": root}))
        }
        "getChildAXNodes" => {
            let id = params.get("id").and_then(Value::as_str).ok_or("valid id required")?;
            let page = ctx.get_session_page(session_id).ok_or("No page")?;
            let nodes = ax_nodes(page);
            let parent = nodes
                .iter()
                .find(|node| node["nodeId"] == id)
                .ok_or("No node with given id found")?;
            let child_ids: Vec<&str> = parent
                .get("childIds")
                .and_then(Value::as_array)
                .map(|ids| ids.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let children: Vec<&Value> = child_ids
                .iter()
                .filter_map(|child| nodes.iter().find(|node| node["nodeId"] == *child))
                .collect();
            Ok(json!({"nodes": children}))
        }
        "queryAXTree" => {
            let page = ctx.get_session_page(session_id).ok_or("No page")?;
            let root = match params.get("nodeId").and_then(Value::as_u64) {
                None | Some(0) => page.with_dom(|dom| dom.document()).ok_or("No DOM loaded")?,
                Some(id) => {
                    let id = u32::try_from(id).map(NodeId::new).map_err(|_| "Invalid nodeId")?;
                    if page.with_dom(|dom| dom.get_node(id).is_some()) != Some(true) {
                        return Err("No node with given id found".into());
                    }
                    id
                }
            };
            let subtree: HashSet<NodeId> = page
                .with_dom(|dom| {
                    let mut ids: HashSet<NodeId> = dom.descendants(root).into_iter().collect();
                    ids.insert(root);
                    ids
                })
                .ok_or("No DOM loaded")?;
            let accessible_name = params.get("accessibleName").and_then(Value::as_str);
            let role = params.get("role").and_then(Value::as_str);
            let nodes: Vec<Value> = ax_nodes(page)
                .into_iter()
                .filter(|node| {
                    let backend = node["backendDOMNodeId"]
                        .as_u64()
                        .and_then(|id| u32::try_from(id).ok());
                    if !backend.map(|id| subtree.contains(&NodeId::new(id))).unwrap_or(false) {
                        return false;
                    }
                    if let Some(name) = accessible_name {
                        if node["name"]["value"].as_str() != Some(name) {
                            return false;
                        }
                    }
                    if let Some(role) = role {
                        if node["role"]["value"].as_str() != Some(role) {
                            return false;
                        }
                    }
                    true
                })
                .collect();
            Ok(json!({"nodes": nodes}))
        }
        _ => Ok(json!({})),
    }
}
