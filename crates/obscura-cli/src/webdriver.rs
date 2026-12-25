use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use obscura_browser::BrowserContext;
use obscura_cdp::dispatch::CdpContext;
use obscura_cdp::domains::input;
use obscura_dom::NodeId;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

const ELEMENT_KEY: &str = "element-6066-11e4-a52e-4f735466cecf";
const MAX_HEADERS: usize = 64 * 1024;
const MAX_BODY: usize = 1024 * 1024;
const SCRIPT_TIMEOUT_MS: u64 = 30_000;
const PAGE_LOAD_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 60_000;
const MAX_ELEMENT_HANDLES: usize = 4096;
const SESSION_IDLE: Duration = Duration::from_secs(600);

struct Request {
    method: String,
    path: String,
    body: Value,
}

#[derive(Debug)]
struct WdError {
    status: u16,
    code: &'static str,
    message: String,
}

impl WdError {
    fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into() }
    }
    fn invalid(message: impl Into<String>) -> Self {
        Self::new(400, "invalid argument", message)
    }
    fn stale() -> Self {
        Self::new(404, "stale element reference", "Element is no longer attached to the document")
    }
    fn javascript(message: impl Into<String>) -> Self {
        Self::new(500, "javascript error", message)
    }
    fn value(&self) -> Value {
        json!({"value": {"error": self.code, "message": self.message, "stacktrace": ""}})
    }
}

type WdResult = Result<Value, WdError>;

fn has_element_reference(value: &Value) -> bool {
    match value {
        Value::Object(object) => object.contains_key(ELEMENT_KEY)
            || object.values().any(has_element_reference),
        Value::Array(items) => items.iter().any(has_element_reference),
        _ => false,
    }
}

fn extract_script_elements(
    value: &mut Value, path: &mut Vec<Value>, references: &mut Vec<(Vec<Value>, String)>,
) -> Result<(), WdError> {
    if let Some(object) = value.as_object() {
        if let Some(element) = object.get(ELEMENT_KEY) {
            let id = element.as_str()
                .ok_or_else(|| WdError::invalid("Element reference must be a string"))?;
            references.push((path.clone(), id.to_string()));
            *value = Value::Null;
            return Ok(());
        }
    }
    match value {
        Value::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                path.push(json!(index));
                extract_script_elements(item, path, references)?;
                path.pop();
            }
        }
        Value::Object(items) => {
            for (name, item) in items {
                path.push(Value::String(name.clone()));
                extract_script_elements(item, path, references)?;
                path.pop();
            }
        }
        _ => {}
    }
    Ok(())
}

struct Session {
    id: String,
    last_used: Instant,
    script_timeout_ms: u64,
    page_load_timeout_ms: u64,
    implicit_timeout_ms: u64,
    ctx: CdpContext,
    cdp_session_id: Option<String>,
    elements: HashMap<String, ElementRef>,
    element_by_node: HashMap<(u32, u32), String>,
    stale_elements: HashSet<String>,
    shadows: HashMap<String, ShadowRef>,
    shadow_by_node: HashMap<NodeId, String>,
    stale_shadows: HashSet<String>,
}

struct ElementRef {
    object_id: String,
    frame_id: u32,
    node_id: u32,
}

struct ShadowRef {
    root: NodeId,
    host: NodeId,
}

