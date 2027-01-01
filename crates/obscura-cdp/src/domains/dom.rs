use std::collections::HashMap;

use obscura_browser::Page;
use obscura_dom::{DomTree, NodeData, NodeId};
use obscura_js::runtime::CdpEvaluation;
use serde_json::{json, Value};

use crate::dispatch::CdpContext;
use crate::types::CdpEvent;

// DOM.enable persists across navigations. A published node tree only lives
// until the next document replacement, and may not have been requested yet.
pub(crate) struct DomSession {
    pub page_id: String,
    pub searches: HashMap<String, Vec<NodeId>>,
    frontend_ids: Option<FrontendNodeIds>,
}

struct FrontendNodeIds {
    offset: u64,
    last: u64,
}

impl FrontendNodeIds {
    fn reserve(&mut self, encoded: u64) -> Result<(), String> {
        if encoded > i32::MAX as u64 {
            return Err("CDP frontend node ID space exhausted".into());
        }
        self.last = self.last.max(encoded);
        Ok(())
    }

    fn encode(&mut self, id: &mut Value) -> Result<(), String> {
        let Some(raw) = id.as_u64() else { return Ok(()); };
        let encoded = raw + self.offset;
        self.reserve(encoded)?;
        if self.offset != 0 { *id = Value::from(encoded); }
        Ok(())
    }

    fn encode_tree(&mut self, root: &mut Value) -> Result<(), String> {
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            // A child frame's backend IDs are negative and its frontend
            // nodeId is zero, the sentinel for an unpublished frontend node.
            if node["backendNodeId"].as_u64().is_some() {
                self.encode(&mut node["nodeId"])?;
            }
            if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
                pending.extend(children.iter_mut());
            }
        }
        Ok(())
    }
}

impl DomSession {
    pub(crate) fn document_replaced(&mut self) {
        self.searches.clear();
        if let Some(ids) = self.frontend_ids.as_mut() {
            // A client may still be applying documentUpdated while its next
            // query is in flight. Its old node IDs must never match new ones.
            ids.offset = ids.last + 1;
            ids.last = ids.offset;
        }
    }
}

fn enable(ctx: &mut CdpContext, session_id: &Option<String>) -> Result<(), String> {
    let page_id = session_id.as_ref().and_then(|sid| ctx.sessions.get(sid)).ok_or("No page")?;
    ctx.dom_sessions.entry(session_id.clone()).or_insert_with(|| DomSession {
        page_id: page_id.clone(),
        searches: HashMap::new(),
        frontend_ids: None,
    });
    Ok(())
}

fn search(dom: &DomTree, query: &str) -> Vec<NodeId> {
    // CSS is the common chromedp path. Fall back to plain text in the light DOM.
    if let Ok(ids) = dom.query_selector_all(query) {
        if !ids.is_empty() { return ids; }
    }
    let needle = query.to_lowercase();
    let contains = |text: &str| {
        if text.is_ascii() && !text.bytes().any(|byte| byte.is_ascii_uppercase()) {
            text.contains(&needle)
        } else {
            text.to_lowercase().contains(&needle)
        }
    };
    dom.descendants_iter(dom.document()).filter(|&id| {
        dom.borrow_node(id).is_some_and(|node| match &node.data {
            NodeData::Text { contents } | NodeData::Comment { contents } => contains(contents),
            NodeData::Element { name, attrs, .. } => contains(name.local.as_ref())
                || attrs.iter().any(|a| contains(a.name.local.as_ref()) || contains(&a.value)),
            _ => false,
        })
    }).collect()
}

pub(crate) struct DomDocument {
    pub page_id: String,
    children_sent: HashMap<NodeId, bool>,
    // The offset is constant for a published document. Track only the largest
    // frontend ID in this response and its setChildNodes events. All bookkeeping
    // inside the agent uses the original, unshifted NodeId.
    offset: u64,
    highest_published: u64,
}

fn node_id_param(params: &Value) -> Result<NodeId, String> {
    params["nodeId"].as_u64().and_then(|id| u32::try_from(id).ok())
        .map(NodeId::new).ok_or_else(|| "valid nodeId required".into())
}

// CDP DOM.querySelector* searches descendants of the requested node, not the
// whole document. Keep the historic omitted/zero nodeId fallback for clients
// that have not requested a DOM document yet.
fn query_root(dom: &DomTree, params: &Value) -> Result<NodeId, String> {
    let Some(raw) = params.get("nodeId") else { return Ok(dom.document()) };
    if raw.as_u64() == Some(0) { return Ok(dom.document()); }
    let id = raw.as_u64().and_then(|id| u32::try_from(id).ok())
        .map(NodeId::new).ok_or("Invalid nodeId")?;
    if dom.get_node(id).is_none() { return Err("No node with given id found".into()); }
    Ok(id)
}

fn annotate_frame_owners(page: &Page, parent_frame_id: u32, root: &mut Value) {
    let Some(js) = page.js.as_ref() else { return };
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if matches!(node["localName"].as_str(), Some("iframe" | "frame")) {
            if let Some(frame) = node["backendNodeId"].as_u64()
                .and_then(|id| u32::try_from(id).ok())
                .and_then(|id| js.child_frame_for_node(parent_frame_id, NodeId::new(id)))
            {
                node["frameId"] = json!(super::page::child_frame_id(&page.frame_id, frame));
                if parent_frame_id != 0 {
                    if let Some(id) = js.cdp_nested_frame_owner_id(frame) {
                        node["backendNodeId"] = json!(id);
                        node["nodeId"] = json!(0);
                    } else {
                        tracing::error!(frame, "Could not allocate a nested frame owner backend id");
                    }
                }
            }
        }
        // Never hand a client a child-local index as a main-document id.
        // Nested iframe owners above already have their own negative ids.
        if parent_frame_id != 0 {
            if let Some(raw) = node["backendNodeId"].as_u64().and_then(|id| u32::try_from(id).ok()) {
                node["backendNodeId"] = json!(js.cdp_frame_node_id(parent_frame_id, NodeId::new(raw)));
                node["nodeId"] = json!(0);
            }
        }
        if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
            pending.extend(children.iter_mut());
        }
    }
}

fn child_list_event(page: &Page, dom: &DomTree, state: &mut DomDocument, parent: NodeId,
    children: Vec<NodeId>, depth: u32, session_id: &Option<String>) -> CdpEvent {
    let nodes = children.into_iter()
        .map(|child| serialize_tree(dom, child, depth - 1, 0, Some((page, &mut *state))))
        .collect();
    state.children_sent.insert(parent, true);
    CdpEvent {
        method: "DOM.setChildNodes".into(),
        params: Value::Object(serde_json::Map::from_iter([
            ("parentId".into(), Value::from(state.offset + u64::from(parent.raw()))),
            ("nodes".into(), Value::Array(nodes)),
        ])),
        session_id: session_id.clone(),
    }
}

fn push_children(page: &Page, dom: &DomTree, state: &mut DomDocument, node: NodeId, depth: u32,
    session_id: &Option<String>, events: &mut Vec<CdpEvent>) {
    let mut pending = vec![(node, depth.min(MAX_SERIALIZE_DEPTH))];
    while let Some((parent, depth)) = pending.pop() {
        let Some(sent) = state.children_sent.get(&parent).copied() else { continue };
        if !sent {
            events.push(child_list_event(page, dom, state, parent, dom.children(parent), depth, session_id));
        } else if depth > 1 {
            pending.extend(dom.children(parent).into_iter().rev().map(|child| (child, depth - 1)));
        }
    }
}

fn push_node(ctx: &mut CdpContext, session_id: &Option<String>, node: NodeId,
    allow_unpublished: bool) -> Result<u32, String> {
    push_nodes(ctx, session_id, &[node], allow_unpublished)
}

// Resolve a result range against one document and retain a single event buffer.
// The published child list of a shared ancestor is sent at most once.
fn push_nodes(ctx: &mut CdpContext, session_id: &Option<String>, nodes: &[NodeId],
    allow_unpublished: bool) -> Result<u32, String> {
    let Some(mut state) = ctx.dom_documents.remove(session_id) else { return Ok(0) };
    let mut events = Vec::new();
    let result = ctx.get_session_page(session_id).and_then(|page| page.with_dom(|dom| {
        // An implicit search publication may carry several levels in one
        // setChildNodes. Only fold a layer when every sibling would have its
        // own child list published by this same result range.
        let parents = (nodes.len() > 1).then(|| {
            nodes.iter().filter_map(|&id| dom.borrow_node(id)?.parent)
                .collect::<std::collections::HashSet<_>>()
        });
        for &node in nodes {
            if dom.borrow_node(node).is_none() { return Err("No node with given id found".into()); }
            if state.children_sent.contains_key(&node) { continue; }
            let path = dom.ancestors(node);
            if path.last().copied() != Some(dom.document()) {
                if allow_unpublished { return Ok(0); }
                return Err("Node is outside the requested light-DOM document".into());
            }
            for parent in path.into_iter().rev() {
                if state.children_sent.get(&parent) == Some(&false) {
                    let children = dom.children(parent);
                    let fold = parents.as_ref().is_some_and(|targets| {
                        children.len() > 1 && children.len() <= targets.len()
                            && children.iter().all(|child| targets.contains(child))
                    });
                    let depth = if fold { 2 } else { 1 };
                    events.push(child_list_event(page, dom, &mut state, parent, children, depth, session_id));
                }
            }
            if !state.children_sent.contains_key(&node) {
                if allow_unpublished { return Ok(0); }
                return Err("Node requires DOM mutation events; request the document again".into());
            }
        }
        Ok(nodes.first().map_or(0, |id| id.raw()))
    })).unwrap_or_else(|| Err("No DOM loaded".into()));
    ctx.dom_documents.insert(session_id.clone(), state);
    ctx.pending_events.extend(events);
    result
}

