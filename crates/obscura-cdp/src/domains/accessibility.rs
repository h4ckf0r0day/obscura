#[cfg(not(feature = "render"))]
use std::collections::HashMap;
use std::collections::HashSet;

use obscura_browser::accessibility::build_ax_nodes_with_styles;
use obscura_dom::NodeId;
use serde_json::{json, Value};

use crate::dispatch::CdpContext;

/// The document's accessibility tree, in tree order. Every call below is a
/// view of this one tree, so node ids agree between them.
fn full_tree(ctx: &CdpContext, session_id: &Option<String>) -> Result<Vec<Value>, String> {
    let page = ctx.get_session_page(session_id).ok_or("No page")?;
    #[cfg(feature = "render")]
    let styles = page.js.as_ref().map(|js| js.accessibility_styles()).unwrap_or_default();
    #[cfg(not(feature = "render"))]
    let styles = HashMap::new();
    Ok(page.with_dom(|dom| build_ax_nodes_with_styles(dom, &styles)).unwrap_or_default())
}

pub async fn handle(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    match method {
        "enable" => Ok(json!({})),
        "getFullAXTree" => Ok(json!({"nodes": full_tree(ctx, session_id)?})),
        "getRootAXNode" => {
            let root = full_tree(ctx, session_id)?
                .into_iter()
                .find(|node| node.get("parentId").is_none())
                .ok_or("No root node")?;
            Ok(json!({"node": root}))
        }
        "getChildAXNodes" => {
            let id = params.get("id").and_then(Value::as_str).ok_or("Invalid parameters")?;
            let nodes = full_tree(ctx, session_id)?;
            let parent = nodes.iter().find(|node| node["nodeId"] == id).ok_or("Invalid ID")?;
            let child_ids: HashSet<&str> = parent["childIds"].as_array()
                .map(|ids| ids.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            let children: Vec<&Value> = nodes.iter()
                .filter(|node| node["nodeId"].as_str().is_some_and(|id| child_ids.contains(id))).collect();
            Ok(json!({"nodes": children}))
        }
        "queryAXTree" => {
            if !["nodeId", "backendNodeId", "objectId"].iter().any(|key| params.get(*key).is_some_and(|value| !value.is_null())) {
                return Err("Either nodeId, backendNodeId or objectId must be specified".to_string());
            }
            let scope = {
                let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
                // Chrome's message for each way of naming a node that is not there.
                let missing = if params.get("nodeId").is_some_and(|value| !value.is_null()) {
                    "Could not find node with given id"
                } else if params.get("backendNodeId").is_some_and(|value| !value.is_null()) {
                    "No node found for given backend id"
                } else {
                    "Invalid remote object id"
                };
                let root = super::dom::resolve_node_id(page, params).ok()
                    .and_then(|id| u32::try_from(id).ok())
                    .map(NodeId::new)
                    .ok_or(missing)?;
                // The node itself and everything under it.
                let mut scope: HashSet<u32> = page
                    .with_dom(|dom| dom.get_node(root).map(|_| dom.descendants(root).into_iter().map(|id| id.raw()).collect()))
                    .flatten()
                    .ok_or(missing)?;
                scope.insert(root.raw());
                scope
            };
            let role = params.get("role").and_then(Value::as_str);
            let name = params.get("accessibleName").and_then(Value::as_str);
            let matches: Vec<Value> = full_tree(ctx, session_id)?
                .into_iter()
                .filter(|node| node["backendDOMNodeId"].as_u64().is_some_and(|id| scope.contains(&(id as u32))))
                .filter(|node| role.is_none_or(|role| node["role"]["value"] == role))
                // A node with no name has the empty name.
                .filter(|node| name.is_none_or(|name| node["name"]["value"].as_str().unwrap_or("") == name))
                .collect();
            Ok(json!({"nodes": matches}))
        }
        _ => Ok(json!({})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "data:text/html,<!doctype html><title>AX probe</title><body><h1>Orders</h1><button>Apply</button>\
        <div id=box><button>Inner</button><a href=/x>Link</a></div>";

    async fn page() -> (CdpContext, Option<String>) {
        let mut ctx = CdpContext::new();
        let id = ctx.create_page();
        let session = Some("ax-session".to_string());
        ctx.sessions.insert(session.clone().unwrap(), id);
        ctx.get_session_page_mut(&session).unwrap().navigate(PAGE).await.unwrap();
        (ctx, session)
    }

    fn brief(node: &Value) -> String {
        format!("{}:{}", node["role"]["value"].as_str().unwrap(), node["name"]["value"].as_str().unwrap_or(""))
    }

    async fn query(ctx: &mut CdpContext, session: &Option<String>, params: Value) -> Vec<String> {
        let reply = handle("queryAXTree", &params, ctx, session).await.unwrap();
        reply["nodes"].as_array().unwrap().iter().map(brief).collect()
    }

    fn node_id(ctx: &mut CdpContext, session: &Option<String>, script: &str) -> u64 {
        ctx.get_session_page_mut(session).unwrap().evaluate(script).as_f64().unwrap() as u64
    }

    #[tokio::test]
    async fn root_and_children_are_views_of_the_full_tree() {
        let (mut ctx, session) = page().await;
        let full = handle("getFullAXTree", &json!({}), &mut ctx, &session).await.unwrap();
        let full = full["nodes"].as_array().unwrap();

        let root = handle("getRootAXNode", &json!({}), &mut ctx, &session).await.unwrap();
        assert_eq!(root["node"], full[0]);
        assert_eq!(root["node"]["role"]["value"], "RootWebArea");

        // Walking down with getChildAXNodes from the root reaches every node
        // getFullAXTree lists, each exactly once.
        let mut reached = vec![root["node"].clone()];
        let mut next = 0;
        while next < reached.len() {
            let id = reached[next]["nodeId"].clone();
            let children = handle("getChildAXNodes", &json!({"id": id}), &mut ctx, &session).await.unwrap();
            for child in children["nodes"].as_array().unwrap() {
                assert_eq!(child["parentId"], id);
                reached.push(child.clone());
            }
            next += 1;
        }
        assert_eq!(reached.len(), full.len());
        for node in full {
            assert!(reached.contains(node), "{} was not reached", brief(node));
        }

        // Chrome's errors for the same mistakes.
        let bad = handle("getChildAXNodes", &json!({"id": "999999"}), &mut ctx, &session).await;
        assert_eq!(bad.unwrap_err(), "Invalid ID");
        let missing = handle("getChildAXNodes", &json!({}), &mut ctx, &session).await;
        assert_eq!(missing.unwrap_err(), "Invalid parameters");
    }

    // An id from one call names the same node in the next, also after the
    // document has changed, as it does in Chrome. Ids that counted nodes in
    // tree order moved on to another node when one was inserted earlier.
    #[tokio::test]
    async fn node_ids_survive_a_change_to_the_document() {
        let (mut ctx, session) = page().await;
        let link = |nodes: &Value| nodes["nodes"].as_array().unwrap().iter()
            .find(|node| node["role"]["value"] == "link").unwrap()["nodeId"].clone();
        let before = link(&handle("getFullAXTree", &json!({}), &mut ctx, &session).await.unwrap());
        ctx.get_session_page_mut(&session).unwrap().evaluate(
            "document.body.insertBefore(document.createElement('h2'), document.body.firstChild).textContent = 'New';");
        let after = link(&handle("getFullAXTree", &json!({}), &mut ctx, &session).await.unwrap());
        assert_eq!(before, after);
        let children = handle("getChildAXNodes", &json!({"id": before}), &mut ctx, &session).await.unwrap();
        let children: Vec<String> = children["nodes"].as_array().unwrap().iter().map(brief).collect();
        assert_eq!(children, ["StaticText:Link"]);
    }

    // Chrome's answers for a node that is not there and for an empty name.
    #[tokio::test]
    async fn query_reports_unknown_nodes_and_matches_the_empty_name() {
        let (mut ctx, session) = page().await;
        for (params, message) in [
            (json!({"nodeId": 999999}), "Could not find node with given id"),
            (json!({"nodeId": 4294967297u64}), "Could not find node with given id"),
            (json!({"backendNodeId": 999999}), "No node found for given backend id"),
            (json!({"objectId": "nope"}), "Invalid remote object id"),
        ] {
            assert_eq!(handle("queryAXTree", &params, &mut ctx, &session).await.unwrap_err(), message, "{params}");
        }
        let boxed = node_id(&mut ctx, &session, "return document.getElementById('box')._nid;");
        // The container itself is the one unnamed node under it.
        assert_eq!(query(&mut ctx, &session, json!({"backendNodeId": boxed, "accessibleName": ""})).await, ["generic:"]);
        assert!(query(&mut ctx, &session, json!({"backendNodeId": boxed, "accessibleName": "", "role": "button"})).await.is_empty());
    }

    // The expected lists are what headless Chromium 159 returns for the same
    // page and queries, leaving out the text nodes.
    #[tokio::test]
    async fn query_filters_a_subtree_by_role_and_name() {
        let (mut ctx, session) = page().await;
        let document = node_id(&mut ctx, &session, "return document._nid;");
        let boxed = node_id(&mut ctx, &session, "return document.getElementById('box')._nid;");
        let heading = node_id(&mut ctx, &session, "return document.querySelector('h1')._nid;");
        let elements = |found: Vec<String>| -> Vec<String> {
            found.into_iter().filter(|node| !node.starts_with("StaticText")).collect()
        };

        assert_eq!(elements(query(&mut ctx, &session, json!({"nodeId": document, "accessibleName": "Apply"})).await), ["button:Apply"]);
        assert_eq!(query(&mut ctx, &session, json!({"nodeId": document, "role": "button"})).await, ["button:Apply", "button:Inner"]);
        assert_eq!(query(&mut ctx, &session, json!({"nodeId": boxed, "role": "button"})).await, ["button:Inner"]);
        assert_eq!(query(&mut ctx, &session, json!({"nodeId": document, "role": "button", "accessibleName": "Inner"})).await, ["button:Inner"]);
        assert!(query(&mut ctx, &session, json!({"nodeId": document, "role": "slider"})).await.is_empty());
        assert_eq!(query(&mut ctx, &session, json!({"backendNodeId": boxed, "role": "link"})).await, ["link:Link"]);
        // The node the query starts from can match too.
        assert_eq!(query(&mut ctx, &session, json!({"nodeId": heading, "role": "heading"})).await, ["heading:Orders"]);
        // With no filter the whole subtree comes back.
        assert_eq!(
            elements(query(&mut ctx, &session, json!({"nodeId": boxed})).await),
            ["generic:", "button:Inner", "link:Link"]
        );

        let unscoped = handle("queryAXTree", &json!({"role": "button"}), &mut ctx, &session).await;
        assert_eq!(unscoped.unwrap_err(), "Either nodeId, backendNodeId or objectId must be specified");
    }
}