#[derive(Clone, Copy)]
enum SearchRoot<'a> {
    Document,
    Element(&'a str),
    Shadow(&'a str),
}

impl Drop for Session {
    fn drop(&mut self) {
        // Persist cookies and localStorage on DELETE /session, idle expiry, and shutdown.
        self.ctx.default_context.save_storage();
    }
}

impl Session {
    fn new(id: String, context: Arc<BrowserContext>) -> Self {
        let mut ctx = CdpContext::new_with_shared_context(context);
        let page_id = ctx.create_page();
        let cdp_session_id = Some(format!("{page_id}-webdriver"));
        ctx.sessions.insert(cdp_session_id.as_ref().unwrap().clone(), page_id.clone());
        Self {
            id, last_used: Instant::now(), script_timeout_ms: SCRIPT_TIMEOUT_MS,
            page_load_timeout_ms: PAGE_LOAD_TIMEOUT_MS, implicit_timeout_ms: 0,
            ctx, cdp_session_id, elements: HashMap::new(),
            element_by_node: HashMap::new(), stale_elements: HashSet::new(),
            shadows: HashMap::new(), shadow_by_node: HashMap::new(),
            stale_shadows: HashSet::new(),
        }
    }

    fn page(&mut self) -> &mut obscura_browser::Page {
        self.ctx.get_session_page_mut(&self.cdp_session_id)
            .expect("WebDriver session page must exist")
    }

    async fn element(&mut self, id: &str) -> Result<String, WdError> {
        if self.stale_elements.contains(id) { return Err(WdError::stale()); }
        let reference = self.elements.get(id)
            .ok_or_else(|| WdError::new(404, "no such element", "Unknown element reference"))?;
        let object_id = reference.object_id.clone();
        let expected = (reference.frame_id, reference.node_id);
        let connected = self.page().js.as_mut()
            .ok_or_else(WdError::stale)?
            .with_remote_dom_node(&object_id, |dom, nid, frame, _, _| {
                dom.is_connected(nid) && (frame, nid.raw()) == expected
            }).unwrap_or(false);
        if !connected {
            self.elements.remove(id);
            self.element_by_node.remove(&expected);
            self.stale_elements.insert(id.to_string());
            self.page().release_object(&object_id);
            return Err(WdError::stale());
        }
        Ok(object_id)
    }

    fn retire_elements(&mut self) {
        self.stale_elements.extend(self.elements.drain().map(|(id, _)| id));
        self.element_by_node.clear();
        self.stale_shadows.extend(self.shadows.drain().map(|(id, _)| id));
        self.shadow_by_node.clear();
    }

    async fn active_element(&mut self) -> WdResult {
        let node = self.page().with_dom(|dom| {
            let mut node = dom.focused_node().or_else(|| dom.query_selector("body").ok().flatten())?;
            while let Some(root) = dom.containing_shadow_root(node) {
                node = dom.shadow_root_info(root)?.host;
            }
            Some(node)
        }).flatten().ok_or_else(|| WdError::new(404, "no such element", "Document has no active element"))?;
        self.register_element(node).await
    }

    async fn get_shadow_root(&mut self, host_id: &str) -> WdResult {
        self.element(host_id).await?;
        let host = NodeId::new(self.elements[host_id].node_id);
        let root = self.page().with_dom(|dom| dom.shadow_root(host)).flatten()
            .ok_or_else(|| WdError::new(404, "no such shadow root", "Element has no shadow root"))?;
        if let Some(id) = self.shadow_by_node.get(&root) {
            return Ok(json!({"shadow-6066-11e4-a52e-4f735466cecf": id}));
        }
        if self.elements.len() + self.stale_elements.len()
            + self.shadows.len() + self.stale_shadows.len() >= MAX_ELEMENT_HANDLES {
            return Err(WdError::new(500, "unknown error", "WebDriver handle limit reached"));
        }
        let id = Uuid::new_v4().to_string();
        self.shadows.insert(id.clone(), ShadowRef { root, host });
        self.shadow_by_node.insert(root, id.clone());
        Ok(json!({"shadow-6066-11e4-a52e-4f735466cecf": id}))
    }

    fn shadow_node(&mut self, id: &str) -> Result<NodeId, WdError> {
        if self.stale_shadows.contains(id) {
            return Err(WdError::new(404, "detached shadow root", "Shadow root is detached"));
        }
        let shadow = self.shadows.get(id)
            .ok_or_else(|| WdError::new(404, "no such shadow root", "Unknown shadow root reference"))?;
        let root = shadow.root;
        let host = shadow.host;
        let attached = self.page().with_dom(|dom| {
            dom.is_connected(host) && dom.shadow_root(host) == Some(root)
        }).unwrap_or(false);
        if !attached {
            self.shadows.remove(id);
            self.shadow_by_node.remove(&root);
            self.stale_shadows.insert(id.to_string());
            return Err(WdError::new(404, "detached shadow root", "Shadow root is detached"));
        }
        Ok(root)
    }

    fn set_timeouts(&mut self, body: &Value) -> WdResult {
        let entries = body.as_object().ok_or_else(|| WdError::invalid("Timeouts must be an object"))?;
        let read = |name: &str, default: u64| -> Result<u64, WdError> {
            let Some(value) = entries.get(name) else { return Ok(default); };
            let millis = value.as_u64().ok_or_else(|| WdError::invalid(format!("{name} must be a nonnegative integer")))?;
            if millis > MAX_TIMEOUT_MS {
                return Err(WdError::invalid(format!("{name} exceeds the 60-second service limit")));
            }
            Ok(millis)
        };
        let script = read("script", SCRIPT_TIMEOUT_MS)?;
        let page_load = read("pageLoad", PAGE_LOAD_TIMEOUT_MS)?;
        let implicit = read("implicit", 0)?;
        self.script_timeout_ms = script;
        self.page_load_timeout_ms = page_load;
        self.implicit_timeout_ms = implicit;
        self.page().set_navigation_timeout(Duration::from_millis(page_load));
        Ok(Value::Null)
    }

    async fn register_element(&mut self, node_id: NodeId) -> WdResult {
        let key = (0, node_id.raw());
        if let Some(id) = self.element_by_node.get(&key) {
            return Ok(json!({"element-6066-11e4-a52e-4f735466cecf": id}));
        }
        if self.elements.len() + self.stale_elements.len()
            + self.shadows.len() + self.stale_shadows.len() >= MAX_ELEMENT_HANDLES {
            return Err(WdError::new(500, "unknown error", "WebDriver element handle limit reached"));
        }
        let resolved = obscura_cdp::domains::dom::handle(
            "resolveNode", &json!({"nodeId": node_id.raw()}),
            &mut self.ctx, &self.cdp_session_id,
        ).await.map_err(|error| WdError::new(500, "unknown error", error))?;
        let object_id = resolved["object"]["objectId"].as_str()
            .ok_or_else(|| WdError::new(500, "unknown error", "Could not resolve element"))?
            .to_string();
        let id = Uuid::new_v4().to_string();
        self.elements.insert(id.clone(), ElementRef { object_id, frame_id: 0, node_id: node_id.raw() });
        self.element_by_node.insert(key, id.clone());
        Ok(json!({"element-6066-11e4-a52e-4f735466cecf": id}))
    }

    async fn find_elements(&mut self, body: &Value, root: SearchRoot<'_>, first: bool) -> WdResult {
        let using = body.get("using").and_then(Value::as_str)
            .ok_or_else(|| WdError::invalid("Missing locator strategy"))?;
        let value = body.get("value").and_then(Value::as_str)
            .ok_or_else(|| WdError::invalid("Missing locator value"))?;
        match using {
            "css selector" | "tag name" | "link text" | "partial link text" => {}
            _ => return Err(WdError::new(400, "invalid selector", format!("Unsupported locator strategy: {using}"))),
        }
        let deadline = Instant::now() + Duration::from_millis(self.implicit_timeout_ms);
        let nodes = loop {
            let root_node = match root {
                SearchRoot::Document => None,
                SearchRoot::Element(id) => {
                    self.element(id).await?;
                    Some(NodeId::new(self.elements[id].node_id))
                }
                SearchRoot::Shadow(id) => Some(self.shadow_node(id)?),
            };
            let mut matches = self.page().with_dom(|dom| {
                let root = root_node.unwrap_or_else(|| dom.document());
                if using == "css selector" {
                    dom.query_selector_all_from(root, value)
                } else if using == "link text" || using == "partial link text" {
                    dom.query_selector_all_from(root, "a")
                } else {
                    Ok(dom.descendants(root).into_iter().filter(|node_id| {
                        dom.with_node(*node_id, |node| node.as_element().is_some_and(|name| {
                            value == "*" || if name.ns.as_ref() == "http://www.w3.org/1999/xhtml" {
                                name.local.as_ref().eq_ignore_ascii_case(value)
                            } else { name.local.as_ref() == value }
                        })).unwrap_or(false)
                    }).collect())
                }
            }).ok_or_else(|| WdError::new(500, "unknown error", "Document is unavailable"))?
                .map_err(|error| WdError::new(400, "invalid selector", error))?;
            if (using == "link text" || using == "partial link text") && !matches.is_empty() {
                let ids: Vec<_> = matches.iter().map(|id| id.raw()).collect();
                let result = self.page().call_function_on_for_cdp_with_timeout(
                    "function(ids, needle, partial) {
                        return globalThis.__obscura_webdriverLinkTextMatches(ids, needle, partial);
                    }",
                    None, &[json!({"value": ids}), json!({"value": value}),
                        json!({"value": using == "partial link text"})],
                    true, false, SCRIPT_TIMEOUT_MS,
                ).await.map_err(WdError::javascript)?;
                if result.thrown { return Err(WdError::javascript(result.description)); }
                let indexes = result.value.as_ref().and_then(Value::as_array)
                    .ok_or_else(|| WdError::new(500, "unknown error", "Link text lookup failed"))?;
                matches = indexes.iter().filter_map(|index| index.as_u64()
                    .and_then(|index| matches.get(index as usize).copied())).collect();
            }
            if !matches.is_empty() || Instant::now() >= deadline { break matches; }
            self.page().settle(50).await;
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        if first {
            let node_id = nodes.into_iter().next()
                .ok_or_else(|| WdError::new(404, "no such element", "No element matches the locator"))?;
            return self.register_element(node_id).await;
        }
        let mut elements = Vec::with_capacity(nodes.len());
        for node_id in nodes { elements.push(self.register_element(node_id).await?); }
        Ok(Value::Array(elements))
    }

    async fn element_text(&mut self, id: &str) -> WdResult {
        let object_id = self.element(id).await?;
        let result = self.page().call_function_on_for_cdp_with_timeout(
            "function() { return this.innerText; }", Some(&object_id),
            &[], true, false, SCRIPT_TIMEOUT_MS,
        ).await.map_err(WdError::javascript)?;
        if result.thrown { return Err(WdError::javascript(result.description)); }
        Ok(result.value.unwrap_or(Value::String(String::new())))
    }

    async fn send_keys(&mut self, id: &str, body: &Value) -> WdResult {
        let object_id = self.element(id).await?;
        let text = body.get("text").and_then(Value::as_str)
            .ok_or_else(|| WdError::invalid("Missing text"))?;
        if self.element_displayed(id).await? != Value::Bool(true) {
            return Err(WdError::new(400, "element not interactable", "Element is not displayed"));
        }
        let focused = self.page().call_function_on_for_cdp_with_timeout(
            "function() { this.focus(); return document.activeElement === this && !this.disabled && !this.readOnly; }",
            Some(&object_id), &[], true, false, SCRIPT_TIMEOUT_MS,
        ).await.map_err(WdError::javascript)?;
        if focused.value != Some(Value::Bool(true)) {
            return Err(WdError::new(400, "element not interactable", "Element cannot receive keyboard input"));
        }
        for ch in text.chars() {
            let key = ch.to_string();
            let code = if ch.is_ascii_alphabetic() {
                format!("Key{}", ch.to_ascii_uppercase())
            } else if ch.is_ascii_digit() {
                format!("Digit{ch}")
            } else { String::new() };
            let virtual_key_code = if ch.is_ascii() { ch.to_ascii_uppercase() as u32 } else { 0 };
            input::handle("dispatchKeyEvent", &json!({
                "type": "keyDown", "key": key, "code": code, "text": key,
                "windowsVirtualKeyCode": virtual_key_code
            }), &mut self.ctx, &self.cdp_session_id).await
                .map_err(WdError::javascript)?;
            input::handle("dispatchKeyEvent", &json!({
                "type": "keyUp", "key": key, "code": code,
                "windowsVirtualKeyCode": virtual_key_code
            }), &mut self.ctx, &self.cdp_session_id).await
                .map_err(WdError::javascript)?;
        }
        self.page().settle(50).await;
        Ok(Value::Null)
    }

    async fn click(&mut self, id: &str) -> WdResult {
        let object_id = self.element(id).await?;
        let point = self.page().call_function_on_for_cdp_with_timeout(
            "function() {
                this.scrollIntoView({block:'center',inline:'center'});
                var r=this.getBoundingClientRect(), w=innerWidth, h=innerHeight;
                var left=Math.max(0,r.left), right=Math.min(w,r.right);
                var top=Math.max(0,r.top), bottom=Math.min(h,r.bottom);
                if (left>=right || top>=bottom) return {error:'element not interactable'};
                var x=(left+right)/2, y=(top+bottom)/2;
                return {x:x,y:y};
            }",
            Some(&object_id), &[], true, false, SCRIPT_TIMEOUT_MS,
        ).await.map_err(WdError::javascript)?;
        if point.thrown { return Err(WdError::javascript(point.description)); }
        let point = point.value.ok_or_else(|| WdError::new(400, "element not interactable", "No click point"))?;
        if let Some(code) = point.get("error").and_then(Value::as_str) {
            return Err(WdError::new(400, match code {
                "element click intercepted" => "element click intercepted",
                _ => "element not interactable",
            }, "Element has no unobscured in-view center"));
        }
        let x = point.get("x").and_then(Value::as_f64)
            .ok_or_else(|| WdError::new(500, "unknown error", "Click point has no x coordinate"))?;
        let y = point.get("y").and_then(Value::as_f64)
            .ok_or_else(|| WdError::new(500, "unknown error", "Click point has no y coordinate"))?;
        let target = NodeId::new(self.elements[id].node_id);
        if !self.page().js.as_ref()
            .and_then(|js| js.native_hit_is_within(target, x, y))
            .unwrap_or(false) {
            return Err(WdError::new(400, "element click intercepted",
                "Element has no unobscured in-view center"));
        }
        for event_type in ["mouseMoved", "mousePressed", "mouseReleased"] {
            input::handle_with_native_hit("dispatchMouseEvent", &json!({
                "type": event_type, "x": x, "y": y, "button": "left",
                "buttons": if event_type == "mouseReleased" { 0 } else { 1 }, "clickCount": 1,
            }), &mut self.ctx, &self.cdp_session_id).await
                .map_err(WdError::javascript)?;
        }
        let page = self.page();
        if page.has_pending_navigation() {
            page.process_pending_navigation().await.map_err(|e| WdError::new(500, "unknown error", e.to_string()))?;
            self.retire_elements();
        } else {
            page.settle(50).await;
        }
        Ok(Value::Null)
    }

    async fn element_attribute(&mut self, id: &str, name: &str) -> WdResult {
        self.element(id).await?;
        let node_id = NodeId::new(self.elements[id].node_id);
        let value = self.page().with_dom(|dom| dom.with_node(node_id, |node| {
            let html = node.as_element().is_some_and(|tag| {
                tag.ns.as_ref() == "http://www.w3.org/1999/xhtml"
            });
            let lookup = if html { name.to_ascii_lowercase() } else { name.to_string() };
            let value = node.get_attribute(&lookup)?;
            let boolean = html && matches!(lookup.as_str(),
                "allowfullscreen" | "async" | "autofocus" | "autoplay" | "checked" |
                "controls" | "default" | "defer" | "disabled" | "formnovalidate" |
                "hidden" | "inert" | "ismap" | "itemscope" | "loop" | "multiple" |
                "muted" | "nomodule" | "novalidate" | "open" | "playsinline" |
                "readonly" | "required" | "reversed" | "selected");
            Some(if boolean { "true".to_string() } else { value.to_string() })
        })).flatten().flatten();
        Ok(value.map(Value::String).unwrap_or(Value::Null))
    }

    async fn element_property(&mut self, id: &str, name: &str) -> WdResult {
        let object_id = self.element(id).await?;
        let timeout_ms = self.script_timeout_ms;
        let result = self.page().call_function_on_for_cdp_with_timeout(
            "function(name) { return this[name]; }", Some(&object_id),
            &[json!({"value": name})], false, false, timeout_ms,
        ).await.map_err(WdError::javascript)?;
        if result.thrown {
            if let Some(object_id) = &result.object_id {
                self.page().release_object(object_id);
            }
            return Err(WdError::javascript(result.description));
        }
        if let Some(object_id) = &result.object_id {
            self.page().release_object(object_id);
            return Err(WdError::new(500, "unsupported operation",
                "Object property results are not supported"));
        }
        Ok(result.value.unwrap_or(Value::Null))
    }

    async fn element_name(&mut self, id: &str) -> WdResult {
        self.element(id).await?;
        let node_id = NodeId::new(self.elements[id].node_id);
        let name = self.page().with_dom(|dom| dom.with_node(node_id, |node| {
            node.as_element().map(|name| match &name.prefix {
                Some(prefix) => format!("{}:{}", prefix, name.local),
                None => name.local.to_string(),
            })
        })).flatten().flatten().ok_or_else(WdError::stale)?;
        Ok(Value::String(name))
    }

    async fn element_info(&mut self, id: &str, property: Option<&str>) -> WdResult {
        self.element(id).await?;
        let node_id = self.elements[id].node_id;
        let result = self.page().call_function_on_for_cdp_with_timeout(
            "function(nid, property) { return globalThis.__obscura_webdriverElementInfo(nid, property); }",
            None, &[json!({"value": node_id}), json!({"value": property})],
            true, false, SCRIPT_TIMEOUT_MS,
        ).await.map_err(WdError::javascript)?;
        if result.thrown { return Err(WdError::javascript(result.description)); }
        result.value.ok_or_else(|| WdError::new(500, "unknown error", "Element information is unavailable"))
    }

    // shortcut: state probes still call author-overridable DOM methods; use native state if real pages override them.
    async fn element_state(&mut self, id: &str, function: &str) -> WdResult {
        let object_id = self.element(id).await?;
        let result = self.page().call_function_on_for_cdp_with_timeout(
            function, Some(&object_id), &[], true, false, SCRIPT_TIMEOUT_MS,
        ).await.map_err(WdError::javascript)?;
        if result.thrown { return Err(WdError::javascript(result.description)); }
        let value = result.value.and_then(|value| value.as_bool())
            .ok_or_else(|| WdError::new(500, "unknown error", "Element state is not boolean"))?;
        Ok(Value::Bool(value))
    }

    async fn clear(&mut self, id: &str) -> WdResult {
        let object_id = self.element(id).await?;
        let eligibility = self.page().call_function_on_for_cdp_with_timeout(
            "function() { return globalThis.__obscura_webdriverClearEligibility(this); }",
            Some(&object_id), &[], true, false, SCRIPT_TIMEOUT_MS,
        ).await.map_err(WdError::javascript)?;
        if eligibility.thrown { return Err(WdError::javascript(eligibility.description)); }
        let kind = eligibility.value.as_ref().and_then(Value::as_str)
            .ok_or_else(|| WdError::new(500, "unknown error", "Clear eligibility is unavailable"))?;
        match kind {
            "invalid" => return Err(WdError::new(400, "invalid element state", "Element is not editable")),
            "unsupported" => return Err(WdError::new(500, "unsupported operation", "Clearing this input type is not supported")),
            "form" | "content" => {}
            _ => return Err(WdError::new(500, "unknown error", "Unknown clear eligibility")),
        }
        if self.element_displayed(id).await? != Value::Bool(true) {
            return Err(WdError::new(400, "element not interactable", "Element is not displayed"));
        }
        let result = self.page().call_function_on_for_cdp_with_timeout(
            "function(kind) { return globalThis.__obscura_webdriverClear(this, kind); }",
            Some(&object_id), &[json!({"value": kind})], true, false, SCRIPT_TIMEOUT_MS,
        ).await.map_err(WdError::javascript)?;
        if result.thrown { return Err(WdError::javascript(result.description)); }
        if result.value != Some(Value::Bool(true)) {
            return Err(WdError::new(500, "unknown error", "Element could not be cleared"));
        }
        Ok(Value::Null)
    }

    async fn element_displayed(&mut self, id: &str) -> WdResult {
        self.element(id).await?;
        let node_id = NodeId::new(self.elements[id].node_id);
        let displayed = self.page().js.as_ref()
            .ok_or_else(|| WdError::new(500, "unknown error", "Rendering is unavailable"))?
            .accessibility_visibility(node_id).unwrap_or(false);
        Ok(Value::Bool(displayed))
    }

    async fn command(&mut self, method: &str, parts: &[&str], body: &Value) -> WdResult {
        match (method, parts) {
            ("POST", ["session", _, "url"]) => {
                let url = body.get("url").and_then(Value::as_str)
                    .ok_or_else(|| WdError::invalid("Missing URL"))?;
                self.page().navigate(url).await
                    .map_err(|e| WdError::new(500, "unknown error", e.to_string()))?;
                self.retire_elements();
                Ok(Value::Null)
            }
            ("GET", ["session", _, "title"]) => Ok(Value::String(self.page().title.clone())),
            ("POST", ["session", _, "timeouts"]) => self.set_timeouts(body),
            ("GET", ["session", _, "timeouts"]) => Ok(json!({
                "script": self.script_timeout_ms, "pageLoad": self.page_load_timeout_ms,
                "implicit": self.implicit_timeout_ms,
            })),
            ("GET", ["session", _, "element", "active"]) => self.active_element().await,
            ("POST", ["session", _, "element"]) => self.find_elements(body, SearchRoot::Document, true).await,
            ("POST", ["session", _, "elements"]) => self.find_elements(body, SearchRoot::Document, false).await,
            ("POST", ["session", _, "element", element, "element"]) =>
                self.find_elements(body, SearchRoot::Element(element), true).await,
            ("POST", ["session", _, "element", element, "elements"]) =>
                self.find_elements(body, SearchRoot::Element(element), false).await,
            ("GET", ["session", _, "element", element, "shadow"]) =>
                self.get_shadow_root(element).await,
            ("POST", ["session", _, "shadow", shadow, "element"]) =>
                self.find_elements(body, SearchRoot::Shadow(shadow), true).await,
            ("POST", ["session", _, "shadow", shadow, "elements"]) =>
                self.find_elements(body, SearchRoot::Shadow(shadow), false).await,
            ("POST", ["session", _, "element", element, "value"]) => self.send_keys(element, body).await,
            ("POST", ["session", _, "element", element, "click"]) => self.click(element).await,
            ("GET", ["session", _, "element", element, "text"]) => self.element_text(element).await,
            ("GET", ["session", _, "element", element, "attribute", name]) =>
                self.element_attribute(element, name).await,
            ("GET", ["session", _, "element", element, "property", name]) =>
                self.element_property(element, name).await,
            ("GET", ["session", _, "element", element, "name"]) =>
                self.element_name(element).await,
            ("GET", ["session", _, "element", element, "rect"]) =>
                self.element_info(element, None).await,
            ("GET", ["session", _, "element", element, "css", property]) =>
                self.element_info(element, Some(property)).await,
            ("GET", ["session", _, "element", element, "enabled"]) =>
                self.element_state(element, "function() {
                    var contentType = document.contentType;
                    if (contentType.endsWith('/xml') || contentType.endsWith('+xml')
                        || globalThis.__obscura_isDisabled(this)) return false;
                    if (this.localName === 'option' || this.localName === 'optgroup') {
                        for (var parent = this.parentElement; parent; parent = parent.parentElement) {
                            if ((parent.localName === 'optgroup' || parent.localName === 'select')
                                && globalThis.__obscura_isDisabled(parent)) return false;
                        }
                    }
                    return true;
                }").await,
            ("GET", ["session", _, "element", element, "selected"]) =>
                self.element_state(element, "function() {
                    if (this.localName === 'option') {
                        if (this.selected) return true;
                        var select = this.closest('select');
                        return !!select && !select.hasAttribute('multiple')
                            && select.options[select.selectedIndex] === this;
                    }
                    if (this.localName === 'input') {
                        var type = (this.getAttribute('type') || 'text').toLowerCase();
                        return (type === 'checkbox' || type === 'radio') && !!this.checked;
                    }
                    return false;
                }").await,
            ("GET", ["session", _, "element", element, "displayed"]) =>
                self.element_displayed(element).await,
            ("POST", ["session", _, "element", element, "clear"]) => self.clear(element).await,
            ("POST", ["session", _, "execute", "sync"]) => {
                if self.script_timeout_ms == 0 {
                    return Err(WdError::new(500, "script timeout", "Script timeout is zero"));
                }
                let script = body.get("script").and_then(Value::as_str)
                    .ok_or_else(|| WdError::invalid("Missing script"))?;
                let args = body.get("args").and_then(Value::as_array)
                    .ok_or_else(|| WdError::invalid("Missing script arguments"))?;
                let mut encoded = Value::Array(args.clone());
                let mut references = Vec::new();
                if has_element_reference(&encoded) {
                    extract_script_elements(&mut encoded, &mut Vec::new(), &mut references)?;
                }
                let mut call_args = vec![json!({"value": encoded})];
                for (_, id) in &references {
                    let object_id = self.element(id).await?;
                    call_args.push(json!({"objectId": object_id}));
                }
                let paths: Vec<&Vec<Value>> = references.iter().map(|(path, _)| path).collect();
                let function = format!(
                    "function(encoded, ...references) {{
                        const paths = {paths};
                        for (let i = 0; i < paths.length; i++) {{
                            const path = paths[i];
                            let target = encoded;
                            for (let j = 0; j < path.length - 1; j++) target = target[path[j]];
                            Object.defineProperty(target, path[path.length - 1], {{
                                value: references[i], writable: true, enumerable: true, configurable: true
                            }});
                        }}
                        return (function() {{{script}}}).apply(null, encoded);
                    }}",
                    paths = json!(paths),
                );
                let timeout_ms = self.script_timeout_ms;
                let result = self.page().call_function_on_for_cdp_with_timeout(
                    &function, None, &call_args, false, true, timeout_ms,
                ).await.map_err(WdError::javascript)?;
                if result.thrown {
                    if let Some(object_id) = &result.object_id {
                        self.page().release_object(object_id);
                    }
                    return Err(WdError::javascript(result.description));
                }
                if let Some(object_id) = &result.object_id {
                    self.page().release_object(object_id);
                    return Err(WdError::new(500, "unsupported operation",
                        "Script object results are not supported"));
                }
                Ok(result.value.unwrap_or(Value::Null))
            }
            ("GET", ["session", _, "screenshot"]) => {
                self.page().prepare_screenshot_resources(5_000).await;
                let page = self.page();
                let png = page.screenshot(page.viewport)
                    .ok_or_else(|| WdError::new(500, "unable to capture screen", "Screenshot failed"))?;
                Ok(Value::String(base64::engine::general_purpose::STANDARD.encode(png)))
            }
            _ => Err(WdError::new(404, "unknown command", "Unknown WebDriver route")),
        }
    }
}