fn frame_backend_id(params: &Value) -> Option<i32> {
    if params["nodeId"].as_u64().is_some() { return None; }
    i32::try_from(params["backendNodeId"].as_i64()?).ok().filter(|id| *id < 0)
}

fn with_frame_node<R>(page: &Page, owner_id: i32,
    inspect: impl FnOnce(&DomTree, u32, NodeId) -> R) -> Result<R, String> {
    page.js.as_ref().and_then(|js| js.with_cdp_frame_node(owner_id, inspect))
        .ok_or_else(|| "Could not find node with given id".into())
}

fn resolve_node_object(page: &mut Page, node_id: NodeId, frame_id: Option<u32>,
    context_id: i64) -> Result<Value, String> {
    let js_code = format!("globalThis.__obscura_wrapNode({})", node_id.raw());
    let js = page.js.as_mut().ok_or("No JS runtime")?;
    js.set_cdp_context_id(context_id);
    let info = if frame_id.is_some() {
        match js.start_cdp_evaluation_in_frame(frame_id, &js_code, false, false)? {
            CdpEvaluation::Complete(info) => info,
            CdpEvaluation::Pending(_) => return Err("DOM node resolution did not complete".into()),
        }
    } else {
        js.store_object_with_meta(&js_code)?
    };
    if info.thrown { return Err("Could not resolve node to a remote object".into()); }
    let object_id = info.object_id.ok_or("Could not resolve node to a remote object")?;
    Ok(json!({
        "object": {
            "type": "object",
            "subtype": "node",
            "className": if info.class_name.is_empty() { "HTMLElement".to_string() } else { info.class_name },
            "description": info.description,
            "objectId": object_id,
        }
    }))
}

/// Resolve a DOM `nodeId` from CDP params. Honors `nodeId`, `backendNodeId`,
/// and `objectId` in that order. Playwright commonly passes only `objectId`
/// (returned by a prior `DOM.resolveNode`); without this fallback those
/// requests silently default to node 0 and click the wrong element.
fn resolve_node_id(page: &mut Page, params: &Value) -> Result<u64, String> {
    if let Some(nid) = params.get("nodeId").and_then(|v| v.as_u64()) {
        return Ok(nid);
    }
    if let Some(nid) = params.get("backendNodeId").and_then(|v| v.as_u64()) {
        return Ok(nid);
    }
    if let Some(oid) = params.get("objectId").and_then(|v| v.as_str()) {
        let code = format!(
            "(function() {{ var o = globalThis.__obscura_objects && globalThis.__obscura_objects[{}]; \
             return (o && typeof o._nid === 'number') ? o._nid : -1; }})()",
            crate::util::object_id_literal(oid)
        );
        let result = page.evaluate(&code);
        let nid = result.as_f64().map(|n| n as i64).unwrap_or(-1);
        if nid < 0 {
            return Err(format!("objectId {oid} could not be resolved to a node"));
        }
        return Ok(nid as u64);
    }
    Err("nodeId, backendNodeId, or objectId required".to_string())
}

async fn run_file_input_command(page: &mut Page, function: &str, object_id: Option<&str>,
    specs: Value, validate_only: bool) -> Result<(), String> {
    let specs = serde_json::to_string(&specs).map_err(|error| error.to_string())?;
    let command = format!("function() {{ return ({function}).call(this, {specs}, {validate_only}); }}");
    let result = page.call_function_on_for_cdp_with_timeout(&command, object_id,
        &[], true, false, 30_000).await?;
    if result.thrown {
        return Err(format!("Could not set input files: {}", result.description));
    }
    match result.value.as_ref().and_then(Value::as_str) {
        Some("ok") => Ok(()),
        Some("missing") => Err("Could not find node with given id".into()),
        Some("invalid") => Err("Node is not a file input element".into()),
        _ => Err("Could not set files on the input element".into()),
    }
}

/// Standard base64 (with padding). Used to ferry file bytes to the JS layer for
/// DOM.setFileInputFiles without pulling in a dependency.
fn encode_base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { T[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// Best-effort MIME type from a file extension, for the File objects created by
/// DOM.setFileInputFiles. Defaults to application/octet-stream.
fn guess_mime(path: &str) -> &'static str {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "xml" => "application/xml",
        "csv" => "text/csv",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => "application/octet-stream",
    }
}

pub async fn handle(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    let offset = ctx.dom_sessions.get(session_id)
        .and_then(|session| session.frontend_ids.as_ref()).map_or(0, |ids| ids.offset);
    let decoded;
    let id = params["nodeId"].as_u64().filter(|&id| {
        offset != 0 && (id != 0 || !matches!(method, "querySelector" | "querySelectorAll"))
    });
    let params = if let Some(id) = id {
        let raw = id.checked_sub(offset).ok_or("No node with given id found")?;
        decoded = {
            let mut params = params.clone();
            params["nodeId"] = json!(raw);
            params
        };
        &decoded
    } else {
        params
    };

    let result = handle_native(method, params, ctx, session_id).await;
    let document = ctx.dom_documents.get_mut(session_id);
    let has_document = document.is_some();
    let Some(session) = ctx.dom_sessions.get_mut(session_id) else { return result };
    // Search and query results can precede the first getDocument. Reserve
    // their IDs as soon as they become visible, even without a published root.
    if session.frontend_ids.is_none() && !matches!(method,
        "getDocument" | "describeNode" | "getSearchResults" | "querySelectorAll" |
        "getFrameOwner" | "getNodeForLocation" | "querySelector" | "requestNode")
    {
        return result;
    }
    let ids = session.frontend_ids.get_or_insert(FrontendNodeIds { offset: 0, last: 0 });

    // Main-document serialization emits frontend IDs directly, including
    // setChildNodes. describeNode also handles child-local backends, so its
    // separate frame translation and unpublished-zero handling stay intact.
    if let Some(document) = document {
        ids.reserve(std::mem::take(&mut document.highest_published))?;
    }

    let mut result = result?;
    match method {
        "describeNode" => ids.encode_tree(&mut result["node"])?,
        "getSearchResults" | "querySelectorAll" => {
            if let Some(nodes) = result["nodeIds"].as_array_mut() {
                for node in nodes {
                    ids.encode(node)?;
                }
            }
        }
        "getFrameOwner" | "getNodeForLocation" | "querySelector" | "requestNode" => {
            if let Some(id) = result.get_mut("nodeId") {
                // A successful requestNode for the main document has raw ID
                // zero. Without a published root it is the protocol sentinel.
                if id.as_u64() != Some(0) || (method == "requestNode" && has_document) {
                    ids.encode(id)?;
                }
            }
        }
        _ => {}
    }

    Ok(result)
}