struct Server {
    proxy: Option<String>,
    stealth: bool,
    user_agent: Option<String>,
    storage_dir: Option<PathBuf>,
    allow_private_network: bool,
    platform: obscura_net::StealthPlatform,
    session: Option<Session>,
}

fn command_budget_ms(method: &str, parts: &[&str], session: &Session) -> u64 {
    if parts.get(2) == Some(&"execute") {
        session.script_timeout_ms.max(1)
    } else if method == "POST" && parts.last().is_some_and(|part| *part == "element" || *part == "elements") {
        session.implicit_timeout_ms.saturating_add(5_000).max(60_000).min(65_000)
    } else if method == "POST" && parts.get(2) == Some(&"url") {
        session.page_load_timeout_ms.saturating_add(5_000).max(60_000).min(65_000)
    } else { 60_000 }
}

fn match_capabilities(body: &Value) -> Result<(), WdError> {
    let requested = body.get("capabilities").and_then(Value::as_object)
        .ok_or_else(|| WdError::invalid("Missing capabilities object"))?;
    let always = requested.get("alwaysMatch").cloned().unwrap_or_else(|| json!({}));
    let always = always.as_object().ok_or_else(|| WdError::invalid("alwaysMatch must be an object"))?;
    let first = requested.get("firstMatch").cloned().unwrap_or_else(|| json!([{}]));
    let first = first.as_array().filter(|items| !items.is_empty())
        .ok_or_else(|| WdError::invalid("firstMatch must be a nonempty array"))?;
    for candidate in first {
        let candidate = candidate.as_object()
            .ok_or_else(|| WdError::invalid("Each firstMatch entry must be an object"))?;
        if candidate.keys().any(|key| always.contains_key(key)) {
            return Err(WdError::invalid("Capability appears in alwaysMatch and firstMatch"));
        }
        let mut merged = always.clone();
        merged.extend(candidate.clone());
        let matches = merged.iter().all(|(name, value)| match name.as_str() {
            "browserName" => value.as_str() == Some("obscura"),
            "browserVersion" => value.as_str() == Some(env!("CARGO_PKG_VERSION")),
            "platformName" => value.as_str() == Some(std::env::consts::OS),
            "pageLoadStrategy" => value.as_str() == Some("normal"),
            "acceptInsecureCerts" | "setWindowRect" | "strictFileInteractability" =>
                value.as_bool() == Some(false),
            "timeouts" => value.as_object().is_some_and(|timeouts| timeouts.iter().all(|(key, ms)|
                match key.as_str() {
                    "script" | "pageLoad" => ms.as_u64() == Some(30_000),
                    "implicit" => ms.as_u64() == Some(0),
                    _ => false,
                })),
            // Selenium sends its own remote endpoint as client metadata.
            "se:remoteUrl" => value.is_string(),
            _ => false,
        });
        if matches { return Ok(()); }
    }
    Err(WdError::new(500, "session not created", "No requested capability set matches Obscura"))
}

impl Server {
    async fn handle(&mut self, req: Request) -> WdResult {
        let parts: Vec<&str> = req.path.trim_matches('/').split('/').collect();
        if req.method == "GET" && parts == ["status"] {
            return Ok(json!({"ready": self.session.is_none(), "message": "Obscura WebDriver"}));
        }
        if req.method == "POST" && parts == ["session"] {
            if self.session.is_some() {
                return Err(WdError::new(500, "session not created", "Maximum one active session"));
            }
            match_capabilities(&req.body)?;
            let id = Uuid::new_v4().to_string();
            let mut context = BrowserContext::with_storage_and_network(
                id.clone(), self.proxy.clone(), self.stealth, self.user_agent.clone(),
                self.storage_dir.clone(), self.allow_private_network,
            );
            context.stealth_platform = self.platform;
            let context = Arc::new(context);
            self.session = Some(Session::new(id.clone(), context));
            return Ok(json!({"sessionId": id, "capabilities": {
                "browserName": "obscura", "browserVersion": env!("CARGO_PKG_VERSION"),
                "platformName": std::env::consts::OS, "pageLoadStrategy": "normal",
                "setWindowRect": false, "timeouts": {"script": SCRIPT_TIMEOUT_MS, "pageLoad": 30000, "implicit": 0}
            }}));
        }
        if parts.first() != Some(&"session") || parts.len() < 2 {
            return Err(WdError::new(404, "unknown command", "Unknown WebDriver route"));
        }
        if req.method == "DELETE" && parts.len() == 2 {
            if !self.session.as_ref().is_some_and(|s| s.id == parts[1]) {
                return Err(WdError::new(404, "invalid session id", "No active session has this ID"));
            }
            self.session.take();
            return Ok(Value::Null);
        }
        let session = self.session.as_mut().filter(|s| s.id == parts[1])
            .ok_or_else(|| WdError::new(404, "invalid session id", "No active session has this ID"))?;
        session.last_used = Instant::now();
        let budget = command_budget_ms(&req.method, &parts, session);
        #[cfg(test)]
        let budget = budget.min(50);
        let watchdog = session.page().js.as_ref()
            .map(|js| js.arm_execution_watchdog(Some(Duration::from_millis(budget))));
        let result = session.command(&req.method, &parts, &req.body).await;
        if watchdog.is_some_and(|token| token.stop()) {
            session.page().cancel_v8_termination();
            return Err(WdError::new(500,
                if parts.get(2) == Some(&"execute") { "script timeout" } else { "timeout" },
                "WebDriver command exceeded its execution deadline"));
        }
        result
    }
}

async fn read_request(stream: &mut TcpStream, port: u16) -> Result<Request, WdError> {
    let mut bytes = Vec::new();
    let header_end = loop {
        if bytes.len() >= MAX_HEADERS {
            return Err(WdError::invalid("Request headers exceed 64 KiB"));
        }
        let mut chunk = [0u8; 4096];
        let n = stream.read(&mut chunk).await.map_err(|e| WdError::invalid(e.to_string()))?;
        if n == 0 { return Err(WdError::invalid("Incomplete HTTP request")); }
        bytes.extend_from_slice(&chunk[..n]);
        if let Some(pos) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8(bytes[..header_end].to_vec())
        .map_err(|_| WdError::invalid("Invalid HTTP headers"))?;
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut request_line = first.split_whitespace();
    let method = request_line.next().unwrap_or("");
    let path = request_line.next().unwrap_or("");
    if !matches!(method, "GET" | "POST" | "DELETE") || !path.starts_with('/') || request_line.next() != Some("HTTP/1.1") {
        return Err(WdError::invalid("Invalid HTTP request line"));
    }
    let mut length = None;
    let mut host = None;
    for line in lines {
        if line.is_empty() { continue; }
        let (name, value) = line.split_once(':').ok_or_else(|| WdError::invalid("Invalid HTTP header"))?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() { return Err(WdError::invalid("Duplicate Content-Length")); }
            length = Some(value.parse::<usize>().map_err(|_| WdError::invalid("Invalid Content-Length"))?);
        } else if name.eq_ignore_ascii_case("host") {
            if host.replace(value.to_string()).is_some() { return Err(WdError::invalid("Duplicate Host")); }
        } else if name.eq_ignore_ascii_case("origin") || name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(WdError::invalid("Browser origins and transfer encodings are not accepted"));
        }
    }
    if host.as_deref() != Some(&format!("127.0.0.1:{port}")) &&
        host.as_deref() != Some(&format!("localhost:{port}")) {
        return Err(WdError::invalid("Host must be loopback"));
    }
    let length = length.unwrap_or(0);
    if length > MAX_BODY { return Err(WdError::invalid("Request body exceeds 1 MiB")); }
    while bytes.len() - header_end < length {
        let mut chunk = [0u8; 4096];
        let n = stream.read(&mut chunk).await.map_err(|e| WdError::invalid(e.to_string()))?;
        if n == 0 { return Err(WdError::invalid("Incomplete HTTP body")); }
        bytes.extend_from_slice(&chunk[..n]);
    }
    let body = if length == 0 { Value::Null } else {
        serde_json::from_slice(&bytes[header_end..header_end + length])
            .map_err(|_| WdError::invalid("Request body must be JSON"))?
    };
    Ok(Request { method: method.to_string(), path: path.to_string(), body })
}