async fn handle_native(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    match method {
        "enable" => {
            enable(ctx, session_id)?;
            Ok(json!({}))
        }
        "disable" => {
            ctx.dom_sessions.remove(session_id);
            ctx.dom_documents.remove(session_id);
            Ok(json!({}))
        }
        "getDocument" => {
            let page = ctx.get_session_page(session_id).ok_or("No page")?;
            let depth = params.get("depth").and_then(|v| v.as_i64()).unwrap_or(2);
            let mut state = DomDocument {
                page_id: page.id.clone(),
                children_sent: HashMap::new(),
                offset: ctx.dom_sessions.get(session_id)
                    .and_then(|session| session.frontend_ids.as_ref()).map_or(0, |ids| ids.offset),
                highest_published: 0,
            };
            let root = page.with_dom(|dom| {
                serialize_tree(dom, dom.document(), depth as u32, 0, Some((page, &mut state)))
            }).ok_or("No DOM loaded")?;
            enable(ctx, session_id)?;
            ctx.dom_documents.insert(session_id.clone(), state);
            Ok(Value::Object(serde_json::Map::from_iter([("root".into(), root)])))
        }
        "performSearch" => {
            let query = params["query"].as_str().map(str::trim)
                .filter(|query| !query.is_empty()).ok_or("Non-empty query required")?;
            let session = ctx.dom_sessions.get(session_id).ok_or("DOM agent is not enabled")?;
            // Bound snapshots even when a client never discards its results.
            if session.searches.len() >= 64 { return Err("Too many active DOM searches".into()); }
            let page = ctx.get_session_page(session_id).ok_or("No page")?;
            let nodes = page.with_dom(|dom| search(dom, query)).ok_or("No DOM loaded")?;
            let count = nodes.len();
            if session.searches.values().map(Vec::len).sum::<usize>() + count > 1_000_000 {
                return Err("Too many active DOM search results".into());
            }
            let id = uuid::Uuid::new_v4().to_string();
            let session = ctx.dom_sessions.get_mut(session_id).ok_or("DOM agent is not enabled")?;
            session.searches.insert(id.clone(), nodes);
            Ok(json!({"searchId":id,"resultCount":count}))
        }
        "getSearchResults" => {
            let id = params["searchId"].as_str().ok_or("searchId required")?;
            let nodes = ctx.dom_sessions.get(session_id).and_then(|s| s.searches.get(id))
                .ok_or("No search with given id found")?;
            let index = |key: &str| params[key].as_u64().and_then(|v| usize::try_from(v).ok())
                .ok_or("Invalid search result range");
            let (from, to) = (index("fromIndex")?, index("toIndex")?);
            if from >= to || to > nodes.len() { return Err("Invalid search result range".into()); }
            let nodes = nodes[from..to].to_vec();
            if ctx.dom_documents.contains_key(session_id) {
                // Publish paths before returning IDs so clients can read node attributes.
                push_nodes(ctx, session_id, &nodes, false)?;
            }
            let values = nodes.into_iter().map(|id| Value::from(id.raw())).collect();
            Ok(Value::Object(serde_json::Map::from_iter([("nodeIds".into(), Value::Array(values))])))
        }
        "discardSearchResults" => {
            let id = params["searchId"].as_str().ok_or("searchId required")?;
            if let Some(session) = ctx.dom_sessions.get_mut(session_id) { session.searches.remove(id); }
            Ok(json!({}))
        }
        "getFrameOwner" => {
            const NOT_FOUND: &str = "Frame with the given id was not found.";
            let frame_id = params["frameId"].as_str().ok_or("frameId required")?;
            let page = ctx.get_session_page(session_id).ok_or("No page")?;
            if frame_id == page.frame_id {
                return Err("Frame with the given id does not belong to the target.".into());
            }
            let child = super::page::parse_child_frame_id(&page.frame_id, frame_id)
                .filter(|id| page.frames.iter().any(|frame| frame.frame_id() == *id))
                .ok_or(NOT_FOUND)?;
            let js = page.js.as_ref().ok_or(NOT_FOUND)?;
            let (parent, node) = js.frame_owner(child).ok_or(NOT_FOUND)?;
            if parent != 0 {
                let id = js.cdp_nested_frame_owner_id(child).ok_or("Could not allocate a frame owner backend id")?;
                return Ok(json!({"backendNodeId":id}));
            }
            let mut result = json!({"backendNodeId":node.raw()});
            let node_id = push_node(ctx, session_id, node, true)?;
            if node_id != 0 { result["nodeId"] = json!(node_id); }
            Ok(result)
        }
        "getAttributes" => {
            let node_id = node_id_param(params)?;
            let page = ctx.get_session_page(session_id).ok_or("No page")?;
            let attributes = page.with_dom(|dom| {
                let node = dom.borrow_node(node_id).ok_or("No node with given id found")?;
                let attrs = node.attrs().ok_or("Node is not an Element")?;
                Ok::<_, &str>(attrs.iter().flat_map(|attr| [
                    Value::String(attr.qualified_name()), Value::String(attr.value.clone()),
                ]).collect())
            }).ok_or("No DOM loaded")?.map_err(str::to_string)?;
            Ok(Value::Object(serde_json::Map::from_iter([("attributes".into(), Value::Array(attributes))])))
        }
        "requestChildNodes" => {
            let node = node_id_param(params)?;
            let depth = match params.get("depth") {
                None => 1,
                Some(value) => match value.as_i64() {
                    Some(-1) => u32::MAX,
                    Some(value) if value > 0 => u32::try_from(value).unwrap_or(u32::MAX),
                    _ => return Err("depth must be positive or -1".into()),
                },
            };
            if params["pierce"].as_bool() == Some(true) {
                let page = ctx.get_session_page(session_id).ok_or("No page")?;
                let needs_piercing = page.with_dom(|dom| {
                    let mut pending = vec![(node, depth.min(MAX_SERIALIZE_DEPTH))];
                    while let Some((id, remaining)) = pending.pop() {
                        if dom.shadow_root(id).is_some() || dom.get_node(id).is_some_and(|node|
                            node.as_element().is_some_and(|name| name.ns.as_ref() == "http://www.w3.org/1999/xhtml"
                                && matches!(name.local.as_ref(), "iframe" | "frame"))) {
                            return true;
                        }
                        if remaining > 0 {
                            pending.extend(dom.children(id).into_iter().map(|child| (child, remaining - 1)));
                        }
                    }
                    false
                }).unwrap_or(false);
                if needs_piercing {
                    return Err("Piercing frame and shadow trees is not supported".into());
                }
            }
            if let Some(mut state) = ctx.dom_documents.remove(session_id) {
                let mut events = Vec::new();
                if let Some(page) = ctx.get_session_page(session_id) {
                    page.with_dom(|dom| push_children(page, dom, &mut state, node, depth, session_id, &mut events));
                }
                ctx.dom_documents.insert(session_id.clone(), state);
                ctx.pending_events.extend(events);
            }
            Ok(json!({}))
        }
        "requestNode" => {
            let oid = params["objectId"].as_str().ok_or("objectId required")?;
            let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
            let code = format!(
                "(function() {{ var o = globalThis.__obscura_objects && globalThis.__obscura_objects[{}]; \
                 return o instanceof Node && (o === document || o.ownerDocument === document) ? o._nid : -1; }})()",
                crate::util::object_id_literal(oid)
            );
            let id = page.evaluate(&code).as_f64().filter(|id|
                id.is_finite() && *id >= 0.0 && *id <= u32::MAX as f64 && id.fract() == 0.0)
                .ok_or("Object id does not reference a Node in this document")? as u32;
            Ok(json!({"nodeId":push_node(ctx, session_id, NodeId::new(id), false)?}))
        }
        "getNodeForLocation" => {
            let x = params["x"].as_i64().ok_or("integer x required")?;
            let y = params["y"].as_i64().ok_or("integer y required")?;
            if params["ignorePointerEventsNone"].as_bool() == Some(true) {
                return Err("Ignoring pointer-events in hit testing is not supported".into());
            }
            let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
            let frame = page.frame_id.clone();
            let id = page.evaluate(&format!(
                "(function() {{ var node = document.elementFromPoint({x},{y}); return node ? node._nid : -1; }})()"
            )).as_f64().filter(|id| *id >= 0.0 && *id <= u32::MAX as f64)
                .ok_or("No node found at given location")? as u32;
            let mut result = json!({"backendNodeId":id,"frameId":frame});
            if ctx.dom_documents.contains_key(session_id) {
                result["nodeId"] = json!(push_node(ctx, session_id, NodeId::new(id), false)?);
            }
            Ok(result)
        }
        "querySelector" => {
            let page = ctx.get_session_page(session_id).ok_or("No page")?;
            let selector = params.get("selector").and_then(|v| v.as_str()).ok_or("selector required")?;
            let result = page.with_dom(|dom| {
                dom.query_selector_from(query_root(dom, params)?, selector)
            }).ok_or("No DOM loaded")??;
            Ok(json!({ "nodeId": result.map(|id| id.index()).unwrap_or(0) }))
        }
        "querySelectorAll" => {
            let page = ctx.get_session_page(session_id).ok_or("No page")?;
            let selector = params.get("selector").and_then(|v| v.as_str()).ok_or("selector required")?;
            let ids = page.with_dom(|dom| {
                dom.query_selector_all_from(query_root(dom, params)?, selector)
            }).ok_or("No DOM loaded")??;
            Ok(json!({ "nodeIds": ids.iter().map(|id| id.index()).collect::<Vec<_>>() }))
        }
        "getOuterHTML" => {
            // go-rod asks for the HTML of an element handle it already holds and
            // sends `objectId` only (rod/element.go DOMGetOuterHTML). Chromium
            // accepts all three identifiers here; accepting nodeId alone made
            // every rod page.HTML() fail with "nodeId required".
            let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
            if let Some(id) = frame_backend_id(params) {
                let html = with_frame_node(page, id, |dom, _, node| dom.outer_html(node))?;
                return Ok(json!({"outerHTML":html}));
            }
            if params["nodeId"].as_u64().is_none() && params["backendNodeId"].as_u64().is_none() {
                if let Some(object_id) = params["objectId"].as_str() {
                    let html = page.js.as_mut().ok_or("No JS runtime")?
                        .with_remote_dom_node(object_id, |dom, node_id, _, _, _| dom.outer_html(node_id))?;
                    return Ok(json!({"outerHTML":html}));
                }
            }
            let node_id = resolve_node_id(page, params)?;
            let html = page.with_dom(|dom| {
                dom.outer_html(NodeId::new(node_id as u32))
            }).unwrap_or_default();
            Ok(json!({ "outerHTML": html }))
        }
        "describeNode" => {
            let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
            let depth = params.get("depth").and_then(|v| v.as_i64()).unwrap_or(0);
            if let Some(id) = frame_backend_id(params) {
                let (mut node, parent) = with_frame_node(page, id, |dom, parent, node|
                    (serialize_node(dom, node, depth as u32, 0), parent))?;
                annotate_frame_owners(page, parent, &mut node);
                node["backendNodeId"] = json!(id);
                node["nodeId"] = json!(0);
                return Ok(Value::Object(serde_json::Map::from_iter([("node".into(), node)])));
            }
            if params["nodeId"].as_u64().is_none() && params["backendNodeId"].as_u64().is_none() {
                if let Some(object_id) = params["objectId"].as_str() {
                    let page_frame_id = page.frame_id.clone();
                    let (mut node, owner_frame_id) = page.js.as_mut().ok_or("No JS runtime")?
                        .with_remote_dom_node(object_id, |dom, node_id, frame_id, url, base| {
                            let mut node = serialize_node(dom, node_id, depth as u32, 0);
                            let document_element = dom.children(dom.document()).into_iter().find(|id| {
                                dom.with_node(*id, |node| matches!(node.data, NodeData::Element { .. }))
                                    == Some(true)
                            }).map(|id| id.index() as u64);
                            let protocol_frame = if frame_id == 0 { page_frame_id.clone() }
                                else { super::page::child_frame_id(&page_frame_id, frame_id) };
                            let mut pending = vec![&mut node];
                            while let Some(node) = pending.pop() {
                                if node["nodeType"] == 9 {
                                    node["documentURL"] = json!(url);
                                    node["baseURL"] = json!(base);
                                }
                                if document_element.is_some() && node["backendNodeId"].as_u64() == document_element {
                                    node["frameId"] = json!(protocol_frame);
                                }
                                if let Some(children) = node["children"].as_array_mut() {
                                    pending.extend(children.iter_mut());
                                }
                            }
                            (node, frame_id)
                        })?;
                    annotate_frame_owners(page, owner_frame_id, &mut node);
                    return Ok(Value::Object(serde_json::Map::from_iter([("node".into(), node)])));
                }
            }

            let node_id = if let Some(nid) = params.get("nodeId").and_then(|v| v.as_u64())
                .or_else(|| params.get("backendNodeId").and_then(|v| v.as_u64()))
            {
                nid
            } else if let Some(oid) = params.get("objectId").and_then(|v| v.as_str()) {
                let code = format!(
                    "(function() {{ var o = globalThis.__obscura_objects[{}]; if (!o) return -1; return (typeof o._nid === 'number') ? o._nid : -1; }})()",
                    crate::util::object_id_literal(oid)
                );
                let result = page.evaluate(&code);
                // JS returns -1 for an unresolvable object; `-1.0 as u64` would
                // saturate to 0 (the document root), so check before casting.
                let nid = result.as_f64().map(|n| n as i64).unwrap_or(-1);
                if nid < 0 {
                    return Err(format!("objectId {oid} could not be resolved to a node"));
                }
                nid as u64
            } else {
                return Err("nodeId or objectId required".to_string());
            };

            let mut node = page.with_dom(|dom| {
                serialize_node(dom, NodeId::new(node_id as u32), depth as u32, 0)
            }).unwrap_or(json!(null));
            annotate_frame_owners(page, 0, &mut node);
            Ok(json!({ "node": node }))
        }
        "resolveNode" => {
            let (frame_id, context_id) = super::runtime::validate_context(
                params, "executionContextId", ctx, session_id, "resolveNode",
            )?;
            if let Some(id) = frame_backend_id(params) {
                let page = ctx.get_session_page(session_id).ok_or("No page")?;
                let (parent, node) = with_frame_node(page, id, |_, parent, node| (parent, node))?;
                let context_id = if frame_id == Some(parent) {
                    context_id
                } else if params.get("executionContextId").is_none() && params.get("uniqueContextId").is_none() {
                    ctx.default_context_id_for_frame(&page.id, &super::page::child_frame_id(&page.frame_id, parent))
                        .ok_or("Cannot find parent execution context")?
                } else {
                    return Err("Node does not belong to the requested execution context".into());
                };
                let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
                return resolve_node_object(page, node, Some(parent), context_id);
            }
            // DOM backend ids currently name the main document. A frame has
            // its own arena, where the same numeric id can name another node.
            // Keep the existing main-document wrapper and report its real owner.
            let context_id = if frame_id.is_some() {
                ctx.get_session_page(session_id).and_then(|page| ctx.default_context_id(&page.id))
                    .ok_or("Cannot find main execution context")?
            } else { context_id };
            let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
            let node_id = if let Some(nid) = params.get("nodeId").and_then(|v| v.as_u64())
                .or_else(|| params.get("backendNodeId").and_then(|v| v.as_u64()))
            {
                nid
            } else if let Some(oid) = params.get("objectId").and_then(|v| v.as_str()) {
                let code = format!(
                    "(function() {{ var o = globalThis.__obscura_objects[{}]; return (o && typeof o._nid === 'number') ? o._nid : -1; }})()",
                    crate::util::object_id_literal(oid)
                );
                let result = page.evaluate(&code);
                // JS returns -1 for an unresolvable object; `-1.0 as u64` would
                // saturate to 0 (the document root), so check before casting.
                let nid = result.as_f64().map(|n| n as i64).unwrap_or(-1);
                if nid < 0 {
                    return Err(format!("objectId {oid} could not be resolved to a node"));
                }
                nid as u64
            } else {
                return Err("nodeId or objectId required".to_string());
            };
            let node = u32::try_from(node_id).ok().map(NodeId::new)
                .filter(|&node| page.with_dom(|dom| dom.with_node(node, |_| ()).is_some()) == Some(true))
                .ok_or("Could not find node with given id")?;
            resolve_node_object(page, node, None, context_id)
        }
        "setAttributeValue" => Ok(json!({})),
        "removeNode" => Ok(json!({})),
        "focus" => {
            // No layout engine, but obscura's JS focus() sets document.activeElement,
            // which Input.dispatchKeyEvent targets. CDP clients (browser-use) focus an
            // input via DOM.focus before typing; without this their keystrokes land on
            // nothing and the field stays empty.
            let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
            let node_id = resolve_node_id(page, params)?;
            let code = format!(
                "(function() {{ var el = globalThis._wrap && globalThis._wrap({0}); \
                 if (el && typeof el.focus === 'function') {{ el.focus(); return true; }} return false; }})()",
                node_id
            );
            let _ = page.evaluate(&code);
            Ok(json!({}))
        }
        "scrollIntoViewIfNeeded" => {
            let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
            let node_id = resolve_node_id(page, params)?;
            // Share the DOM shim's nested-scrollport handling. Fully visible
            // boxes stay put; clipped boxes are centered only where needed.
            let code = format!(
                "(function() {{ var el = globalThis._wrap && globalThis._wrap({0}); \
                 if (!el || typeof el.scrollIntoViewIfNeeded !== 'function') return false; \
                 el.scrollIntoViewIfNeeded(); return true; }})()",
                node_id
            );
            let did_scroll = page.evaluate(&code).as_bool().unwrap_or(false);
            if !did_scroll {
                return Err(format!(
                    "node {node_id} could not be resolved to a scrollable element"
                ));
            }
            Ok(json!({}))
        }
        "setFileInputFiles" => {
            // Puppeteer's ElementHandle.uploadFile / Playwright's setInputFiles
            // drive an <input type=file> through this CDP call (issue #359). Read
            // each local file, then hand its bytes (base64) to the JS layer, which
            // builds real File objects and fires input+change like a real
            // selection so page code can read/upload them.
            let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
            // setFileInputFiles reads local files and hands their bytes to page
            // JS. Anyone who can reach the CDP port (default localhost, but
            // Docker images bind 0.0.0.0) could otherwise read any file the
            // process can read — the same threat as Page.navigate to file://, so
            // it honours the same opt-in and is off by default.
            if !page.context.allow_file_access {
                return Err("DOM.setFileInputFiles is disabled. Restart with `obscura serve --allow-file-access` to enable local file uploads.".to_string());
            }
            let files = params.get("files").and_then(Value::as_array)
                .ok_or("DOM.setFileInputFiles requires a files array")?;
            let paths: Vec<&str> = files.iter().map(|file| file.as_str()
                .ok_or_else(|| "DOM.setFileInputFiles requires string file paths".to_string()))
                .collect::<Result<_, _>>()?;
            // Keep remote handles intact: a child-frame node's numeric id
            // belongs to its own DOM, not the page's root DOM.
            let (object_id, receiver) = if params.get("nodeId").is_some()
                || params.get("backendNodeId").is_some() {
                let node_id = params.get("nodeId").or_else(|| params.get("backendNodeId"))
                    .and_then(Value::as_u64).ok_or("valid nodeId or backendNodeId required")?;
                let exists = u32::try_from(node_id).ok().and_then(|id| {
                    page.with_dom(|dom| dom.get_node(NodeId::new(id)).is_some())
                }).unwrap_or(false);
                if !exists { return Err("Could not find node with given id".into()); }
                (None, format!("globalThis._wrap({node_id})"))
            } else {
                let object_id = params.get("objectId").and_then(Value::as_str)
                    .ok_or("nodeId, backendNodeId, or objectId required")?;
                (Some(object_id), "this".to_string())
            };
            let function = format!(
                "function(specs, validateOnly) {{\
                    var el = {receiver};\
                    if (!el || !el.nodeType) return 'missing';\
                    var owner = el.ownerDocument && el.ownerDocument.defaultView || globalThis;\
                    if (typeof owner.__obscura_setInputFiles !== 'function')\
                        throw new Error('File input helper unavailable');\
                    return owner.__obscura_setInputFiles(el, specs, validateOnly) === true\
                        ? 'ok' : (validateOnly ? 'invalid' : 'failed');\
                }}"
            );
            run_file_input_command(page, &function, object_id, json!([]), true).await?;

            let mut specs = Vec::with_capacity(paths.len());
            for p in &paths {
                let bytes = std::fs::read(p)
                    .map_err(|e| format!("setFileInputFiles: cannot read '{}': {}", p, e))?;
                let name = std::path::Path::new(p)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file")
                    .to_string();
                specs.push(json!({ "name": name, "type": guess_mime(p), "b64": encode_base64(&bytes) }));
            }

            run_file_input_command(page, &function, object_id, json!(specs), false).await?;
            Ok(json!({}))
        }
        "getBoxModel" => {
            let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
            // A node that cannot be resolved, or whose box cannot be measured,
            // is a protocol error in Chrome ("Could not compute box model.").
            // A silent placeholder quad instead sends clients clicking at a
            // phantom 100x20 box at the viewport origin (#807).
            let node_id = resolve_node_id(page, params)
                .map_err(|_| "Could not compute box model.".to_string())?;
            let code = format!(
                "(function() {{\
                    var el = globalThis._wrap && globalThis._wrap({0});\
                    if (!el || typeof el.getBoundingClientRect !== 'function') return null;\
                    var r = el.getBoundingClientRect();\
                    return [r.left, r.top, r.right, r.top, r.right, r.bottom, r.left, r.bottom,\
                            r.width, r.height];\
                }})()",
                node_id
            );
            let val = page.evaluate(&code);
            let (quad, w, h) = if let Some(arr) = val.as_array() {
                let nums: Vec<f64> = arr.iter().filter_map(|v| v.as_f64()).collect();
                if nums.len() >= 10 {
                    let q: Vec<Value> = nums[..8].iter().map(|n| coord_value(*n)).collect();
                    (q, nums[8], nums[9])
                } else {
                    return Err("Could not compute box model.".to_string());
                }
            } else {
                return Err("Could not compute box model.".to_string());
            };
            Ok(json!({
                "model": {
                    "content": quad.clone(),
                    "padding": quad.clone(),
                    "border": quad.clone(),
                    "margin": quad,
                    "width": coord_value(w), "height": coord_value(h),
                }
            }))
        }
        "getContentQuads" => {
            let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
            // Chrome raises "Could not compute content quads." when the node
            // cannot be resolved or measured; a placeholder quad would send
            // clients clicking at a fake box (#807).
            let node_id = resolve_node_id(page, params)
                .map_err(|_| "Could not compute content quads.".to_string())?;
            let code = format!(
                "(function() {{\
                    var el = globalThis._wrap && globalThis._wrap({0});\
                    if (!el || typeof el.getBoundingClientRect !== 'function') return null;\
                    var r = el.getBoundingClientRect();\
                    return [r.left, r.top, r.right, r.top, r.right, r.bottom, r.left, r.bottom];\
                }})()",
                node_id
            );
            let val = page.evaluate(&code);
            let quad = if let Some(arr) = val.as_array() {
                let nums: Vec<f64> = arr.iter().filter_map(|v| v.as_f64()).collect();
                if nums.len() == 8 {
                    nums.iter().map(|n| coord_value(*n)).collect::<Vec<_>>()
                } else {
                    return Err("Could not compute content quads.".to_string());
                }
            } else {
                return Err("Could not compute content quads.".to_string());
            };
            Ok(json!({ "quads": [quad] }))
        }
        _ => Err(format!("Unknown DOM method: {}", method)),
    }
}

/// Serialize a CDP box-model coordinate the way Chrome does: an integral double
/// (e.g. `256.0`) becomes a JSON integer (`256`), while a genuinely fractional
/// value (`206.0390625`) stays a float. serde_json always writes an `f64` with a
/// decimal point, so `json!(256.0)` yields `256.0` — which strict CDP clients
/// (Hermes Agent) deserialize as `i64` and reject, breaking every click-by-
/// coordinate flow. Chrome only widens fractional coordinates, so mirroring that
/// keeps those clients working. (issue #576)
fn coord_value(n: f64) -> Value {
    // Collapse to an integer only when the value is exactly integral and fits an
    // i64 losslessly; NaN/inf and out-of-range doubles fall through unchanged.
    if n.is_finite() && n.fract() == 0.0 && n >= i64::MIN as f64 && n <= i64::MAX as f64 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

// Hard cap on how deep a getDocument/describeNode response may nest, independent
// of the requested `depth`. DOM.getDocument{depth:-1} arrives here as u32::MAX,
// which on a pathologically deep DOM (trivially scriptable, unbounded by
// html5ever) produces a Value nested that far. Even built without recursion,
// serde_json's own serialization and the Value's Drop recurse over that nesting
// and overflow the stack — on tokio's ~2 MiB worker stacks especially. Bounding
// the depth keeps the response safe to serialize and drop. Real DOMs are shallow
// (deep React trees are a few hundred), so this only truncates pathological
// nesting, which beats crashing the worker (AGENTS.md: "one page must never
// crash a worker"). Mirrors DOMSnapshot's MAX_NODES guard (issue #341).
//
// The number is sized for the ~2 MiB stack of a tokio worker thread (where the
// CDP processor runs, and where `#[test]` threads also run): each DOM level
// becomes two nested JSON containers (object -> "children" array -> object ...),
// so serde_json's recursive serialization and the Value's recursive Drop descend
// ~2x this depth. 256 keeps that a few hundred frames deep with wide margin,
// while still far exceeding any real page. Clients needing a deeper subtree
// re-request it with DOM.requestChildNodes / describeNode on a specific node.
const MAX_SERIALIZE_DEPTH: u32 = 256;

/// Build the CDP Node object for a single node (without its `children` array),
/// returning it together with that node's child ids. `None` for a missing node.
fn node_value(dom: &DomTree, node_id: NodeId, expand: bool,
    publication: &mut Option<(&Page, &mut DomDocument)>) -> Option<(Value, Vec<NodeId>)> {
    let node = dom.borrow_node(node_id)?;
    let children_ids = if node.first_child.is_some() { dom.children(node_id) } else { Vec::new() };
    let child_count = children_ids.len();
    let mut frontend = u64::from(node_id.raw());
    if let Some((_, document)) = publication.as_mut() {
        document.children_sent.insert(node_id, expand || child_count == 0);
        frontend += document.offset;
        document.highest_published = document.highest_published.max(frontend);
    }
    let mut result = json!({ "nodeId": frontend, "backendNodeId": node_id.raw(), "childNodeCount": child_count });

    match &node.data {
        NodeData::Document => {
            result["nodeType"] = json!(9); result["nodeName"] = json!("#document");
            result["localName"] = json!(""); result["nodeValue"] = json!("");
            result["documentURL"] = json!(""); result["baseURL"] = json!(""); result["xmlVersion"] = json!("");
        }
        NodeData::Doctype { name, public_id, system_id } => {
            result["nodeType"] = json!(10); result["nodeName"] = json!(name);
            result["localName"] = json!(""); result["nodeValue"] = json!("");
            result["publicId"] = json!(public_id); result["systemId"] = json!(system_id);
        }
        NodeData::Element { name, attrs, .. } => {
            result["nodeType"] = json!(1);
            if matches!(name.local.as_ref(), "iframe" | "frame") {
                if let Some((page, _)) = publication.as_ref() {
                    if let Some(frame) = page.js.as_ref().and_then(|js| js.child_frame_for_node(0, node_id)) {
                        result["frameId"] = Value::String(super::page::child_frame_id(&page.frame_id, frame));
                    }
                }
            }
            result["nodeName"] = Value::String(name.local.as_ref().to_ascii_uppercase());
            result["localName"] = json!(name.local.as_ref());
            result["nodeValue"] = json!("");
            result["attributes"] = Value::Array(attrs.iter()
                .flat_map(|a| [Value::String(a.qualified_name()), Value::String(a.value.clone())])
                .collect());
        }
        NodeData::Text { contents } => {
            result["nodeType"] = json!(3); result["nodeName"] = json!("#text");
            result["localName"] = json!(""); result["nodeValue"] = json!(contents);
        }
        NodeData::Comment { contents } => {
            result["nodeType"] = json!(8); result["nodeName"] = json!("#comment");
            result["localName"] = json!(""); result["nodeValue"] = json!(contents);
        }
        NodeData::ProcessingInstruction { target, data } => {
            result["nodeType"] = json!(7); result["nodeName"] = json!(target);
            result["localName"] = json!(""); result["nodeValue"] = json!(data);
        }
    }

    Some((result, children_ids))
}

/// Serialize a node and its descendants into the CDP Node tree, iteratively.
/// The requested `max_depth` is clamped to `current_depth + MAX_SERIALIZE_DEPTH`
/// so a `depth:-1` (u32::MAX) request on a very deep DOM cannot produce a Value
/// that overflows the stack when serde_json later serializes or drops it. An
/// explicit heap worklist keeps the builder itself off the call stack.
fn serialize_node(dom: &DomTree, node_id: NodeId, max_depth: u32, current_depth: u32) -> Value {
    serialize_tree(dom, node_id, max_depth, current_depth, None)
}

// Publish as the nodes are built. A wide result must not require separate
// walks over serialized JSON for frame owners, child state, and frontend IDs.
fn serialize_tree(dom: &DomTree, node_id: NodeId, max_depth: u32, current_depth: u32,
    mut publication: Option<(&Page, &mut DomDocument)>) -> Value {
    let max_depth = max_depth.min(current_depth.saturating_add(MAX_SERIALIZE_DEPTH));

    struct Frame {
        value: Value,
        children: Vec<NodeId>,
        next: usize,
        built: Vec<Value>,
        depth: u32,
        expand: bool,
    }

    let (root_value, root_children) = match node_value(dom, node_id, current_depth < max_depth, &mut publication) {
        Some(v) => v,
        None => return json!(null),
    };
    if current_depth >= max_depth || root_children.is_empty() {
        return root_value;
    }
    // One-level publications need no ancestor stack.
    if current_depth + 1 == max_depth {
        let mut value = root_value;
        value["children"] = Value::Array(root_children.into_iter().map(|child| {
            node_value(dom, child, false, &mut publication).map_or(Value::Null, |(value, _)| value)
        }).collect());
        return value;
    }
    let mut stack = vec![Frame {
        value: root_value,
        built: Vec::with_capacity(root_children.len()),
        children: root_children,
        next: 0,
        depth: current_depth,
        expand: true,
    }];

    loop {
        // Decide the next step without holding a borrow across a push.
        let next_child = {
            let top = stack.last_mut().expect("stack is non-empty in loop");
            if top.expand && top.next < top.children.len() {
                let cid = top.children[top.next];
                top.next += 1;
                Some(cid)
            } else {
                None
            }
        };

        match next_child {
            Some(cid) => {
                let child_depth = stack.last().unwrap().depth + 1;
                match node_value(dom, cid, child_depth < max_depth, &mut publication) {
                    Some((cval, cchildren)) => {
                        let cexpand = child_depth < max_depth && !cchildren.is_empty();
                        stack.push(Frame {
                            value: cval,
                            built: Vec::with_capacity(if cexpand { cchildren.len() } else { 0 }),
                            children: cchildren,
                            next: 0,
                            depth: child_depth,
                            expand: cexpand,
                        });
                    }
                    // Missing child: match the old recursive behavior of emitting null.
                    None => stack.last_mut().unwrap().built.push(json!(null)),
                }
            }
            None => {
                // This node's children are all built; finalize and fold into parent.
                let mut frame = stack.pop().unwrap();
                if !frame.built.is_empty() {
                    frame.value["children"] = Value::Array(frame.built);
                }
                match stack.last_mut() {
                    Some(parent) => parent.built.push(frame.value),
                    None => return frame.value,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::CdpContext;

    #[tokio::test(flavor = "current_thread")]
    async fn published_subtrees_match_full_document_after_navigation() {
        let mut ctx = CdpContext::new();
        let page = ctx.create_page();
        let session = Some(format!("{page}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page);
        crate::domains::page::handle("navigate", &json!({"url":"data:text/html,old"}),
            &mut ctx, &session).await.unwrap();
        handle("getDocument", &json!({"depth":-1}), &mut ctx, &session).await.unwrap();

        let next = json!({"url":"data:text/html,<main><a href='one'>one</a><a href='two'>two</a></main>"});
        crate::domains::page::handle("navigate", &next, &mut ctx, &session).await.unwrap();
        let root = handle("getDocument", &json!({"depth":0}), &mut ctx, &session).await.unwrap();
        let id = root["root"]["nodeId"].as_u64().unwrap();
        assert!(id > 0);
        assert!(root["root"]["children"].is_null());
        ctx.pending_events.clear();
        let request = json!({"nodeId":id,"depth":-1});
        for _ in 0..2 {
            handle("requestChildNodes", &request, &mut ctx, &session).await.unwrap();
        }
        assert_eq!(ctx.pending_events.len(), 1);
        let event = ctx.pending_events.pop().unwrap();
        assert_eq!(event.method, "DOM.setChildNodes");
        assert_eq!(event.params["parentId"], id);
        let mut pending: Vec<_> = event.params["nodes"].as_array().unwrap().iter().collect();
        let mut last = id;
        let mut links = Vec::new();
        while let Some(node) = pending.pop() {
            let frontend = node["nodeId"].as_u64().unwrap();
            assert_eq!(frontend, id + node["backendNodeId"].as_u64().unwrap());
            last = last.max(frontend);
            if node["localName"] == "a" { links.push(frontend); }
            if let Some(children) = node["children"].as_array() { pending.extend(children); }
        }
        links.reverse();
        assert_eq!(links.len(), 2);
        let search = handle("performSearch", &json!({"query":"a[href]"}), &mut ctx, &session).await.unwrap();
        let range = json!({"searchId":search["searchId"],"fromIndex":0,"toIndex":2});
        let results = handle("getSearchResults", &range, &mut ctx, &session).await.unwrap();
        assert_eq!(results["nodeIds"], json!(links));
        assert!(ctx.pending_events.is_empty(), "already-published links must not be resent");
        let doc = handle("getDocument", &json!({"depth":-1}), &mut ctx, &session).await.unwrap();
        assert_eq!(doc["root"]["children"], event.params["nodes"]);
        crate::domains::page::handle("navigate", &json!({"url":"data:text/html,third"}),
            &mut ctx, &session).await.unwrap();
        let third = handle("getDocument", &json!({}), &mut ctx, &session).await.unwrap();
        assert!(third["root"]["nodeId"].as_u64().unwrap() > last);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn chromedp_search_publishes_matching_nodes_after_first_navigation() {
        let mut ctx = CdpContext::new();
        let page = ctx.create_page();
        let session = Some(format!("{page}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page.clone());
        let other = Some("other".to_string());
        ctx.sessions.insert(other.clone().unwrap(), page);
        handle("enable", &json!({}), &mut ctx, &session).await.unwrap();
        let url = "data:text/html,<main><a href='one'>first</a><a href='two'>second</a></main>";
        crate::domains::page::handle("navigate", &json!({"url":url}), &mut ctx, &session).await.unwrap();
        let frame = ctx.pending_events.iter().position(|e| e.method == "Page.frameNavigated").unwrap();
        let updates: Vec<_> = ctx.pending_events.iter().enumerate()
            .filter(|(_, event)| event.method == "DOM.documentUpdated").collect();
        assert_eq!(updates.len(), 1);
        assert!(updates[0].0 > frame);
        assert_eq!(updates[0].1.session_id, session);
        handle("getDocument", &json!({}), &mut ctx, &session).await.unwrap();
        ctx.pending_events.clear();

        let search = handle("performSearch", &json!({"query":"a[href]"}), &mut ctx, &session).await.unwrap();
        assert_eq!(search["resultCount"], 2);
        let range = json!({"searchId":search["searchId"], "fromIndex":1, "toIndex":2});
        handle("enable", &json!({}), &mut ctx, &other).await.unwrap();
        assert!(handle("getSearchResults", &range, &mut ctx, &other).await.is_err());
        let invalid = json!({"searchId":search["searchId"], "fromIndex":0, "toIndex":3});
        assert!(handle("getSearchResults", &invalid, &mut ctx, &session).await.is_err());
        let results = handle("getSearchResults", &range, &mut ctx, &session).await.unwrap();
        assert_eq!(results["nodeIds"].as_array().unwrap().len(), 1);
        assert!(ctx.pending_events.iter().any(|event| event.method == "DOM.setChildNodes"
            && event.session_id == session && event.params["nodes"].as_array().unwrap().iter()
                .any(|node| node["nodeId"] == results["nodeIds"][0]
                    && node["attributes"] == json!(["href","two"]))));
        handle("discardSearchResults", &range, &mut ctx, &session).await.unwrap();
        assert!(handle("getSearchResults", &range, &mut ctx, &session).await.is_err());

        let text = handle("performSearch", &json!({"query":"FIRST"}), &mut ctx, &session).await.unwrap();
        assert_eq!(text["resultCount"], 1);
        handle("disable", &json!({}), &mut ctx, &other).await.unwrap();
        ctx.pending_events.clear();
        crate::domains::page::handle("navigate", &json!({"url":"data:text/html,new"}), &mut ctx, &session).await.unwrap();
        let stale = json!({"searchId":text["searchId"], "fromIndex":0, "toIndex":1});
        assert!(handle("getSearchResults", &stale, &mut ctx, &session).await.is_err());
        let mut updates = ctx.pending_events.iter().filter(|e| e.method == "DOM.documentUpdated");
        assert_eq!(updates.next().unwrap().session_id, session);
        assert!(updates.next().is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn search_folds_only_complete_sibling_ranges() {
        let mut ctx = CdpContext::new();
        let page = ctx.create_page();
        let session = Some(format!("{page}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page);
        let url = "data:text/html,<ul><li><a href='one'>first</a></li><li><a href='two'>second</a></li></ul>";
        crate::domains::page::handle("navigate", &json!({"url":url}), &mut ctx, &session).await.unwrap();
        for count in [1, 2] {
            handle("getDocument", &json!({"depth":3}), &mut ctx, &session).await.unwrap();
            ctx.pending_events.clear();
            let search = handle("performSearch", &json!({"query":"a[href]"}), &mut ctx, &session).await.unwrap();
            let range = json!({"searchId":search["searchId"],"fromIndex":0,"toIndex":count});
            let results = handle("getSearchResults", &range, &mut ctx, &session).await.unwrap();
            let events = &ctx.pending_events;
            let list = &events[0].params["nodes"];
            assert_eq!(list.as_array().unwrap().len(), 2);
            if count == 1 {
                assert_eq!(events.len(), 2);
                assert!(list[1]["children"].is_null());
                assert_eq!(events[1].params["nodes"][0]["nodeId"], results["nodeIds"][0]);
            } else {
                assert_eq!(events.len(), 1);
                assert_eq!(list[0]["children"][0]["nodeId"], results["nodeIds"][0]);
                assert_eq!(list[1]["children"][0]["nodeId"], results["nodeIds"][1]);
            }
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn overlapping_search_ranges_publish_only_missing_paths() {
        let mut ctx = CdpContext::new();
        let page = ctx.create_page();
        let session = Some(format!("{page}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page);
        let url = "data:text/html,<ul><li><a href='one'>first</a></li><li><a href='two'>second</a></li></ul>";
        crate::domains::page::handle("navigate", &json!({"url":url}), &mut ctx, &session).await.unwrap();
        handle("getDocument", &json!({"depth":3}), &mut ctx, &session).await.unwrap();
        ctx.pending_events.clear();
        let search = handle("performSearch", &json!({"query":"a[href]"}), &mut ctx, &session).await.unwrap();
        let range = |end: u32| json!({"searchId":search["searchId"],"fromIndex":0,"toIndex":end});
        let first = handle("getSearchResults", &range(1), &mut ctx, &session).await.unwrap();
        assert_eq!(ctx.pending_events.len(), 2);
        let second_parent = ctx.pending_events[0].params["nodes"][1]["nodeId"].clone();
        ctx.pending_events.clear();

        let both = handle("getSearchResults", &range(2), &mut ctx, &session).await.unwrap();
        assert_eq!(both["nodeIds"][0], first["nodeIds"][0]);
        assert_eq!(ctx.pending_events.len(), 1);
        let event = &ctx.pending_events[0];
        assert_eq!(event.params["parentId"], second_parent);
        let link = &event.params["nodes"][0];
        assert_eq!(link["nodeId"], both["nodeIds"][1]);
        assert_eq!(link["attributes"], json!(["href", "two"]));
        assert_eq!(link["childNodeCount"], 1);
        assert!(link.get("children").is_none());
        ctx.pending_events.clear();
        assert_eq!(handle("getSearchResults", &range(2), &mut ctx, &session).await.unwrap(), both);
        assert!(ctx.pending_events.is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn search_results_use_fresh_frontend_ids_before_the_next_document_request() {
        let mut ctx = CdpContext::new();
        let page = ctx.create_page();
        let session = Some(format!("{page}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page);
        let search = json!({"query":"a[href]"});

        crate::domains::page::handle("navigate", &json!({
            "url":"data:text/html,<main><a href='old'>first</a></main>"
        }), &mut ctx, &session).await.unwrap();
        handle("enable", &json!({}), &mut ctx, &session).await.unwrap();

        // Searches work before the client requests a document.
        let unpublished = handle("performSearch", &search, &mut ctx, &session).await.unwrap();
        assert_eq!(unpublished["resultCount"], 1);
        let unpublished_range = json!({"searchId":unpublished["searchId"], "fromIndex":0, "toIndex":1});
        let old_node = handle("getSearchResults", &unpublished_range, &mut ctx, &session)
            .await.unwrap()["nodeIds"][0].clone();

        crate::domains::page::handle("navigate", &json!({
            "url":"data:text/html,<main><a href='new'>first</a></main>"
        }), &mut ctx, &session).await.unwrap();
        ctx.pending_events.clear();

        // chromedp can start the search before it handles documentUpdated and
        // requests the new root. Its stale node cache must not satisfy it.
        let current = handle("performSearch", &search, &mut ctx, &session).await.unwrap();
        assert_eq!(current["resultCount"], 1);
        let current_range = json!({"searchId":current["searchId"], "fromIndex":0, "toIndex":1});
        let current_node = handle("getSearchResults", &current_range, &mut ctx, &session)
            .await.unwrap()["nodeIds"][0].clone();
        assert_ne!(current_node, old_node);
        assert!(handle("getAttributes", &json!({"nodeId":old_node}), &mut ctx, &session).await.is_err());

        let document = handle("getDocument", &json!({}), &mut ctx, &session).await.unwrap();
        let results = handle("getSearchResults", &current_range, &mut ctx, &session).await.unwrap();
        assert_eq!(results["nodeIds"], json!([current_node]));
        assert!(ctx.pending_events.iter().any(|event| event.method == "DOM.setChildNodes"
            && event.params["nodes"].as_array().unwrap().iter().any(|node|
                node["nodeId"] == current_node && node["attributes"] == json!(["href","new"]))));
        let query = handle("querySelector", &json!({
            "nodeId":document["root"]["nodeId"], "selector":"a[href]"
        }), &mut ctx, &session).await.unwrap();
        assert_eq!(query["nodeId"], current_node);
        let description = handle("describeNode", &json!({"nodeId":current_node}), &mut ctx, &session).await.unwrap();
        assert_eq!(description["node"]["nodeId"], current_node);
        assert_eq!(description["node"]["backendNodeId"], old_node);

        let root_id = &document["root"]["nodeId"];
        assert_ne!(root_id, &json!(0));
        let root = handle("resolveNode", &json!({"nodeId":root_id}), &mut ctx, &session).await.unwrap();
        let requested = handle("requestNode", &json!({"objectId":root["object"]["objectId"]}),
            &mut ctx, &session).await.unwrap();
        assert_eq!(&requested["nodeId"], root_id);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dom_node_tracking_is_released_on_navigation_detach_and_close() {
        let mut ctx = CdpContext::new();
        let page = ctx.create_page();
        let session = Some(format!("{page}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page.clone());
        crate::domains::page::handle("navigate", &json!({"url":"data:text/html,<p>first</p>"}),
            &mut ctx, &session).await.unwrap();
        handle("getDocument", &json!({"depth":-1}), &mut ctx, &session).await.unwrap();
        ctx.pending_events.clear();
        crate::domains::page::handle("navigate", &json!({"url":"data:text/html,<p>second</p>"}),
            &mut ctx, &session).await.unwrap();
        assert!(ctx.dom_documents.is_empty(), "navigation must release the old node cache");
        assert!(ctx.pending_events.iter().any(|event| event.method == "DOM.documentUpdated"
            && event.session_id == session));
        handle("getDocument", &json!({}), &mut ctx, &session).await.unwrap();
        crate::domains::target::handle("detachFromTarget", &json!({"sessionId":session}),
            &mut ctx, &None).await.unwrap();
        assert!(ctx.dom_documents.is_empty(), "detach must release session-owned nodes");
        assert!(ctx.dom_sessions.is_empty());
        let closing_session = Some("closing".to_string());
        ctx.sessions.insert(closing_session.clone().unwrap(), page.clone());
        handle("getDocument", &json!({}), &mut ctx, &closing_session).await.unwrap();
        assert_eq!(ctx.dom_documents.len(), 1);
        ctx.remove_page(&page);
        assert!(ctx.dom_documents.is_empty(), "close must release the target's node cache");
        assert!(ctx.dom_sessions.is_empty());
    }

    // The escaping this file used to own now lives in `util::object_id_literal`,
    // which is where its tests went with it: the three lookup sites here embed
    // the id as a JSON literal rather than splicing it into a single-quoted
    // string, so there is no per-domain escaping left to assert on.

    // A stale/invalid objectId resolves to -1 in JS. describeNode/resolveNode
    // must surface an error, not cast -1 to nodeId 0 (the document root) and
    // return the wrong node. See #917.
    #[tokio::test]
    async fn describe_node_errors_on_unresolvable_object_id() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some(format!("{page_id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page_id.clone());

        crate::domains::page::handle(
            "navigate",
            &json!({ "url": "data:text/html,<p>hi</p>", "waitUntil": "load" }),
            &mut ctx,
            &session,
        )
        .await
        .expect("navigate should succeed");

        let res = handle(
            "describeNode",
            &json!({ "objectId": "no-such-object" }),
            &mut ctx,
            &session,
        )
        .await;
        assert!(
            res.is_err(),
            "describeNode must error on an unresolvable objectId, got: {res:?}"
        );
    }

    #[tokio::test]
    async fn resolve_node_errors_on_unresolvable_object_id() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some(format!("{page_id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page_id.clone());

        crate::domains::page::handle(
            "navigate",
            &json!({ "url": "data:text/html,<p>hi</p>", "waitUntil": "load" }),
            &mut ctx,
            &session,
        )
        .await
        .expect("navigate should succeed");

        let res = handle(
            "resolveNode",
            &json!({ "objectId": "no-such-object" }),
            &mut ctx,
            &session,
        )
        .await;
        assert!(
            res.is_err(),
            "resolveNode must error on an unresolvable objectId, got: {res:?}"
        );
    }

    // #807: getBoxModel/getContentQuads used to answer an unresolvable or
    // unmeasurable node with a hardcoded 100x20 placeholder quad at (8,8)
    // (or a null result), instead of the protocol error Chrome raises. A
    // silent fake quad sends clients clicking at a phantom box and defeats
    // element-stability polling; a measured element must still report its
    // real layout box.
    #[tokio::test(flavor = "current_thread")]
    #[cfg(feature = "render")]
    async fn box_model_reports_protocol_errors_and_real_geometry() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some(format!("{page_id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page_id.clone());

        crate::domains::page::handle(
            "navigate",
            &json!({ "url": "data:text/html,<div id=d style='position:absolute;left:50px;top:40px;width:120px;height:30px'></div>", "waitUntil": "load" }),
            &mut ctx,
            &session,
        )
        .await
        .expect("navigate should succeed");

        let qs = handle("querySelector", &json!({ "selector": "#d" }), &mut ctx, &session)
            .await
            .expect("querySelector should succeed");
        let nid = qs["nodeId"].as_u64().expect("div nodeId");

        // A real element reports its own box, never the placeholder quad.
        let model = handle("getBoxModel", &json!({ "nodeId": nid }), &mut ctx, &session)
            .await
            .expect("getBoxModel on a laid-out element must succeed");
        let content = model["model"]["content"].as_array().expect("content quad");
        assert_eq!(content.len(), 8, "the content quad has four points: {content:?}");
        assert_eq!(content[0].as_f64(), Some(50.0), "quad left must be the element's left edge");
        assert_eq!(content[1].as_f64(), Some(40.0), "quad top must be the element's top edge");
        assert_eq!(model["model"]["width"].as_f64(), Some(120.0), "model width");
        assert_eq!(model["model"]["height"].as_f64(), Some(30.0), "model height");

        let quads = handle("getContentQuads", &json!({ "nodeId": nid }), &mut ctx, &session)
            .await
            .expect("getContentQuads on a laid-out element must succeed");
        let quad = quads["quads"][0].as_array().expect("content quad");
        assert_eq!(quad[0].as_f64(), Some(50.0), "quad left");
        assert_eq!(quad[3].as_f64(), Some(40.0), "quad top");

        // An unresolvable node is a protocol error, not a fake quad and not null.
        let err = handle(
            "getBoxModel",
            &json!({ "objectId": "no-such-object" }),
            &mut ctx,
            &session,
        )
        .await
        .expect_err("getBoxModel must error on an unresolvable node");
        assert!(
            err.contains("Could not compute box model"),
            "error must match Chrome's message, got: {err}"
        );

        let err = handle(
            "getContentQuads",
            &json!({ "objectId": "no-such-object" }),
            &mut ctx,
            &session,
        )
        .await
        .expect_err("getContentQuads must error on an unresolvable node");
        assert!(
            err.contains("Could not compute content quads"),
            "error must match Chrome's message, got: {err}"
        );
    }

    #[tokio::test]
    async fn dom_focus_sets_active_element() {
        // CDP clients (browser-use) focus an input via DOM.focus before typing;
        // dispatchKeyEvent then targets document.activeElement. DOM.focus must
        // actually move focus or keystrokes land on nothing.
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some(format!("{page_id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page_id.clone());

        crate::domains::page::handle(
            "navigate",
            &json!({ "url": "data:text/html,<input id=q>", "waitUntil": "load" }),
            &mut ctx,
            &session,
        )
        .await
        .expect("navigate should succeed");

        let qs = handle("querySelector", &json!({ "selector": "input" }), &mut ctx, &session)
            .await
            .expect("querySelector should succeed");
        let nid = qs["nodeId"].as_u64().expect("input nodeId");
        assert!(nid > 0, "the input element should be found");

        handle("focus", &json!({ "nodeId": nid }), &mut ctx, &session)
            .await
            .expect("DOM.focus should succeed");

        let active = ctx
            .get_session_page_mut(&session)
            .unwrap()
            .evaluate("(function(){return document.activeElement?document.activeElement.tagName:'NONE';})()");
        assert_eq!(
            active,
            json!("INPUT"),
            "DOM.focus must set document.activeElement to the focused input"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn resolve_node_preserves_identity_and_specialized_wrappers() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some(format!("{page_id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page_id);
        crate::domains::page::handle("navigate", &json!({
            "url": "data:text/html,<html><body><textarea id=field></textarea><a id=link href=https://example.com>Next</a></body></html>"
        }), &mut ctx, &session).await.unwrap();
        for (id, constructor) in [
            ("field", "HTMLTextAreaElement"),
            ("link", "HTMLAnchorElement"),
        ] {
            let selector = format!("#{id}");
            let query = handle(
                "querySelector",
                &json!({"selector": selector}),
                &mut ctx,
                &session,
            )
            .await
            .unwrap();
            let resolved = handle(
                "resolveNode",
                &json!({"backendNodeId": query["nodeId"]}),
                &mut ctx,
                &session,
            )
            .await
            .unwrap();
            let object_id = resolved["object"]["objectId"].as_str().unwrap();
            let expression = format!(
                "(() => {{ const node = globalThis.__obscura_objects[{}]; return node === document.getElementById({}) && node instanceof {}; }})()",
                serde_json::to_string(object_id).unwrap(),
                serde_json::to_string(id).unwrap(),
                constructor
            );
            assert_eq!(
                ctx.get_session_page_mut(&session)
                    .unwrap()
                    .evaluate(&expression),
                json!(true)
            );
        }

        let document = handle("getDocument", &json!({}), &mut ctx, &session)
            .await
            .unwrap();
        let resolved = handle(
            "resolveNode",
            &json!({"nodeId": document["root"]["nodeId"]}),
            &mut ctx,
            &session,
        )
        .await
        .unwrap();
        let object_id = resolved["object"]["objectId"].as_str().unwrap();
        let expression = format!(
            "globalThis.__obscura_objects[{}] === document",
            serde_json::to_string(object_id).unwrap()
        );
        assert_eq!(
            ctx.get_session_page_mut(&session)
                .unwrap()
                .evaluate(&expression),
            json!(true)
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn scroll_into_view_if_needed_resolves_all_node_identifiers() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some(format!("{page_id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page_id);

        crate::domains::page::handle(
            "navigate",
            &json!({
                "url": "data:text/html,<main><button id=target>Go</button></main>",
                "waitUntil": "load"
            }),
            &mut ctx,
            &session,
        )
        .await
        .expect("navigate should succeed");

        let query = handle(
            "querySelector",
            &json!({ "selector": "#target" }),
            &mut ctx,
            &session,
        )
        .await
        .expect("querySelector should succeed");
        let node_id = query["nodeId"].as_u64().expect("button nodeId");

        let resolved = handle(
            "resolveNode",
            &json!({ "nodeId": node_id }),
            &mut ctx,
            &session,
        )
        .await
        .expect("resolveNode should succeed");
        let object_id = resolved["object"]["objectId"]
            .as_str()
            .expect("button objectId")
            .to_string();

        for params in [
            json!({ "nodeId": node_id }),
            json!({ "backendNodeId": node_id }),
            json!({ "objectId": object_id }),
        ] {
            ctx.get_session_page_mut(&session)
                .unwrap()
                .evaluate("globalThis.__obscura_click_target = null");

            handle("scrollIntoViewIfNeeded", &params, &mut ctx, &session)
                .await
                .expect("scrollIntoViewIfNeeded should succeed");

            let target_id = ctx
                .get_session_page_mut(&session)
                .unwrap()
                .evaluate("globalThis.__obscura_click_target && globalThis.__obscura_click_target.id");
            assert_eq!(target_id, json!("target"));
        }
    }

    #[tokio::test(flavor = "current_thread")]
    #[cfg(feature = "render")]
    async fn scroll_into_view_if_needed_preserves_visible_positions() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some(format!("{page_id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page_id);
        crate::domains::page::handle("navigate", &json!({
            "url": "data:text/html,<body style='margin:0;height:1800px'><div style='height:200px'></div><button id=target style='height:40px'>Go</button></body>",
            "waitUntil": "load"
        }), &mut ctx, &session).await.unwrap();
        let node = handle("querySelector", &json!({"selector":"#target"}), &mut ctx, &session).await.unwrap();
        handle("scrollIntoViewIfNeeded", &json!({"nodeId":node["nodeId"]}), &mut ctx, &session).await.unwrap();
        let position = ctx.get_session_page_mut(&session).unwrap()
            .evaluate("[scrollY, document.getElementById('target').getBoundingClientRect().top]");
        assert_eq!(position, json!([0, 200]));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn scroll_into_view_if_needed_requires_a_node_identifier() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some(format!("{page_id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page_id);

        let error = handle(
            "scrollIntoViewIfNeeded",
            &json!({}),
            &mut ctx,
            &session,
        )
        .await
        .expect_err("missing node identifier should fail");

        assert_eq!(error, "nodeId, backendNodeId, or objectId required");

        let error = handle(
            "scrollIntoViewIfNeeded",
            &json!({ "nodeId": 999_999 }),
            &mut ctx,
            &session,
        )
        .await
        .expect_err("an unknown node should fail");

        assert_eq!(
            error,
            "node 999999 could not be resolved to a scrollable element"
        );
    }

    // A hostile or heavy page can nest nodes tens of thousands deep (trivially
    // scriptable, and html5ever puts no cap on generic nesting). DOM.getDocument
    // with the standard depth:-1 (which becomes u32::MAX here) must handle such a
    // tree without crashing the worker (AGENTS.md: "one page must never crash a
    // worker"). Two failure modes: (1) a recursive serialize_node overflows the
    // stack building the Value, and (2) even an iterative builder would emit a
    // Value so deeply nested that serde_json's own recursive serialize/Drop
    // overflow. The fix derecurses the builder AND bounds the depth, so the
    // response is always safe to serialize and drop. With the old recursive
    // serialize_node this test aborts with SIGABRT.
    #[test]
    fn get_document_deep_tree_does_not_overflow() {
        use obscura_dom::{DomTree, NodeData};

        // Build the deep chain directly (no parser) so setup is O(n) and fast.
        let dom = DomTree::new();
        let mut parent = dom.document();
        let depth = 50_000usize;
        for _ in 0..depth {
            let n = dom.new_node(NodeData::Text { contents: String::new() });
            dom.append_child(parent, n);
            parent = n;
        }

        // Mirror getDocument {"depth": -1}: as_i64() == -1, then `depth as u32`.
        let node = serialize_node(&dom, dom.document(), (-1i64) as u32, 0);

        // serde_json's own serialization recurses over the Value nesting; this
        // must not overflow either. That is why the fix bounds depth, not just
        // the builder.
        let s = serde_json::to_string(&node).expect("serialize");
        assert!(!s.is_empty());

        // Output nesting is bounded well below the tree's true depth (truncated,
        // not crashed) yet still serializes a meaningful prefix.
        let mut cur = &node;
        let mut levels = 0usize;
        while let Some(children) = cur.get("children").and_then(|c| c.as_array()) {
            let Some(first) = children.first() else { break };
            cur = first;
            levels += 1;
        }
        assert!(levels >= 100, "should serialize a deep prefix, got {levels}");
        assert!(
            levels < depth,
            "nesting must be bounded below the tree's true depth, got {levels}"
        );
    }

    /// SEC-003 / #579 — DOM.setFileInputFiles reads local files and hands
    /// their bytes to page JS. Without a gate, any CDP client (e.g. against a
    /// Docker image that binds the port to 0.0.0.0) gets an arbitrary
    /// file-read primitive. It must honour the same `allow_file_access` opt-in
    /// as Page.navigate to `file://`, which defaults to off.
    #[tokio::test(flavor = "current_thread")]
    async fn set_file_input_files_refuses_without_allow_file_access() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some(format!("{page_id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page_id);

        crate::domains::page::handle(
            "navigate",
            &json!({ "url": "data:text/html,<input type=file id=f>", "waitUntil": "load" }),
            &mut ctx,
            &session,
        )
        .await
        .expect("navigate should succeed");

        let qs = handle("querySelector", &json!({ "selector": "input" }), &mut ctx, &session)
            .await
            .expect("querySelector should succeed");
        let nid = qs["nodeId"].as_u64().expect("input nodeId");

        // A real, readable file. Without the gate the handler slurps it and
        // returns Ok; with the gate it must refuse before touching the disk.
        let existing = format!("{}/Cargo.toml", env!("CARGO_MANIFEST_DIR"));
        let err = handle(
            "setFileInputFiles",
            &json!({ "nodeId": nid, "files": [existing] }),
            &mut ctx,
            &session,
        )
        .await
        .expect_err("setFileInputFiles must be gated behind --allow-file-access");
        assert!(
            err.contains("allow-file-access"),
            "error must point at the allow-file-access flag: {err}"
        );
    }

    // issue #576: DOM.getBoxModel / getContentQuads build their quad from f64
    // pixel values, so serde_json emits integral coordinates as `256.0`. Strict
    // CDP clients (Hermes Agent) deserialize the quad as i64 and reject the
    // float. coord_value must serialize integral coordinates as integers, the way
    // Chrome does, while leaving genuinely fractional ones as floats.
    #[test]
    fn box_model_integral_coordinates_serialize_as_integers() {
        assert_eq!(serde_json::to_string(&coord_value(256.0)).unwrap(), "256");
        assert_eq!(serde_json::to_string(&coord_value(0.0)).unwrap(), "0");
        // fractional coordinates stay floats
        assert_eq!(serde_json::to_string(&coord_value(206.0390625)).unwrap(), "206.0390625");
        // a full quad mixes both, exactly as DOM.getBoxModel returns it
        let quad: Vec<Value> = [
            256.0, 206.0390625, 347.25, 206.0390625, 347.25, 225.0390625, 256.0, 225.0390625,
        ]
        .iter()
        .map(|n| coord_value(*n))
        .collect();
        assert_eq!(
            serde_json::to_string(&quad).unwrap(),
            "[256,206.0390625,347.25,206.0390625,347.25,225.0390625,256,225.0390625]"
        );
    }
}