async fn respond(stream: &mut TcpStream, status: u16, value: Value) -> std::io::Result<()> {
    let body = json!({"value": value}).to_string();
    let reason = match status {
        200 => "OK", 400 => "Bad Request", 404 => "Not Found", 500 => "Internal Server Error",
        _ => "Error",
    };
    let head = format!("HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.shutdown().await
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

pub async fn run(
    port: u16, proxy: Option<String>, stealth: bool, user_agent: Option<String>,
    storage_dir: Option<PathBuf>, allow_private_network: bool,
    platform: obscura_net::StealthPlatform,
) -> anyhow::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    tracing::info!("WebDriver listening on {}", listener.local_addr()?);
    let port = listener.local_addr()?.port();
    let mut server = Server { proxy, stealth, user_agent, storage_dir, allow_private_network, platform, session: None };
    let mut pump_armed = false;
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        if server.session.as_ref().is_some_and(|session| session.last_used.elapsed() >= SESSION_IDLE) {
            server.session.take();
            pump_armed = false;
        }
        let accepted = if pump_armed {
            tokio::select! {
                biased;
                _ = &mut shutdown => {
                    tracing::info!("WebDriver shutting down, flushing session storage");
                    return Ok(());
                }
                accepted = listener.accept() => accepted?,
                turn = async {
                    server.session.as_mut().expect("armed pump has a session")
                        .page().run_autonomous_event_loop_turn().await
                } => {
                    match turn {
                        Ok(idle) => pump_armed = !idle,
                        Err(error) => {
                            tracing::warn!(%error, "WebDriver page event loop stopped");
                            pump_armed = false;
                        }
                    }
                    tokio::task::yield_now().await;
                    continue;
                }
                _ = tokio::time::sleep(Duration::from_secs(60)) => {
                    if server.session.as_ref().is_some_and(|session| session.last_used.elapsed() >= SESSION_IDLE) {
                        server.session.take();
                        pump_armed = false;
                    }
                    continue;
                }
            }
        } else {
            tokio::select! {
                biased;
                _ = &mut shutdown => {
                    tracing::info!("WebDriver shutting down, flushing session storage");
                    return Ok(());
                }
                result = tokio::time::timeout(Duration::from_secs(60), listener.accept()) => {
                    match result {
                        Ok(result) => result?,
                        Err(_) => {
                            if server.session.as_ref().is_some_and(|session| session.last_used.elapsed() >= SESSION_IDLE) {
                                server.session.take();
                            }
                            continue;
                        }
                    }
                }
            }
        };
        let (mut stream, _) = accepted;
        if server.session.as_ref().is_some_and(|session| session.last_used.elapsed() >= SESSION_IDLE) {
            server.session.take();
        }
        let result = tokio::time::timeout(Duration::from_secs(70), async {
            let request = read_request(&mut stream, port).await?;
            server.handle(request).await
        }).await.unwrap_or_else(|_| Err(WdError::new(500, "timeout", "WebDriver command timed out")));
        let (status, value) = match result {
            Ok(value) => (200, value),
            Err(error) => (error.status, error.value()["value"].clone()),
        };
        let _ = tokio::time::timeout(Duration::from_secs(10), respond(&mut stream, status, value)).await;
        pump_armed = server.session.as_mut().is_some_and(|session| session.page().has_js());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn server_with_markup(markup: &str) -> (Server, String) {
        let mut server = Server {
            proxy: None, stealth: false, user_agent: None, storage_dir: None,
            allow_private_network: false, platform: Default::default(), session: None,
        };
        server.handle(Request {
            method: "POST".into(), path: "/session".into(),
            body: json!({"capabilities": {"alwaysMatch": {"browserName": "obscura"}}}),
        }).await.unwrap();
        let id = server.session.as_ref().unwrap().id.clone();
        server.session.as_mut().unwrap().page().evaluate_script(
            &format!("document.body.innerHTML = {}", json!(markup)),
        ).unwrap();
        (server, id)
    }

    async fn find_id(server: &mut Server, session: &str, id: &str) -> String {
        let element = server.handle(Request {
            method: "POST".into(), path: format!("/session/{session}/element"),
            body: json!({"using": "css selector", "value": format!("#{id}")}),
        }).await.unwrap();
        element[ELEMENT_KEY].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn element_name_returns_qualified_name() {
        let (mut server, session) = server_with_markup("<input id=field><svg><rect id=shape></rect></svg>").await;
        for (id, expected) in [("field", "input"), ("shape", "rect")] {
            let element = find_id(&mut server, &session, id).await;
            let name = server.handle(Request {
                method: "GET".into(), path: format!("/session/{session}/element/{element}/name"),
                body: Value::Null,
            }).await.unwrap();
            assert_eq!(name, expected);
        }
    }

    #[tokio::test]
    async fn element_rect_returns_document_coordinates_after_scrolling() {
        let (mut server, session) = server_with_markup(
            "<div style='height:2000px'></div><div id=box style='position:absolute;left:42px;top:155px;width:80px;height:25px'></div>",
        ).await;
        let element = find_id(&mut server, &session, "box").await;
        server.session.as_mut().unwrap().page().evaluate_script(
            "scrollTo(0, 75); Element.prototype.getBoundingClientRect = function() { throw Error('author override'); }",
        ).unwrap();
        let rect = server.handle(Request {
            method: "GET".into(), path: format!("/session/{session}/element/{element}/rect"),
            body: Value::Null,
        }).await.unwrap();
        for (name, expected) in [("x", 42.0), ("y", 155.0), ("width", 80.0), ("height", 25.0)] {
            assert_eq!(rect[name].as_f64(), Some(expected), "{name}: {rect}");
        }
    }

    #[tokio::test]
    async fn element_css_value_uses_computed_style_without_author_overrides() {
        let (mut server, session) = server_with_markup(
            "<style>#box { font-size:13px; color:rgb(12, 34, 56) }</style><div id=box>Text</div>",
        ).await;
        let element = find_id(&mut server, &session, "box").await;
        server.session.as_mut().unwrap().page().evaluate_script(
            "window.getComputedStyle = function() { throw Error('author override'); }",
        ).unwrap();
        for (name, expected) in [("font-size", "13px"), ("color", "rgb(12, 34, 56)"), ("--missing", "")] {
            let value = server.handle(Request {
                method: "GET".into(), path: format!("/session/{session}/element/{element}/css/{name}"),
                body: Value::Null,
            }).await.unwrap();
            assert_eq!(value, expected, "{name}");
        }
    }

    #[tokio::test]
    async fn element_enabled_respects_disabled_fieldset_and_legend() {
        let (mut server, session) = server_with_markup(
            "<input id=normal><input id=disabled disabled><div id=plain disabled></div>\
             <fieldset disabled><legend><input id=exempt></legend><input id=inherited></fieldset>\
             <select disabled><optgroup id=group><option id=option>choice</option></optgroup></select>\
             <select><optgroup disabled><option id=groupOption>choice</option></optgroup></select>",
        ).await;
        for (id, expected) in [
            ("normal", true), ("disabled", false), ("plain", true),
            ("exempt", true), ("inherited", false), ("group", false),
            ("option", false), ("groupOption", false),
        ] {
            let element = find_id(&mut server, &session, id).await;
            let enabled = server.handle(Request {
                method: "GET".into(), path: format!("/session/{session}/element/{element}/enabled"),
                body: Value::Null,
            }).await.unwrap();
            assert_eq!(enabled, expected, "{id}");
        }
    }

    #[tokio::test]
    async fn element_selected_uses_live_check_and_option_state() {
        let (mut server, session) = server_with_markup(
            "<input id=check type=checkbox checked><input id=text>\
             <select><option id=first>first</option><option id=second selected>second</option></select>\
             <select><option id=implicit>implicit</option><option>other</option></select>",
        ).await;
        let check = find_id(&mut server, &session, "check").await;
        let text = find_id(&mut server, &session, "text").await;
        let first = find_id(&mut server, &session, "first").await;
        let second = find_id(&mut server, &session, "second").await;
        let implicit = find_id(&mut server, &session, "implicit").await;
        for (element, expected) in [
            (&check, true), (&text, false), (&first, false), (&second, true), (&implicit, true),
        ] {
            let selected = server.handle(Request {
                method: "GET".into(), path: format!("/session/{session}/element/{element}/selected"),
                body: Value::Null,
            }).await.unwrap();
            assert_eq!(selected, expected);
        }
        server.session.as_mut().unwrap().page().evaluate_script(
            "document.getElementById('check').checked=false; document.getElementById('first').selected=true; document.getElementById('second').selected=false",
        ).unwrap();
        for element in [&check, &second] {
            let selected = server.handle(Request {
                method: "GET".into(), path: format!("/session/{session}/element/{element}/selected"),
                body: Value::Null,
            }).await.unwrap();
            assert_eq!(selected, false);
        }
        let selected = server.handle(Request {
            method: "GET".into(), path: format!("/session/{session}/element/{first}/selected"),
            body: Value::Null,
        }).await.unwrap();
        assert_eq!(selected, true);
    }

    #[tokio::test]
    async fn clear_resets_editable_content_and_rejects_immutable_controls() {
        let (mut server, session) = server_with_markup(
            "<input id=text value=abc><textarea id=area>abc</textarea>\
             <div id=editable contenteditable>abc</div><input id=readonly readonly value=abc>\
             <input id=disabled disabled value=abc><input id=check type=checkbox checked>\
             <input id=file type=file><input id=range type=range><input id=color type=color>",
        ).await;
        server.session.as_mut().unwrap().page().evaluate_script(
            "globalThis.clearEvents=[]; for (const id of ['text','area','editable']) \
             document.getElementById(id).addEventListener('change', () => clearEvents.push(id))",
        ).unwrap();
        for id in ["text", "area", "editable"] {
            let element = find_id(&mut server, &session, id).await;
            let result = server.handle(Request {
                method: "POST".into(), path: format!("/session/{session}/element/{element}/clear"),
                body: Value::Null,
            }).await.unwrap();
            assert_eq!(result, Value::Null);
            let value = server.handle(Request {
                method: "POST".into(), path: format!("/session/{session}/execute/sync"),
                body: json!({"script": "return arguments[0].value ?? arguments[0].innerHTML", "args": [{"element-6066-11e4-a52e-4f735466cecf": element}]}),
            }).await.unwrap();
            assert_eq!(value, "", "{id}");
        }
        let events = server.handle(Request {
            method: "POST".into(), path: format!("/session/{session}/execute/sync"),
            body: json!({"script": "return clearEvents.join(',')", "args": []}),
        }).await.unwrap();
        assert_eq!(events, "text,area");
        for id in ["readonly", "disabled", "check"] {
            let element = find_id(&mut server, &session, id).await;
            let error = server.handle(Request {
                method: "POST".into(), path: format!("/session/{session}/element/{element}/clear"),
                body: Value::Null,
            }).await.unwrap_err();
            assert_eq!(error.code, "invalid element state", "{id}");
        }
        for id in ["file", "range", "color"] {
            let element = find_id(&mut server, &session, id).await;
            let error = server.handle(Request {
                method: "POST".into(), path: format!("/session/{session}/element/{element}/clear"),
                body: Value::Null,
            }).await.unwrap_err();
            assert_eq!(error.code, "unsupported operation", "{id}");
        }
    }

    #[tokio::test]
    async fn clear_ignores_author_overridden_element_methods_and_value_setter() {
        let (mut server, session) = server_with_markup("<input id=text value=abc>").await;
        server.session.as_mut().unwrap().page().evaluate_script(
            "globalThis.nativeValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value'); \
             Object.defineProperty(HTMLInputElement.prototype, 'value', { \
               get() { return 'abc'; }, set() { throw Error('author setter'); }, configurable: true \
             }); \
             for (const method of ['scrollIntoView', 'focus', 'blur', 'dispatchEvent']) \
               Element.prototype[method] = function() { throw Error('author ' + method); };",
        ).unwrap();
        let element = find_id(&mut server, &session, "text").await;
        let result = server.handle(Request {
            method: "POST".into(), path: format!("/session/{session}/element/{element}/clear"),
            body: Value::Null,
        }).await.unwrap();
        assert_eq!(result, Value::Null);
        let value = server.handle(Request {
            method: "POST".into(), path: format!("/session/{session}/execute/sync"),
            body: json!({"script": "return nativeValue.get.call(arguments[0])", "args": [{"element-6066-11e4-a52e-4f735466cecf": element}]}),
        }).await.unwrap();
        assert_eq!(value, "");
    }

    #[tokio::test]
    async fn clear_eligibility_ignores_author_overridden_accessors() {
        let (mut server, session) = server_with_markup(
            "<textarea id=area>abc</textarea><div contenteditable><span id=child>abc</span></div>",
        ).await;
        server.session.as_mut().unwrap().page().evaluate_script(
            "Object.defineProperty(document.getElementById('area'), 'readOnly', {get(){return true}}); \
             const child = document.getElementById('child'); \
             child.getAttribute = function(){return null}; \
             Object.defineProperty(child, 'parentElement', {get(){return null}});",
        ).unwrap();
        for id in ["area", "child"] {
            let element = find_id(&mut server, &session, id).await;
            let result = server.handle(Request {
                method: "POST".into(), path: format!("/session/{session}/element/{element}/clear"),
                body: Value::Null,
            }).await.unwrap();
            assert_eq!(result, Value::Null, "{id}");
        }
    }

    #[tokio::test]
    async fn tag_name_plural_and_nested_find_preserve_scope() {
        let (mut server, id) = server_with_markup(
            "<form><input id=a><input id=b></form><input id=c>",
        ).await;
        let all = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/elements"),
            body: json!({"using": "tag name", "value": "input"}),
        }).await.unwrap();
        assert_eq!(all.as_array().unwrap().len(), 3);
        let form = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "tag name", "value": "form"}),
        }).await.unwrap();
        let form_id = form[ELEMENT_KEY].as_str().unwrap();
        let nested = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element/{form_id}/elements"),
            body: json!({"using": "tag name", "value": "input"}),
        }).await.unwrap();
        assert_eq!(nested.as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn link_text_matches_rendered_text_and_partial_substrings() {
        let (mut server, id) = server_with_markup(
            "<a id=first href=/one>Official <span>Page</span></a>\
             <a id=hidden style='display:none' href=/hidden>Official Page</a>\
             <a id=second href=/two>Other Page</a>",
        ).await;
        let exact = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/elements"),
            body: json!({"using": "link text", "value": "Official Page"}),
        }).await.unwrap();
        assert_eq!(exact.as_array().unwrap().len(), 1);
        let first_id = exact[0][ELEMENT_KEY].as_str().unwrap();
        let found = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/{first_id}/attribute/id"),
            body: Value::Null,
        }).await.unwrap();
        assert_eq!(found, "first");
        let partial = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/elements"),
            body: json!({"using": "partial link text", "value": "Page"}),
        }).await.unwrap();
        assert_eq!(partial.as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn link_text_lookup_respects_element_and_shadow_roots() {
        let (mut server, id) = server_with_markup(
            "<a id=outside>Target</a><section id=scope><a id=inside>Target</a></section><div id=host></div>",
        ).await;
        server.session.as_mut().unwrap().page().evaluate_script(
            "document.querySelector('#host').attachShadow({mode:'open'}).innerHTML='<a id=shadow>Target</a>'",
        ).unwrap();
        let scope = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#scope"}),
        }).await.unwrap();
        let scope_id = scope[ELEMENT_KEY].as_str().unwrap();
        let nested = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element/{scope_id}/elements"),
            body: json!({"using": "link text", "value": "Target"}),
        }).await.unwrap();
        assert_eq!(nested.as_array().unwrap().len(), 1);
        let host = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#host"}),
        }).await.unwrap();
        let host_id = host[ELEMENT_KEY].as_str().unwrap();
        let shadow = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/{host_id}/shadow"),
            body: Value::Null,
        }).await.unwrap();
        let root_id = shadow["shadow-6066-11e4-a52e-4f735466cecf"].as_str().unwrap();
        let inside = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/shadow/{root_id}/elements"),
            body: json!({"using": "partial link text", "value": "arg"}),
        }).await.unwrap();
        assert_eq!(inside.as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn link_text_excludes_visibility_hidden_anchor_text() {
        let (mut server, id) = server_with_markup(
            "<a id=shown>Open</a><a id=hidden style='visibility:hidden'>Secret</a>",
        ).await;
        let shown = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/elements"),
            body: json!({"using": "link text", "value": "Open"}),
        }).await.unwrap();
        assert_eq!(shown.as_array().unwrap().len(), 1);
        for (using, value) in [("link text", "Secret"), ("partial link text", "Sec")] {
            let hidden = server.handle(Request {
                method: "POST".into(), path: format!("/session/{id}/elements"),
                body: json!({"using": using, "value": value}),
            }).await.unwrap();
            assert!(hidden.as_array().unwrap().is_empty(), "{using} matched hidden text");
        }
    }

    #[tokio::test]
    async fn link_text_ignores_author_overridden_rendered_text_helpers() {
        let (mut server, id) = server_with_markup("<a id=shown>Open</a><a id=other>Other</a>").await;
        server.session.as_mut().unwrap().page().evaluate_script(
            "globalThis.getComputedStyle = () => ({display:'none'}); \
             globalThis._wrap = () => document.body; \
             globalThis.ShadowRoot = 1; globalThis.WeakMap = null; \
             Object.defineProperty(Element.prototype, 'innerText', {get(){return 'Other'}, configurable:true})",
        ).unwrap();
        let shown = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/elements"),
            body: json!({"using": "link text", "value": "Open"}),
        }).await.unwrap();
        assert_eq!(shown.as_array().unwrap().len(), 1);
        let element_id = shown[0][ELEMENT_KEY].as_str().unwrap();
        let found = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/{element_id}/attribute/id"),
            body: Value::Null,
        }).await.unwrap();
        assert_eq!(found, "shown");
    }

    #[tokio::test]
    async fn script_argument_resolves_nested_element_reference() {
        let (mut server, id) = server_with_markup("<input id=a>").await;
        let element = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#a"}),
        }).await.unwrap();
        let result = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/execute/sync"),
            body: json!({"script": "return arguments[0].item[0].id",
                "args": [{"item": [element]}]}),
        }).await.unwrap();
        assert_eq!(result, "a");
    }

    #[tokio::test]
    async fn script_dom_result_is_not_silently_serialized_as_json() {
        let (mut server, id) = server_with_markup("<input id=a>").await;
        for script in [
            "return document.querySelector('#a')",
            "return {node: document.querySelector('#a')}",
        ] {
            let error = server.handle(Request {
                method: "POST".into(), path: format!("/session/{id}/execute/sync"),
                body: json!({"script": script, "args": []}),
            }).await.unwrap_err();
            assert_eq!(error.code, "unsupported operation", "{error:?}");
        }
    }

    #[tokio::test]
    async fn script_plain_object_and_array_results_are_explicitly_unsupported() {
        let (mut server, id) = server_with_markup("").await;
        let primitive = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/execute/sync"),
            body: json!({"script": "return 40 + 2", "args": []}),
        }).await.unwrap();
        assert_eq!(primitive.as_f64(), Some(42.0));
        for script in ["return {a: 1}", "return [1, 2]"] {
            let error = server.handle(Request {
                method: "POST".into(), path: format!("/session/{id}/execute/sync"),
                body: json!({"script": script, "args": []}),
            }).await.unwrap_err();
            assert_eq!(error.code, "unsupported operation");
        }
    }

    #[tokio::test]
    async fn element_attribute_property_and_displayed_routes_use_live_element() {
        let (mut server, id) = server_with_markup(
            "<input id=a class=redbox value=initial><div id=b style='display:none'>Hidden</div>\
             <div style='visibility:hidden'><span id=c style='visibility:visible'>Visible</span></div>",
        ).await;
        let element = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#a"}),
        }).await.unwrap();
        let element_id = element[ELEMENT_KEY].as_str().unwrap();
        for (suffix, expected) in [
            ("attribute/class", json!("redbox")),
            ("attribute/missing", Value::Null),
            ("property/value", json!("initial")),
            ("displayed", json!(true)),
        ] {
            let value = server.handle(Request {
                method: "GET".into(), path: format!("/session/{id}/element/{element_id}/{suffix}"),
                body: Value::Null,
            }).await.unwrap();
            assert_eq!(value, expected, "{suffix}");
        }
        let hidden = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#b"}),
        }).await.unwrap();
        let hidden_id = hidden[ELEMENT_KEY].as_str().unwrap();
        let displayed = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/{hidden_id}/displayed"),
            body: Value::Null,
        }).await.unwrap();
        assert_eq!(displayed, json!(false));
        server.session.as_mut().unwrap().page().evaluate_script(
            "document.getElementById('b').style.display = 'block'",
        ).unwrap();
        let displayed = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/{hidden_id}/displayed"),
            body: Value::Null,
        }).await.unwrap();
        assert_eq!(displayed, json!(true));
        let override_visible = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#c"}),
        }).await.unwrap();
        let override_id = override_visible[ELEMENT_KEY].as_str().unwrap();
        let displayed = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/{override_id}/displayed"),
            body: Value::Null,
        }).await.unwrap();
        assert_eq!(displayed, json!(true));
    }

    #[tokio::test]
    async fn displayed_state_resolves_visible_shadow_descendant() {
        let (mut server, id) = server_with_markup("<div id=host></div>").await;
        server.session.as_mut().unwrap().page().evaluate_script(
            "document.getElementById('host').attachShadow({mode:'open'}).innerHTML = '<span id=inside>Visible</span>'",
        ).unwrap();
        let host = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#host"}),
        }).await.unwrap();
        let host_id = host[ELEMENT_KEY].as_str().unwrap();
        let shadow = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/{host_id}/shadow"),
            body: Value::Null,
        }).await.unwrap();
        let shadow_id = shadow["shadow-6066-11e4-a52e-4f735466cecf"].as_str().unwrap();
        let element = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/shadow/{shadow_id}/element"),
            body: json!({"using": "css selector", "value": "#inside"}),
        }).await.unwrap();
        let element_id = element[ELEMENT_KEY].as_str().unwrap();
        let displayed = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/{element_id}/displayed"),
            body: Value::Null,
        }).await.unwrap();
        assert_eq!(displayed, json!(true));
        server.session.as_mut().unwrap().page().evaluate_script(
            "document.getElementById('host').style.display = 'none'",
        ).unwrap();
        let displayed = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/{element_id}/displayed"),
            body: Value::Null,
        }).await.unwrap();
        assert_eq!(displayed, json!(false));
    }

    #[tokio::test]
    async fn click_reaches_button_inside_open_shadow_root() {
        let (mut server, id) = server_with_markup(
            "<div id=host style='position:absolute;left:20px;top:20px;width:140px;height:50px'></div>",
        ).await;
        server.session.as_mut().unwrap().page().evaluate_script(
            "globalThis.shadowClicks = 0; globalThis.hostClicks = 0; \
             document.getElementById('host').addEventListener('click', () => hostClicks++); \
             const root = document.getElementById('host').attachShadow({mode:'open'}); \
             root.innerHTML = '<button id=inside style=\"width:120px;height:40px\">Click</button>'; \
             root.getElementById('inside').addEventListener('click', () => shadowClicks++)",
        ).unwrap();
        let host = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#host"}),
        }).await.unwrap();
        let host_id = host[ELEMENT_KEY].as_str().unwrap();
        let shadow = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/{host_id}/shadow"),
            body: Value::Null,
        }).await.unwrap();
        let shadow_id = shadow["shadow-6066-11e4-a52e-4f735466cecf"].as_str().unwrap();
        let button = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/shadow/{shadow_id}/element"),
            body: json!({"using": "css selector", "value": "#inside"}),
        }).await.unwrap();
        let button_id = button[ELEMENT_KEY].as_str().unwrap();
        server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element/{button_id}/click"),
            body: Value::Null,
        }).await.unwrap();
        let count = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/execute/sync"),
            body: json!({"script": "return shadowClicks", "args": []}),
        }).await.unwrap();
        assert_eq!(count.as_f64(), Some(1.0));
        server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element/{host_id}/click"),
            body: Value::Null,
        }).await.unwrap();
        let host_count = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/execute/sync"),
            body: json!({"script": "return hostClicks", "args": []}),
        }).await.unwrap();
        assert_eq!(host_count.as_f64(), Some(2.0));
    }

    #[tokio::test]
    async fn click_rejects_unrelated_overlay_at_center() {
        let (mut server, id) = server_with_markup(
            "<button id=target style='position:absolute;left:20px;top:20px;width:120px;height:40px'>Click</button>\
             <div id=overlay style='position:absolute;left:20px;top:20px;width:120px;height:40px;z-index:2'>Cover</div>",
        ).await;
        let target = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#target"}),
        }).await.unwrap();
        let target_id = target[ELEMENT_KEY].as_str().unwrap();
        let error = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element/{target_id}/click"),
            body: Value::Null,
        }).await.unwrap_err();
        assert_eq!(error.code, "element click intercepted");
    }

    #[tokio::test]
    async fn click_does_not_trust_author_contains_to_bypass_overlay() {
        let (mut server, id) = server_with_markup(
            "<button id=target style='position:absolute;left:20px;top:20px;width:120px;height:40px'>Click</button>\
             <div id=overlay style='position:absolute;left:20px;top:20px;width:120px;height:40px;z-index:2'>Cover</div>",
        ).await;
        let target = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#target"}),
        }).await.unwrap();
        let target_id = target[ELEMENT_KEY].as_str().unwrap();
        server.session.as_mut().unwrap().page().evaluate_script(
            "globalThis.clicks = 0; document.getElementById('overlay').onclick = () => clicks++; \
             Element.prototype.contains = () => true",
        ).unwrap();
        let error = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element/{target_id}/click"),
            body: Value::Null,
        }).await.unwrap_err();
        assert_eq!(error.code, "element click intercepted");
        let count = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/execute/sync"),
            body: json!({"script": "return clicks", "args": []}),
        }).await.unwrap();
        assert_eq!(count.as_f64(), Some(0.0));
    }

    #[tokio::test]
    async fn click_ignores_author_overrides_of_dom_ancestry_methods() {
        let (mut server, id) = server_with_markup(
            "<button id=target style='position:absolute;left:20px;top:20px;width:140px;height:50px'>\
             <span style='display:block;width:100%;height:100%'>Click</span></button>",
        ).await;
        let target = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#target"}),
        }).await.unwrap();
        let target_id = target[ELEMENT_KEY].as_str().unwrap();
        server.session.as_mut().unwrap().page().evaluate_script(
            "globalThis.clicks = 0; document.getElementById('target').onclick = () => clicks++; \
             Element.prototype.contains = () => false; Node.prototype.getRootNode = () => null",
        ).unwrap();
        server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element/{target_id}/click"),
            body: Value::Null,
        }).await.unwrap();
        let count = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/execute/sync"),
            body: json!({"script": "return clicks", "args": []}),
        }).await.unwrap();
        assert_eq!(count.as_f64(), Some(1.0));
    }

    #[tokio::test]
    async fn click_dispatch_uses_native_hit_target_when_point_api_is_overridden() {
        let (mut server, id) = server_with_markup(
            "<button id=target style='position:absolute;left:20px;top:20px;width:120px;height:40px'>Target</button>\
             <button id=other style='position:absolute;left:200px;top:20px;width:120px;height:40px'>Other</button>",
        ).await;
        let target = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#target"}),
        }).await.unwrap();
        let target_id = target[ELEMENT_KEY].as_str().unwrap();
        server.session.as_mut().unwrap().page().evaluate_script(
            "globalThis.targetClicks = 0; globalThis.otherClicks = 0; \
             document.getElementById('target').onclick = () => targetClicks++; \
             document.getElementById('other').onclick = () => otherClicks++; \
             document.elementFromPoint = () => document.getElementById('other')",
        ).unwrap();
        server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element/{target_id}/click"),
            body: Value::Null,
        }).await.unwrap();
        let count = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/execute/sync"),
            body: json!({"script": "return targetClicks + ',' + otherClicks", "args": []}),
        }).await.unwrap();
        assert_eq!(count, "1,0");
    }

    #[tokio::test]
    async fn send_keys_rejects_hidden_input_before_dispatching_events() {
        let (mut server, id) = server_with_markup("<input id=a style='display:none' value=initial>").await;
        let element = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#a"}),
        }).await.unwrap();
        let element_id = element[ELEMENT_KEY].as_str().unwrap();
        let error = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element/{element_id}/value"),
            body: json!({"text": "changed"}),
        }).await.unwrap_err();
        assert_eq!(error.code, "element not interactable");
        let value = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/{element_id}/property/value"),
            body: Value::Null,
        }).await.unwrap();
        assert_eq!(value, "initial");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn idle_webdriver_connection_runs_page_timers() {
        async fn post(port: u16, path: &str, body: Value) -> Value {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let body = body.to_string();
            let request = format!(
                "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len(),
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).await.unwrap();
            let body = response.windows(4).position(|bytes| bytes == b"\r\n\r\n").unwrap() + 4;
            serde_json::from_slice(&response[body..]).unwrap()
        }
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let local = tokio::task::LocalSet::new();
        local.run_until(async {
            let server = tokio::task::spawn_local(run(port, None, false, None, None, false, Default::default()));
            tokio::time::sleep(Duration::from_millis(20)).await;
            let created = post(port, "/session", json!({
                "capabilities": {"alwaysMatch": {"browserName": "obscura"}}
            })).await;
            let id = created["value"]["sessionId"].as_str().unwrap();
            let path = format!("/session/{id}/execute/sync");
            post(port, &path, json!({
                "script": "setTimeout(() => document.body.setAttribute('data-done', 'yes'), 50); return null",
                "args": [],
            })).await;
            tokio::time::sleep(Duration::from_millis(120)).await;
            let result = post(port, &path, json!({
                "script": "return document.body.getAttribute('data-done')", "args": [],
            })).await;
            assert_eq!(result["value"], "yes");
            server.abort();
        }).await;
    }

    #[tokio::test]
    async fn set_timeouts_changes_session_values() {
        let (mut server, id) = server_with_markup("").await;
        let result = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/timeouts"),
            body: json!({"implicit": 500, "script": 1000, "pageLoad": 2000}),
        }).await.unwrap();
        assert_eq!(result, Value::Null);
        let timeouts = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/timeouts"), body: Value::Null,
        }).await.unwrap();
        assert_eq!(timeouts, json!({"implicit": 500, "script": 1000, "pageLoad": 2000}));
    }

    #[tokio::test]
    async fn configured_sixty_second_waits_get_watchdog_headroom() {
        let (mut server, _) = server_with_markup("").await;
        let session = server.session.as_mut().unwrap();
        session.implicit_timeout_ms = 60_000;
        session.page_load_timeout_ms = 60_000;
        assert_eq!(command_budget_ms("POST", &["session", "id", "elements"], session), 65_000);
        assert_eq!(command_budget_ms("POST", &["session", "id", "url"], session), 65_000);
    }

    #[tokio::test]
    async fn active_element_returns_focused_native_node() {
        let (mut server, id) = server_with_markup("<input id=a>").await;
        server.session.as_mut().unwrap().page().evaluate_script(
            "document.querySelector('#a').focus()",
        ).unwrap();
        let active = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/active"), body: Value::Null,
        }).await.unwrap();
        let element_id = active[ELEMENT_KEY].as_str().unwrap().to_string();
        let name = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/execute/sync"),
            body: json!({"script": "return arguments[0].id", "args": [active]}),
        }).await.unwrap();
        assert_eq!(name, "a");
        assert!(server.session.as_ref().unwrap().elements.contains_key(&element_id));
    }

    #[tokio::test]
    async fn open_shadow_root_can_scope_element_lookup() {
        let (mut server, id) = server_with_markup("<div id=host></div>").await;
        server.session.as_mut().unwrap().page().evaluate_script(
            "document.querySelector('#host').attachShadow({mode:'open'}).innerHTML='<input id=inside>'",
        ).unwrap();
        let host = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#host"}),
        }).await.unwrap();
        let host_id = host[ELEMENT_KEY].as_str().unwrap();
        let shadow = server.handle(Request {
            method: "GET".into(), path: format!("/session/{id}/element/{host_id}/shadow"),
            body: Value::Null,
        }).await.unwrap();
        let root_id = shadow["shadow-6066-11e4-a52e-4f735466cecf"].as_str().unwrap();
        let inside = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/shadow/{root_id}/element"),
            body: json!({"using": "css selector", "value": "#inside"}),
        }).await.unwrap();
        assert!(inside.get(ELEMENT_KEY).is_some());
    }

    #[tokio::test]
    async fn status_and_session_errors_use_w3c_envelope() {
        let mut server = Server {
            proxy: None, stealth: false, user_agent: None, storage_dir: None,
            allow_private_network: false, platform: Default::default(), session: None,
        };
        let status = server.handle(Request { method: "GET".into(), path: "/status".into(), body: Value::Null }).await.unwrap();
        assert_eq!(status["ready"], true);
        let error = server.handle(Request { method: "GET".into(), path: "/session/missing/title".into(), body: Value::Null }).await.unwrap_err();
        assert_eq!(error.status, 404);
        assert_eq!(error.value()["value"]["error"], "invalid session id");
        let error = server.handle(Request { method: "DELETE".into(), path: "/session/missing".into(), body: Value::Null }).await.unwrap_err();
        assert_eq!(error.status, 404);
        assert_eq!(error.value()["value"]["error"], "invalid session id");
    }

    #[test]
    fn capabilities_match_first_match_without_always_match() {
        assert!(match_capabilities(&json!({"capabilities": {
            "firstMatch": [{"browserName": "firefox"}, {"browserName": "obscura"}]
        }})).is_ok());
        assert!(match_capabilities(&json!({"capabilities": {
            "alwaysMatch": {"browserName": "obscura", "se:remoteUrl": "http://127.0.0.1:4444"}
        }})).is_ok());
        let mismatch = match_capabilities(&json!({"capabilities": {
            "firstMatch": [{"browserName": "chrome"}]
        }})).unwrap_err();
        assert_eq!(mismatch.code, "session not created");
        for extra in [
            json!({"goog:chromeOptions": {"args": ["--disable-web-security"]}}),
            json!({"se:downloadsEnabled": true}),
        ] {
            let mut always = json!({"browserName": "obscura"});
            always.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            assert_eq!(match_capabilities(&json!({"capabilities": {"alwaysMatch": always}}))
                .unwrap_err().code, "session not created");
        }
        let conflict = match_capabilities(&json!({"capabilities": {
            "alwaysMatch": {"browserName": "obscura"},
            "firstMatch": [{"browserName": "obscura"}]
        }})).unwrap_err();
        assert_eq!(conflict.code, "invalid argument");
    }

    #[test]
    fn nested_script_element_arguments_are_identified() {
        assert!(has_element_reference(&json!([{"item": {
            "element-6066-11e4-a52e-4f735466cecf": "element-id"
        }}])));
        assert!(!has_element_reference(&json!([{"item": ["plain", 3]}])));
    }

    #[tokio::test]
    async fn runaway_script_is_terminated_and_session_survives() {
        let mut server = Server {
            proxy: None, stealth: false, user_agent: None, storage_dir: None,
            allow_private_network: false, platform: Default::default(), session: None,
        };
        server.handle(Request {
            method: "POST".into(), path: "/session".into(),
            body: json!({"capabilities": {"alwaysMatch": {"browserName": "obscura"}}}),
        }).await.unwrap();
        let id = server.session.as_ref().unwrap().id.clone();
        let error = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/execute/sync"),
            body: json!({"script": "while (true) {}", "args": []}),
        }).await.unwrap_err();
        assert_eq!(error.code, "script timeout");
        let value = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/execute/sync"),
            body: json!({"script": "return 1 + 1", "args": []}),
        }).await.unwrap();
        assert_eq!(value.as_f64(), Some(2.0));
    }

    #[tokio::test]
    async fn runaway_click_handler_is_terminated_and_session_survives() {
        let mut server = Server {
            proxy: None, stealth: false, user_agent: None, storage_dir: None,
            allow_private_network: false, platform: Default::default(), session: None,
        };
        server.handle(Request {
            method: "POST".into(), path: "/session".into(),
            body: json!({"capabilities": {"alwaysMatch": {"browserName": "obscura"}}}),
        }).await.unwrap();
        let id = server.session.as_ref().unwrap().id.clone();
        server.session.as_mut().unwrap().page().evaluate_script(
            "document.body.innerHTML='<button id=\"b\">go</button>';
             document.querySelector('#b').addEventListener('click',()=>{while(true){}})",
        ).unwrap();
        let element = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element"),
            body: json!({"using": "css selector", "value": "#b"}),
        }).await.unwrap();
        let element_id = element["element-6066-11e4-a52e-4f735466cecf"].as_str().unwrap();
        let error = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/element/{element_id}/click"),
            body: json!({}),
        }).await.unwrap_err();
        assert_eq!(error.code, "timeout", "{error:?}");
        let value = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/execute/sync"),
            body: json!({"script": "return 1 + 1", "args": []}),
        }).await.unwrap();
        assert_eq!(value.as_f64(), Some(2.0));
    }

    #[tokio::test]
    async fn delete_session_persists_local_storage_written_by_script() {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let origin = format!("http://{addr}");
        let server_task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let body = "<html><body>ok</body></html>";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        });

        let mut server = Server {
            proxy: None, stealth: false, user_agent: None,
            storage_dir: Some(dir.path().to_path_buf()),
            allow_private_network: true, platform: Default::default(), session: None,
        };
        server.handle(Request {
            method: "POST".into(), path: "/session".into(),
            body: json!({"capabilities": {"alwaysMatch": {"browserName": "obscura"}}}),
        }).await.unwrap();
        let id = server.session.as_ref().unwrap().id.clone();

        server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/url"),
            body: json!({"url": format!("{origin}/")}),
        }).await.unwrap();
        server_task.await.unwrap();

        let stored = server.handle(Request {
            method: "POST".into(), path: format!("/session/{id}/execute/sync"),
            body: json!({"script": "localStorage.setItem('wd_key', 'wd_value'); return localStorage.getItem('wd_key');", "args": []}),
        }).await.unwrap();
        assert_eq!(stored, json!("wd_value"));

        server.handle(Request {
            method: "DELETE".into(), path: format!("/session/{id}"),
            body: json!({}),
        }).await.unwrap();

        let reloaded = BrowserContext::with_storage("reloaded".into(), Some(dir.path().to_path_buf()));
        assert_eq!(reloaded.local_storage.get(&origin, "wd_key").as_deref(), Some("wd_value"));
    }
}
