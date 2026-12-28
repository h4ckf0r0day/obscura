use obscura_browser::lifecycle::WaitUntil;
use obscura_browser::page::PendingNavigationOutcome;
use obscura_js::runtime::RemoteObjectInfo;
use serde_json::{json, Value};

use crate::dispatch::CdpContext;

pub(crate) struct DeferredEvaluation {
    pub(crate) page_id: String,
    pending: obscura_js::runtime::PendingCdpEvaluation,
    return_by_value: bool,
    pub(crate) deadline: tokio::time::Instant,
    command_deadline: Option<tokio::time::Instant>,
    timeout_ms: u64,
    method: String,
}

impl DeferredEvaluation {
    pub(crate) fn ready(&self, ctx: &mut CdpContext) -> bool {
        if tokio::time::Instant::now() >= self.deadline { return true; }
        let Some(js) = ctx.get_page_mut(&self.page_id).and_then(|page| page.js.as_mut()) else { return true; };
        !js.has_cdp_evaluation(&self.pending) || js.cdp_evaluation_ready(&self.pending)
    }

    pub(crate) async fn finish(self, ctx: &mut CdpContext, session_id: &Option<String>) -> Result<Value, String> {
        let js = ctx.get_page_mut(&self.page_id).and_then(|page| page.js.as_mut())
            .ok_or("Execution context was destroyed")?;
        if !js.has_cdp_evaluation(&self.pending) {
            js.cancel_cdp_evaluation(self.pending);
            return Err("Execution context was destroyed".into());
        }
        let remaining = self.command_deadline.map(|deadline| deadline.saturating_duration_since(tokio::time::Instant::now()));
        if remaining.is_some_and(|budget| budget.is_zero()) {
            js.cancel_cdp_evaluation(self.pending);
            return Err("Runtime evaluation exceeded its command budget".into());
        }
        if !js.cdp_evaluation_ready(&self.pending) {
            js.cancel_cdp_evaluation(self.pending);
            return Err(format!("Runtime.{} promise did not settle within {}ms", self.method, self.timeout_ms));
        }
        let watchdog = js.arm_execution_watchdog(remaining);
        let result = match js.finish_cdp_evaluation(self.pending, self.return_by_value) {
            Ok(info) => emit_post_eval_nav(ctx, session_id).await.map(|_| evaluation_reply(info)),
            Err(error) => Err(error),
        };
        if watchdog.stop() {
            if let Some(js) = ctx.get_page_mut(&self.page_id).and_then(|page| page.js.as_mut()) {
                js.cancel_termination();
            }
            return Err("Runtime result serialization was terminated".into());
        }
        result
    }
}

pub(crate) async fn start_awaited_evaluation(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
    command_budget_ms: u64,
) -> Result<Option<DeferredEvaluation>, String> {
    let field = if method == "evaluate" { "contextId" } else { "executionContextId" };
    let (frame_id, context_id) = validate_context(params, field, ctx, session_id, method)?;
    let return_by_value = params.get("returnByValue").and_then(Value::as_bool).unwrap_or(false);
    let timeout_ms = params.get("timeout").and_then(Value::as_u64).unwrap_or(30_000);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    let command_deadline = (command_budget_ms != 0).then(|| tokio::time::Instant::now() + std::time::Duration::from_millis(command_budget_ms));
    let deadline = command_deadline.map_or(deadline, |command| deadline.min(command));
    let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
    let Some(js) = page.js.as_mut() else { return Ok(None); };
    js.set_cdp_context_id(context_id);
    let evaluation = if method == "evaluate" {
        js.start_cdp_evaluation_in_frame(
            frame_id, params.get("expression").and_then(Value::as_str).ok_or("expression required")?,
            return_by_value, true,
        )?
    } else {
        js.start_cdp_call_in_frame(
            frame_id,
            params.get("functionDeclaration").and_then(Value::as_str).unwrap_or("() => undefined"),
            params.get("objectId").and_then(Value::as_str),
            params.get("arguments").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]),
            return_by_value, true,
        )?
    };
    let obscura_js::runtime::CdpEvaluation::Pending(pending) = evaluation else {
        return Err("Awaited evaluation did not create a pending record".into());
    };
    // Finish this task's promise reactions before a script-initiated navigation.
    js.resolve_promises_until(|js| js.cdp_evaluation_ready(&pending), 0).await;
    Ok(Some(DeferredEvaluation {
        page_id: page.id.clone(), pending, return_by_value, deadline, command_deadline, timeout_ms, method: method.into(),
    }))
}

async fn with_live_peers<'a, F, Fut>(
    ctx: &'a mut CdpContext,
    session_id: &Option<String>,
    command: F,
) -> Result<RemoteObjectInfo, String>
where
    F: FnOnce(&'a mut obscura_browser::Page) -> Fut,
    Fut: std::future::Future<Output = Result<RemoteObjectInfo, String>>,
{
    if ctx.pages.len() == 1 {
        return command(ctx.get_session_page_mut(session_id).ok_or("No page")?).await;
    }
    let id = ctx.get_session_page_mut(session_id).ok_or("No page")?.id.clone();
    let index = ctx.pages.iter().position(|page| page.id == id).ok_or("No page")?;
    let (before, remaining) = ctx.pages.split_at_mut(index);
    let (page, after) = remaining.split_first_mut().ok_or("No page")?;
    let command = command(page);
    let peers = async {
        let mut idle = std::collections::HashSet::new();
        loop {
            let all_idle = match crate::server::pump_page_event_loops(before.iter_mut().chain(after.iter_mut()), &mut idle).await {
                Ok(idle) => idle,
                Err(error) => return error,
            };
            if all_idle {
                // Foreground and peer futures share this task's waker. Park
                // idle peers until it wakes again, without a polling timer.
                let mut parked = false;
                std::future::poll_fn(|_| {
                    if parked { std::task::Poll::Ready(()) }
                    else { parked = true; std::task::Poll::Pending }
                }).await;
            } else {
                tokio::task::yield_now().await;
            }
        }
    };
    tokio::select! {
        biased;
        result = command => result,
        error = peers => Err(error),
    }
}

pub(crate) fn execution_context_created_event(
    context: &crate::dispatch::ExecutionContextRecord,
    session_id: Option<String>,
) -> crate::types::CdpEvent {
    crate::types::CdpEvent {
        method: "Runtime.executionContextCreated".to_string(),
        params: json!({
            "context": {
                "id": context.id,
                "origin": context.origin,
                "name": context.world_name,
                "uniqueId": context.unique_id,
                "auxData": {
                    "isDefault": context.is_default,
                    "type": if context.is_default { "default" } else { "isolated" },
                    "frameId": context.frame_id,
                }
            }
        }),
        session_id,
    }
}

/// Whether a binding name is a plain JS identifier and therefore safe to
/// interpolate into the generated shim / teardown scripts. Chromium bindings
/// are identifiers; anything else (quotes, brackets, spaces, operators) could
/// break out of the surrounding string literal and inject arbitrary JS into the
/// page. `Runtime.addBinding` always enforced this, but `Runtime.removeBinding`
/// did not, so a crafted name escaped `delete globalThis['{name}']` and ran in
/// the page context. Both handlers now share this guard.
fn is_valid_binding_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
        && !name.chars().next().unwrap_or('0').is_ascii_digit()
}

/// Drain pending JS-initiated navigation (form.submit, location.assign, etc),
/// then emit the same CDP nav-event sequence Page.navigate emits so
/// Puppeteer's waitForNavigation / Playwright's wait_for_url resolves.
/// Without this, in-page navigations look like Runtime.evaluate finishing
/// to clients and they hang waiting for a frameNavigated that never fires.
async fn emit_post_eval_nav(
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<(), String> {
    let server_managed_navigation = ctx.intercept_tx.is_some();
    let page = ctx
        .get_session_page_mut(session_id)
        .ok_or("No page")?;
    // The connection processor owns the Fetch reply channel. Let it perform
    // document navigation outside dispatch so destination requests can resume.
    let pending = page.has_pending_navigation();
    if server_managed_navigation && pending {
        return Ok(());
    }
    let previous_document = if pending { page.with_dom(|dom| dom.form_cache_generation_handle()) } else { None };
    let navigation = page
        .process_pending_navigation_outcome()
        .await
        .map_err(|e| e.to_string());
    if matches!(navigation, Ok(PendingNavigationOutcome::None)) {
        return Ok(());
    }
    let committed = page.with_dom(|dom| previous_document.as_ref().is_none_or(|previous|
        !std::sync::Arc::ptr_eq(previous, &dom.form_cache_generation_handle()))).unwrap_or(false);
    let page_id = page.id.clone();
    let (frame_id, page_url, page_id, network_events, reached_idle) = {
        let p = ctx.get_page_mut(&page_id).ok_or("No page")?;
        (
            p.frame_id.clone(),
            p.url_string(),
            p.id.clone(),
            p.network_events.drain(..).collect::<Vec<_>>(),
            p.lifecycle.is_network_idle(),
        )
    };
    if matches!(navigation, Ok(PendingNavigationOutcome::SameDocument)) {
        super::page::emit_same_document_navigation(ctx, session_id, &frame_id, &page_url);
        return Ok(());
    }
    let loader_id = format!("loader-{}", uuid::Uuid::new_v4());
    if navigation.is_err() && !committed {
        ctx.pending_events.push(crate::types::CdpEvent {
            method: "Page.frameStoppedLoading".into(),
            params: json!({"frameId": frame_id}),
            session_id: session_id.clone(),
        });
        return Err(navigation.unwrap_err());
    }
    super::page::emit_navigation_events(
        ctx,
        session_id,
        &frame_id,
        &loader_id,
        &page_url,
        &page_id,
        &network_events,
        WaitUntil::Load,
        reached_idle,
    );
    navigation.map(|_| ())
}

pub async fn handle(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    match method {
        "getHeapUsage" => {
            let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
            let js = page.js.as_mut().ok_or("No JavaScript runtime")?;
            let stats = js.heap_statistics();
            Ok(json!({
                "usedSize": stats.used_heap_size(),
                "totalSize": stats.total_heap_size(),
                // Rust-owned DOM storage is not a V8 cppgc heap.
                "embedderHeapUsedSize": 0,
                "backingStorageSize": stats.external_memory(),
            }))
        }
        "enable" => {
            // puppeteer-extra's FrameManager.initialize calls Runtime.enable on
            // the browser-level connection BEFORE any page target exists. Real
            // Chrome replies with `{}` and emits executionContextCreated when
            // a context appears. Returning "No page" here breaks the standard
            // puppeteer connect/newPage flow. If there's no session, succeed
            // silently — the next Target.attachToTarget will set things up.
            if let Some(page_id) = session_id.as_ref()
                .and_then(|session| ctx.sessions.get(session)).cloned()
            {
                let newly_enabled = session_id.as_ref().is_some_and(|session| {
                    ctx.runtime_enabled_sessions.insert(session.clone())
                });
                ctx.refresh_runtime_event_collection(&page_id);
                ctx.ensure_default_context(&page_id);
                if newly_enabled {
                    let events = ctx.contexts_for_page(&page_id)
                        .map(|context| execution_context_created_event(
                            context, session_id.clone(),
                        ))
                        .collect::<Vec<_>>();
                    ctx.pending_events.extend(events);
                }
            }
            Ok(json!({}))
        }
        "disable" => {
            if let Some(session_id) = session_id {
                let page_id = ctx.sessions.get(session_id).cloned();
                ctx.runtime_enabled_sessions.remove(session_id);
                if let Some(page_id) = page_id {
                    ctx.refresh_runtime_event_collection(&page_id);
                }
            }
            Ok(json!({}))
        }
        "evaluate" => {
            let expression = params
                .get("expression")
                .and_then(|v| v.as_str())
                .ok_or("expression required")?;
            let return_by_value = params
                .get("returnByValue")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let (frame_id, context_id) = validate_context(params, "contextId", ctx, session_id, "evaluate")?;

            let await_promise = params
                .get("awaitPromise")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            // CDP `timeout` field (milliseconds). Default to Chrome's
            // protocolTimeout (30s) so long evaluations don't pin the V8 lock
            // indefinitely and starve every other CDP command on the same
            // session.
            let timeout_ms = params
                .get("timeout")
                .and_then(|v| v.as_u64())
                .unwrap_or(30_000);

            let info = match tokio::time::timeout(
                std::time::Duration::from_millis(timeout_ms),
                with_live_peers(ctx, session_id, |page| {
                    if let Some(js) = page.js.as_mut() { js.set_cdp_context_id(context_id); }
                    page.evaluate_for_cdp_in_frame_with_timeout(
                        frame_id, expression, return_by_value, await_promise, timeout_ms,
                    )
                }),
            )
            .await
            {
                Ok(Ok(info)) => info,
                Ok(Err(error)) => return Err(error),
                Err(_) => {
                    return Err(format!(
                        "Runtime.evaluate exceeded {timeout_ms}ms timeout"
                    ));
                }
            };
            emit_post_eval_nav(ctx, session_id).await?;

            Ok(evaluation_reply(info))
        }
        "callFunctionOn" => {
            let function_declaration = params
                .get("functionDeclaration")
                .and_then(|v| v.as_str())
                .unwrap_or("() => undefined");
            let return_by_value = params
                .get("returnByValue")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let await_promise = params
                .get("awaitPromise")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let object_id = params.get("objectId").and_then(|v| v.as_str());
            let arguments = params
                .get("arguments")
                .and_then(|v| v.as_array())
                .map(|a| a.to_vec())
                .unwrap_or_default();

            // #51: validate executionContextId the same way Runtime.evaluate
            // does. CDP names this field `executionContextId` on
            // callFunctionOn (not `contextId`); a request may omit it when
            // `objectId` is supplied — in that case context validation is a
            // no-op and the native call uses the handle's recorded evaluation realm.
            let (frame_id, context_id) = validate_context(params, "executionContextId", ctx, session_id, "callFunctionOn")?;

            // Keep awaitPromise alive for the same command budget as evaluate.
            // Playwright implements waits with callFunctionOn on some utility
            // paths, so a shorter hidden cap makes the client return before the
            // requested browser timer fires.
            let timeout_ms = params
                .get("timeout")
                .and_then(|v| v.as_u64())
                .unwrap_or(30_000);

            let info = match tokio::time::timeout(
                std::time::Duration::from_millis(timeout_ms),
                with_live_peers(ctx, session_id, |page| {
                    if let Some(js) = page.js.as_mut() { js.set_cdp_context_id(context_id); }
                    page.call_function_on_for_cdp_in_frame_with_timeout(
                        frame_id, function_declaration, object_id, &arguments,
                        return_by_value, await_promise, timeout_ms,
                    )
                }),
            )
            .await
            {
                Ok(Ok(info)) => info,
                Ok(Err(error)) => return Err(error),
                Err(_) => {
                    return Err(format!(
                        "Runtime.callFunctionOn exceeded {timeout_ms}ms timeout"
                    ));
                }
            };
            emit_post_eval_nav(ctx, session_id).await?;

            Ok(evaluation_reply(info))
        }
        "getProperties" => {
            // Puppeteer's $$() flow:
            //   1. evaluate querySelectorAll → handle for the NodeList
            //   2. getProperties on that handle → indexed items
            //   3. For each item, JSHandle.asElement() checks subtype === 'node';
            //      if true, wraps as ElementHandle (with click/type/etc).
            //
            // Older impl returned the raw value via JSON, dropping the node
            // identity. Items came back as `{type:'object'}` with no objectId
            // and no subtype, so asElement returned null and the caller got
            // plain JSHandles back from page.$$ -- breaking checkboxes[0].click().
            //
            // We now:
            //   1. Walk the underlying object in JS, allocating a stable child
            //      oid per (parent_oid + index) and stashing each value in
            //      __obscura_objects so later callFunctionOn can resolve it.
            //   2. Annotate each item with subtype:'node' + className when the
            //      value has a numeric nodeType, so Puppeteer wraps it as
            //      ElementHandle.
            let object_id = params.get("objectId").and_then(|v| v.as_str());
            if let Some(oid) = object_id {
                let page = ctx
                    .get_session_page_mut(session_id)
                    .ok_or("No page")?;
                let retrieval = page.js.as_mut().ok_or("No runtime")?
                    .cdp_object_expression(oid)?;
                // The child ids minted below are `<parent>::<key>` and the key
                // is a property name off a page object, so the page decides
                // what ends up inside this literal. A JSON literal covers the
                // C0 controls a manual quote/backslash pair leaves alone; see
                // `util::object_id_literal`.
                let oid_literal = crate::util::object_id_literal(oid);
                let code = format!(
                    "(function() {{\
                        var obj = {retrieval};\
                        if (!obj || typeof obj !== 'object') return [];\
                        var domList = function(o) {{\
                            try {{\
                                var tag = Object.prototype.toString.call(o);\
                                return tag === '[object NodeList]' || tag === '[object DOMTokenList]' || tag === '[object HTMLCollection]' ? tag.slice(8, -1) : '';\
                            }} catch (_) {{ return ''; }}\
                        }};\
                        var keys = Object.keys(obj);\
                        if (domList(obj)) {{\
                            keys = [];\
                            for (var i = 0; i < obj.length; i++) keys.push(String(i));\
                        }}\
                        return keys.map(function(k) {{\
                            var v = obj[k];\
                            var t = typeof v;\
                            var item = {{ name: k, type: t }};\
                            if (v === null) {{ item.value = null; return item; }}\
                            if (t !== 'object' && t !== 'function') {{ item.value = v; return item; }}\
                            var childOid = {oid} + '::' + k;\
                            globalThis.__obscura_objects[childOid] = v;\
                            item.childOid = childOid;\
                            if (typeof v.nodeType === 'number') {{\
                                item.subtype = 'node';\
                                item.className = v.constructor && v.constructor.name ? v.constructor.name : (v.tagName ? 'HTML' + v.tagName.charAt(0) + v.tagName.slice(1).toLowerCase() + 'Element' : 'Node');\
                                item.description = v.tagName ? v.tagName.toLowerCase() : (v.nodeName || 'node');\
                            }} else if (Array.isArray(v)) {{\
                                item.subtype = 'array';\
                                item.className = 'Array';\
                                try {{ if (Object.prototype.toString.call(v) === '[object HTMLCollection]') item.className = 'HTMLCollection'; }} catch (_) {{}}\
                                item.description = item.className + '(' + v.length + ')';\
                            }} else {{\
                                item.className = (v.constructor && v.constructor.name) || 'Object';\
                                var list = domList(v);\
                                if ((list === 'NodeList' || list === 'DOMTokenList') && typeof v.length === 'number') {{\
                                    item.subtype = 'array';\
                                    item.className = list;\
                                    item.description = list + '(' + v.length + ')';\
                                }} else {{ item.description = item.className; }}\
                            }}\
                            return item;\
                        }});\
                    }})()",
                    oid = oid_literal,
                    retrieval = retrieval,
                );
                let result = page.evaluate(&code);
                if let serde_json::Value::Array(props) = result {
                    let descriptors: Vec<Value> = props
                        .iter()
                        .map(|p| -> Result<Value, String> {
                            let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
                            let prop_type =
                                p.get("type").and_then(|v| v.as_str()).unwrap_or("undefined");
                            let mut remote = json!({ "type": prop_type });
                            if let Some(child_oid) = p.get("childOid").and_then(|v| v.as_str()) {
                                if let Some(js) = &mut page.js {
                                    js.register_cdp_property_object(oid, child_oid)?;
                                }
                                remote["type"] = json!("object");
                                if let Some(sub) = p.get("subtype").and_then(|v| v.as_str()) {
                                    remote["subtype"] = json!(sub);
                                }
                                if let Some(cls) = p.get("className").and_then(|v| v.as_str()) {
                                    remote["className"] = json!(cls);
                                }
                                if let Some(desc) = p.get("description").and_then(|v| v.as_str()) {
                                    remote["description"] = json!(desc);
                                }
                                remote["objectId"] = json!(child_oid);
                            } else if let Some(val) = p.get("value") {
                                match val {
                                    Value::Null => {
                                        remote["type"] = json!("object");
                                        remote["subtype"] = json!("null");
                                        remote["value"] = json!(null);
                                    }
                                    Value::String(s) => {
                                        remote["type"] = json!("string");
                                        remote["value"] = json!(s);
                                    }
                                    Value::Number(n) => {
                                        remote["type"] = json!("number");
                                        remote["value"] = json!(n);
                                    }
                                    Value::Bool(b) => {
                                        remote["type"] = json!("boolean");
                                        remote["value"] = json!(b);
                                    }
                                    _ => {
                                        remote["value"] = val.clone();
                                    }
                                }
                            }
                            let mut descriptor = json!({
                                "name": name,
                                "configurable": true,
                                "enumerable": true,
                                "writable": true,
                                "isOwn": true,
                            });
                            descriptor["value"] = remote;
                            Ok(descriptor)
                        })
                        .collect::<Result<_, _>>()?;
                    let mut reply = json!({ "internalProperties": [] });
                    reply["result"] = Value::Array(descriptors);
                    Ok(reply)
                } else {
                    Ok(json!({ "result": [], "internalProperties": [] }))
                }
            } else {
                Ok(json!({ "result": [], "internalProperties": [] }))
            }
        }
        "releaseObject" => {
            if let Some(oid) = params.get("objectId").and_then(|v| v.as_str()) {
                if let Some(page) = ctx.get_session_page_mut(session_id) {
                    page.release_object(oid);
                }
            }
            Ok(json!({}))
        }
        "releaseObjectGroup" => {
            if let Some(page) = ctx.get_session_page_mut(session_id) {
                page.release_object_group();
            }
            Ok(json!({}))
        }
        "addBinding" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if is_valid_binding_name(name) {
                // The shim forwards every call back to Rust through
                // op_binding_called; the CDP dispatcher then drains the
                // queue and emits Runtime.bindingCalled events the same
                // way Chromium does. Chromium's V8InspectorImpl rejects
                // calls without exactly one argument and ToString-coerces
                // that argument before emitting it as the payload — we
                // match the coercion (`String(arg)`) and silently drop
                // calls with wrong arity, which is what Chrome does.
                let shim = format!(
                    "globalThis['{name}'] = function (arg) {{\
                        if (arguments.length !== 1) return;\
                        try {{\
                            const payload = typeof arg === 'string' ? arg : String(arg);\
                            globalThis.__obscura_binding_called('{name}', payload);\
                        }} catch (e) {{ /* swallow: binding must not throw into page */ }}\
                    }};",
                    name = name,
                );
                // Re-install on every navigation: globalThis is wiped on
                // each new document, and puppeteer registers bindings
                // once-per-page rather than once-per-document.
                let key = format!("__obscura_binding__{}", name);
                ctx.preload_scripts.retain(|(k, _)| k != &key);
                ctx.preload_scripts.push((key, shim.clone()));
                // Multiple sessions can attach to this page. Route callbacks
                // to the subscribers even when a different session attached first.
                if let Some(session_id) = session_id {
                    let owners = ctx.binding_sessions.entry(name.to_string()).or_default();
                    if !owners.contains(session_id) {
                        owners.push(session_id.clone());
                    }
                }
                // Install on the current page so the binding is usable
                // immediately, without waiting for the next navigation.
                if let Some(page) = ctx.get_session_page_mut(session_id) {
                    page.evaluate(&shim);
                }
            }
            Ok(json!({}))
        }
        "removeBinding" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if is_valid_binding_name(name) {
                let key = format!("__obscura_binding__{}", name);
                ctx.preload_scripts.retain(|(k, _)| k != &key);
                if let Some(session_id) = session_id {
                    if let Some(owners) = ctx.binding_sessions.get_mut(name) {
                        owners.retain(|owner| owner != session_id);
                        if owners.is_empty() {
                            ctx.binding_sessions.remove(name);
                        }
                    }
                }
                if let Some(page) = ctx.get_session_page_mut(session_id) {
                    page.evaluate(&format!("delete globalThis['{}'];", name));
                }
            }
            Ok(json!({}))
        }
        "runIfWaitingForDebugger" => Ok(json!({})),
        "getExceptionDetails" => Ok(json!({ "exceptionDetails": null })),
        "discardConsoleEntries" => Ok(json!({})),
        _ => Err(format!("Unknown Runtime method: {}", method)),
    }
}

/// Reject `Runtime.{evaluate,callFunctionOn}` calls that target an execution
/// context Obscura has not advertised for the attached page. An absent identity
/// uses the page's default context. Direct embedders retain the compatibility
/// path for ids reserved through `next_isolated_context`.
pub(super) fn validate_context(
    params: &Value,
    field: &str,
    ctx: &mut crate::dispatch::CdpContext,
    session_id: &Option<String>,
    method: &str,
) -> Result<(Option<u32>, i64), String> {
    let id = params.get(field).and_then(|value| value.as_i64());
    let unique_id = params.get("uniqueContextId").and_then(|value| value.as_str());
    if method == "callFunctionOn" && params.get("objectId").is_some()
        && (id.is_some() || unique_id.is_some())
    {
        return Err("ObjectId, executionContextId and uniqueContextId must mutually exclude each other".into());
    }
    if id.is_some() && unique_id.is_some() {
        return Err(format!(
            "Runtime.{method} cannot specify both {field} and uniqueContextId"
        ));
    }
    if id.is_none() && unique_id.is_none() {
        let page_id = session_id.as_ref().and_then(|session| ctx.sessions.get(session));
        let context_id = if let Some(id) = page_id.and_then(|page| ctx.default_context_id(page)) {
            id
        } else {
            let page_id = page_id.cloned();
            page_id.and_then(|page| ctx.ensure_default_context(&page))
                .map(|context| context.id).unwrap_or(1)
        };
        return Ok((None, context_id));
    }
    let record = id.and_then(|id| ctx.context_by_id(id))
        .or_else(|| unique_id.and_then(|id| ctx.context_by_unique_id(id)));
    if let Some(record) = record {
        let owner = session_id.as_ref().and_then(|session| ctx.sessions.get(session));
        if owner == Some(&record.page_id) {
            let page = ctx.get_session_page(session_id).ok_or("No page")?;
            if record.frame_id == page.frame_id { return Ok((None, record.id)); }
            if let Some(frame_id) = super::page::parse_child_frame_id(&page.frame_id, &record.frame_id) {
                if page.frames.iter().any(|frame| frame.frame_id() == frame_id) {
                    return Ok((Some(frame_id), record.id));
                }
            }
        }
    } else if session_id.is_none() && unique_id.is_none()
        && id.is_some_and(|id| ctx.valid_context_ids.contains(&id))
    {
        // Direct embedders can still reserve an id through the existing public
        // next_isolated_context API. Attached sessions require page ownership.
        return Ok((None, id.unwrap()));
    }
    let identity = id.map(|id| id.to_string())
        .or_else(|| unique_id.map(str::to_string))
        .unwrap_or_default();
    if record.is_none() || session_id.is_some() {
        return Err(format!(
            "Cannot find context with specified id: {}",
            identity
        ));
    }
    Ok((None, id.unwrap_or(1)))
}

/// Shape one `Runtime.evaluate` or `Runtime.callFunctionOn` reply.
///
/// A thrown value, or the value a promise rejected with, is not a protocol
/// failure: the command succeeds and reports it through `exceptionDetails`,
/// which is what a client rebuilds the page error from. The value is repeated
/// in `result` the way Chrome does, so a client that reads only `result` sees
/// the error object rather than a success that never happened.
///
/// `exceptionId` is a fixed 1 because nothing here correlates exceptions
/// across commands; clients key off the presence of the field, not its id.
fn evaluation_reply(info: RemoteObjectInfo) -> Value {
    let thrown = info.thrown;
    let remote = remote_object_from_info(info);
    // json! serializes interpolated Values into fresh trees. Move the owned
    // result directly and only duplicate it for the required exception copy.
    let mut reply = json!({});
    if thrown {
        reply["exceptionDetails"] = json!({
            "exceptionId": 1,
            "text": "Uncaught",
            "lineNumber": 0,
            "columnNumber": 0,
            "exception": remote,
        });
    }
    reply["result"] = remote;
    reply
}

/// Takes the info by value: a by-value result can be a large tree, and the
/// reply is its only remaining use.
fn remote_object_from_info(info: RemoteObjectInfo) -> Value {
    let mut obj = json!({});
    obj["type"] = Value::String(info.js_type);

    if let Some(ref subtype) = info.subtype {
        obj["subtype"] = json!(subtype);
    }

    if !info.class_name.is_empty() {
        obj["className"] = json!(info.class_name);
    }

    if !info.description.is_empty() {
        obj["description"] = Value::String(info.description);
    }

    if let Some(ref oid) = info.object_id {
        obj["objectId"] = json!(oid);
    }

    if let Some(value) = info.value {
        obj["value"] = value;
    }

    if let Some(ref value) = info.unserializable_value {
        obj["unserializableValue"] = json!(value);
    }

    obj
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::CdpContext;

    fn object_context(reply: &Value) -> (&str, i64) {
        let oid = reply["result"]["objectId"].as_str().expect("remote object");
        let mut parts = oid.split('.');
        let namespace = parts.next().unwrap();
        assert!(namespace.parse::<u128>().is_ok(), "numeric runtime namespace: {oid}");
        let context = parts.next().unwrap_or("").parse().expect("Patchright context id");
        assert!(!parts.next().unwrap_or("").is_empty(), "object identity: {oid}");
        (namespace, context)
    }

    fn object_page(ctx: &mut CdpContext) -> (String, Option<String>) {
        let page = ctx.create_page();
        let session = Some(format!("{page}-objects"));
        ctx.sessions.insert(session.clone().unwrap(), page.clone());
        (page, session)
    }

    #[tokio::test(flavor = "current_thread")]
    async fn object_ids_identify_the_owning_context_and_runtime() {
        let mut ctx = CdpContext::new();
        let (first, session) = object_page(&mut ctx);
        let main = handle("evaluate", &json!({"expression":"globalThis"}), &mut ctx, &session).await.unwrap();
        assert_eq!(object_context(&main).1, ctx.default_context_id(&first).unwrap());
        let frame = ctx.get_page(&first).unwrap().frame_id.clone();
        let isolated = crate::domains::page::handle("createIsolatedWorld",
            &json!({"frameId":frame,"worldName":"object-world"}), &mut ctx, &session).await.unwrap()["executionContextId"].as_i64().unwrap();
        let value = handle("evaluate", &json!({"expression":"({nested:{answer:42}})","contextId":isolated}), &mut ctx, &session).await.unwrap();
        assert_eq!(object_context(&value), (object_context(&main).0, isolated));
        let oid = value["result"]["objectId"].as_str().unwrap();
        let props = handle("getProperties", &json!({"objectId":oid,"ownProperties":true}), &mut ctx, &session).await.unwrap();
        let child = props["result"].as_array().unwrap().iter().find(|p| p["name"] == "nested").unwrap()["value"]["objectId"].as_str().unwrap();
        let derived = handle("callFunctionOn", &json!({"objectId":child,"functionDeclaration":"function(){return {answer:this.answer}}"}), &mut ctx, &session).await.unwrap();
        assert_eq!(object_context(&derived).1, isolated);
        let argument = json!({"objectId":oid});
        let same_world = handle("callFunctionOn", &json!({"executionContextId":isolated,
            "functionDeclaration":"function(value){return value.nested.answer}","arguments":[argument],"returnByValue":true}), &mut ctx, &session).await.unwrap();
        assert_eq!(same_world["result"]["value"], json!(42.0));
        assert!(handle("callFunctionOn", &json!({"executionContextId":object_context(&main).1,
            "functionDeclaration":"function(value){return value}","arguments":[argument]}), &mut ctx, &session).await.is_err());
        assert!(handle("callFunctionOn", &json!({"objectId":oid,"executionContextId":isolated,
            "functionDeclaration":"function(){return this}"}), &mut ctx, &session).await.is_err());
        let (_, other) = object_page(&mut ctx);
        let other_value = handle("evaluate", &json!({"expression":"globalThis"}), &mut ctx, &other).await.unwrap();
        assert_ne!(object_context(&main).0, object_context(&other_value).0);
        assert!(handle("callFunctionOn", &json!({"objectId":oid,"functionDeclaration":"function(){return 1}"}), &mut ctx, &other).await.is_err());
    }

    // go-rod reads a list's elements with getProperties after it sees the
    // array subtype. Chrome lists the elements of a DOM list by index and
    // nothing else: a DOMTokenList listed none, and a NodeList also listed
    // its length as if it were an element.
    #[tokio::test(flavor = "current_thread")]
    async fn get_properties_lists_the_elements_of_dom_lists() {
        let mut ctx = CdpContext::new();
        let (_, session) = object_page(&mut ctx);
        crate::domains::page::handle("navigate",
            &json!({"url":"data:text/html,<p class='a b'>x</p><a href='/1'>1</a><a href='/2'>2</a>"}), &mut ctx, &session).await.unwrap();
        for (expression, names, element_type) in [
            ("document.querySelectorAll('a')", vec!["0", "1"], "object"),
            ("document.querySelector('p').classList", vec!["0", "1"], "string"),
            ("document.body.children", vec!["0", "1", "2"], "object"),
            ("document.querySelectorAll('zz')", vec![], "object"),
        ] {
            let list = handle("evaluate", &json!({"expression":expression}), &mut ctx, &session).await.unwrap();
            assert_eq!(list["result"]["subtype"], "array", "{expression}");
            let props = handle("getProperties", &json!({"objectId":list["result"]["objectId"],"ownProperties":true}),
                &mut ctx, &session).await.unwrap();
            let props = props["result"].as_array().unwrap();
            let found: Vec<_> = props.iter().map(|p| p["name"].as_str().unwrap()).collect();
            assert_eq!(found, names, "{expression}");
            assert!(props.iter().all(|p| p["value"]["type"] == element_type), "{expression}: {props:?}");
        }
        // An object that only looks like a list keeps its own properties, and
        // one held in a property is described as the object it is.
        let holder = handle("evaluate", &json!({"expression":
            "({fake: {length: 2, constructor: {name: 'NodeList'}}, real: document.querySelector('p').classList})"}),
            &mut ctx, &session).await.unwrap();
        let props = handle("getProperties", &json!({"objectId":holder["result"]["objectId"],"ownProperties":true}),
            &mut ctx, &session).await.unwrap();
        let described: Vec<_> = props["result"].as_array().unwrap().iter().map(|p| (
            p["name"].as_str().unwrap().to_string(), p["value"]["subtype"].as_str().unwrap_or("").to_string(),
            p["value"]["description"].as_str().unwrap().to_string(),
        )).collect();
        assert_eq!(described, [
            ("fake".to_string(), String::new(), "NodeList".to_string()),
            ("real".to_string(), "array".to_string(), "DOMTokenList(2)".to_string()),
        ]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn get_properties_describes_dom_collections_as_arrays() {
        let mut ctx = CdpContext::new();
        let (_page, session) = object_page(&mut ctx);
        let value = handle(
            "evaluate",
            &json!({"expression":"({list: document.querySelectorAll(\"a\"), html: document.children})"}),
            &mut ctx,
            &session,
        )
        .await
        .unwrap();
        let oid = value["result"]["objectId"].as_str().expect("remote object");
        let props = handle(
            "getProperties",
            &json!({"objectId":oid,"ownProperties":true}),
            &mut ctx,
            &session,
        )
        .await
        .unwrap();
        let list = props["result"]
            .as_array()
            .unwrap()
            .iter()
            .find(|property| property["name"] == "list")
            .expect("list property");
        assert_eq!(list["value"]["subtype"], json!("array"));
        assert_eq!(list["value"]["className"], json!("NodeList"));
        assert_eq!(list["value"]["description"], json!("NodeList(0)"));
        let html = props["result"]
            .as_array()
            .unwrap()
            .iter()
            .find(|property| property["name"] == "html")
            .expect("html collection property");
        assert_eq!(html["value"]["subtype"], json!("array"));
        assert_eq!(html["value"]["className"], json!("HTMLCollection"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn object_ids_preserve_supported_frame_contexts() {
        let mut ctx = CdpContext::new();
        let (page, session) = object_page(&mut ctx);
        crate::domains::page::handle("navigate", &json!({"url":"data:text/html,<iframe srcdoc=\"<p>child</p>\"></iframe>"}), &mut ctx, &session).await.unwrap();
        crate::dispatch::drain_frame_events(&mut ctx);
        let main_frame = ctx.get_page(&page).unwrap().frame_id.clone();
        let child = ctx.contexts_for_page(&page).find(|record| record.is_default && record.frame_id != main_frame).unwrap().clone();
        let value = handle("evaluate", &json!({"expression":"({node:document.querySelector('p')})","uniqueContextId":child.unique_id}), &mut ctx, &session).await.unwrap();
        assert_eq!(object_context(&value).1, child.id);
        let properties = handle("getProperties", &json!({"objectId":value["result"]["objectId"]}), &mut ctx, &session).await.unwrap();
        let oid = &properties["result"][0]["value"]["objectId"];
        let called = handle("callFunctionOn", &json!({"objectId":oid,"functionDeclaration":"function(){return {text:this.textContent}}"}), &mut ctx, &session).await.unwrap();
        assert_eq!(object_context(&called).1, child.id);
        let answer = handle("callFunctionOn", &json!({"objectId":called["result"]["objectId"],"functionDeclaration":"function(){return this.text}","returnByValue":true}), &mut ctx, &session).await.unwrap();
        assert_eq!(answer["result"]["value"], "child");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn object_ids_keep_parent_nodes_when_frame_arenas_reuse_their_ids() {
        let mut ctx = CdpContext::new();
        let (page, session) = object_page(&mut ctx);
        crate::domains::page::handle("navigate", &json!({"url":
            r#"data:text/html,<!doctype html><title>parent</title><div id=parent>PARENT ELEMENT</div><iframe srcdoc="<!doctype html><title>child</title><div id=child>CHILD ELEMENT</div>"></iframe>"#,
        }), &mut ctx, &session).await.unwrap();
        crate::dispatch::drain_frame_events(&mut ctx);
        let main_frame = ctx.get_page(&page).unwrap().frame_id.clone();
        let child = ctx.contexts_for_page(&page).find(|record| record.is_default && record.frame_id != main_frame).unwrap().id;
        let parent_node = ctx.get_page(&page).unwrap().with_dom(|dom| dom.get_element_by_id("parent").unwrap().index()).unwrap();
        let child_node = handle("evaluate", &json!({"expression":"document.getElementById('child')._nid","contextId":child,"returnByValue":true}), &mut ctx, &session).await.unwrap();
        assert_eq!(child_node["result"]["value"].as_f64().unwrap(), parent_node as f64, "the two document arenas must collide for this regression");
        let resolved = crate::domains::dom::handle("resolveNode", &json!({"backendNodeId":parent_node,"executionContextId":child}), &mut ctx, &session).await.unwrap();
        let result = json!({"result":resolved["object"]});
        assert_eq!(object_context(&result).1, ctx.default_context_id(&page).unwrap());
        let value = handle("callFunctionOn", &json!({"objectId":resolved["object"]["objectId"],
            "functionDeclaration":"function(){return [this.id,this.textContent,this.ownerDocument.URL]}","returnByValue":true}), &mut ctx, &session).await.unwrap();
        assert_eq!(value["result"]["value"], json!(["parent","PARENT ELEMENT",ctx.get_page(&page).unwrap().url_string()]));
        let child_object = handle("evaluate", &json!({"expression":"document.getElementById('child')","contextId":child}), &mut ctx, &session).await.unwrap();
        assert_eq!(object_context(&child_object).1, child);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn object_ids_keep_legacy_console_frame_arguments_usable() {
        let mut ctx = CdpContext::new();
        let (page, session) = object_page(&mut ctx);
        crate::domains::page::handle("navigate", &json!({"url":"data:text/html,<iframe srcdoc=\"<p>child</p>\"></iframe>"}), &mut ctx, &session).await.unwrap();
        crate::dispatch::drain_frame_events(&mut ctx);
        handle("enable", &json!({}), &mut ctx, &session).await.unwrap();
        let main_frame = ctx.get_page(&page).unwrap().frame_id.clone();
        let child = ctx.contexts_for_page(&page).find(|record| record.is_default && record.frame_id != main_frame).unwrap().id;
        let value = handle("evaluate", &json!({"expression":"globalThis.consoleValue={answer:42};console.log(consoleValue);consoleValue","contextId":child}), &mut ctx, &session).await.unwrap();
        let events = ctx.get_page_mut(&page).unwrap().take_pending_runtime_events();
        let console_oid = events.iter().find_map(|event| match event {
            obscura_js::ops::RuntimeEvent::Console(event) => event.args.iter().find_map(|arg| arg["objectId"].as_str()),
            _ => None,
        }).expect("retained console object");
        assert!(console_oid.starts_with("console-"));
        let called = handle("callFunctionOn", &json!({"objectId":console_oid,
            "functionDeclaration":"function(value){return {answer:this.answer+value.answer}}",
            "arguments":[{"objectId":value["result"]["objectId"]}]}), &mut ctx, &session).await.unwrap();
        let result_oid = called["result"]["objectId"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(result_oid).unwrap()["injectedScriptId"], 1);
        let answer = handle("callFunctionOn", &json!({"objectId":result_oid,
            "functionDeclaration":"function(){return this.answer}","returnByValue":true}), &mut ctx, &session).await.unwrap();
        assert_eq!(answer["result"]["value"], json!(84.0));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn object_ids_keep_the_start_context_while_promises_are_pending() {
        let mut ctx = CdpContext::new();
        let (page, session) = object_page(&mut ctx);
        let frame = ctx.get_page(&page).unwrap().frame_id.clone();
        let isolated = crate::domains::page::handle("createIsolatedWorld",
            &json!({"frameId":frame,"worldName":"pending-world"}), &mut ctx, &session).await.unwrap()["executionContextId"].as_i64().unwrap();
        let pending = start_awaited_evaluation("evaluate", &json!({
            "expression":"new Promise(resolve=>{globalThis.finishObject=()=>resolve({answer:42})})",
            "contextId":isolated,"timeout":1000,
        }), &mut ctx, &session, 1000).await.unwrap().unwrap();
        let main = handle("evaluate", &json!({"expression":"globalThis"}), &mut ctx, &session).await.unwrap();
        assert_eq!(object_context(&main).1, ctx.default_context_id(&page).unwrap());
        handle("evaluate", &json!({"expression":"finishObject()","returnByValue":true}), &mut ctx, &session).await.unwrap();
        let js = ctx.get_page_mut(&page).unwrap().js.as_mut().unwrap();
        assert!(js.resolve_promises_until(|js| js.cdp_evaluation_ready(&pending.pending), 1000).await);
        let completed = pending.finish(&mut ctx, &session).await.unwrap();
        assert_eq!(object_context(&completed).1, isolated);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn object_ids_resolve_nodes_in_a_validated_fresh_context() {
        let mut ctx = CdpContext::new();
        let (_, first) = object_page(&mut ctx);
        handle("evaluate", &json!({"expression":"globalThis"}), &mut ctx, &first).await.unwrap();
        let (page, session) = object_page(&mut ctx);
        let document = crate::domains::dom::handle("getDocument", &json!({}), &mut ctx, &session).await.unwrap();
        let node = document["root"]["nodeId"].as_u64().unwrap();
        assert!(ctx.get_page(&page).unwrap().js.is_none(), "DOM-only lookup must stay lazy");
        let resolved = crate::domains::dom::handle("resolveNode", &json!({"nodeId":node}), &mut ctx, &session).await.unwrap();
        assert_eq!(object_context(&json!({"result":resolved["object"]})).1, ctx.default_context_id(&page).unwrap());
        let frame = ctx.get_page(&page).unwrap().frame_id.clone();
        let isolated = crate::domains::page::handle("createIsolatedWorld", &json!({"frameId":frame,"worldName":"dom-world"}), &mut ctx, &session).await.unwrap()["executionContextId"].as_i64().unwrap();
        let resolved = crate::domains::dom::handle("resolveNode", &json!({"nodeId":node,"executionContextId":isolated}), &mut ctx, &session).await.unwrap();
        assert_eq!(object_context(&json!({"result":resolved["object"]})).1, isolated);
        assert!(crate::domains::dom::handle("resolveNode", &json!({"nodeId":node,"executionContextId":999999}), &mut ctx, &session).await.is_err());
        ctx.get_page_mut(&page).unwrap().evaluate("globalThis._wrap=()=>null");
        let resolved = crate::domains::dom::handle("resolveNode", &json!({"nodeId":node}), &mut ctx, &session).await.unwrap();
        let object_id = resolved["object"]["objectId"].as_str().unwrap();
        let expression = format!("globalThis.__obscura_objects[{}] === document",
            serde_json::to_string(object_id).unwrap());
        assert_eq!(ctx.get_page_mut(&page).unwrap().evaluate(&expression), json!(true));
        for invalid in [999999, u32::MAX as u64 + 1] {
            let error = crate::domains::dom::handle("resolveNode",
                &json!({"nodeId":invalid}), &mut ctx, &session).await.unwrap_err();
            assert!(error.contains("Could not find node"), "no fabricated node handle: {error}");
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn object_ids_survive_runtime_replay_but_not_release_or_navigation() {
        let mut ctx = CdpContext::new();
        let (page, session) = object_page(&mut ctx);
        let original = handle("evaluate", &json!({"expression":"({answer:42})"}), &mut ctx, &session).await.unwrap();
        let oid = original["result"]["objectId"].as_str().unwrap();
        ctx.get_page_mut(&page).unwrap().suspend_js();
        let replayed = handle("callFunctionOn", &json!({"objectId":oid,"functionDeclaration":"function(){return {answer:this.answer}}"}), &mut ctx, &session).await.unwrap();
        assert_eq!(object_context(&original), object_context(&replayed));
        let value = handle("callFunctionOn", &json!({"objectId":oid,"functionDeclaration":"function(){return this.answer}","returnByValue":true}), &mut ctx, &session).await.unwrap();
        assert_eq!(value["result"]["value"], json!(42.0));
        for forged in [format!("{}.{}.999999999",object_context(&original).0,object_context(&original).1), "{\"injectedScriptId\":1,\"id\":999999999}".into()] {
            assert!(handle("callFunctionOn", &json!({"objectId":forged,"functionDeclaration":"function(){return 1}"}), &mut ctx, &session).await.is_err());
        }
        handle("releaseObject", &json!({"objectId":oid}), &mut ctx, &session).await.unwrap();
        assert!(handle("getProperties", &json!({"objectId":oid}), &mut ctx, &session).await.is_err());
        let before = handle("evaluate", &json!({"expression":"globalThis"}), &mut ctx, &session).await.unwrap();
        crate::domains::page::handle("navigate", &json!({"url":"data:text/html,<body>replacement"}), &mut ctx, &session).await.unwrap();
        let after = handle("evaluate", &json!({"expression":"globalThis"}), &mut ctx, &session).await.unwrap();
        assert_ne!(object_context(&before).0, object_context(&after).0);
        assert!(handle("getProperties", &json!({"objectId":before["result"]["objectId"]}), &mut ctx, &session).await.is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn indexeddb_awaited_commands_deliver_peer_versionchange_and_delayed_close() {
        for method in ["evaluate", "callFunctionOn"] {
            let mut ctx = CdpContext::new();
            let mut sessions = Vec::new();
            for _ in 0..2 {
                let id = ctx.create_page();
                let session = Some(format!("{id}-session"));
                ctx.sessions.insert(session.clone().unwrap(),id);
                crate::domains::page::handle("navigate",&json!({"url":"data:text/html,<body>idb</body>"}),&mut ctx,&session).await.unwrap();
                ctx.get_session_page_mut(&session).unwrap().js.as_mut().unwrap().set_url("https://idb.test/");
                sessions.push(session);
            }
            let first = ctx.get_session_page_mut(&sessions[0]).unwrap();
            first.evaluate(r#"(() => {
                const r = indexedDB.open('awaited-peer',1);
                r.onsuccess = () => {globalThis.peer = r.result;
                    peer.onversionchange = () => setTimeout(() => peer.close(),10);};
            })()"#);
            first.js.as_mut().unwrap().run_event_loop_bounded(100).await.unwrap();
            let body = "return new Promise((resolve,reject)=>{const r=indexedDB.open('awaited-peer',2);r.onsuccess=()=>{r.result.close();resolve(r.result.version)};r.onerror=()=>reject(r.error)})";
            let mut params = json!({"awaitPromise":true,"returnByValue":true,"timeout":1000});
            if method == "evaluate" { params["expression"] = json!(format!("(()=>{{{body}}})()")); }
            else { params["functionDeclaration"] = json!(format!("function(){{{body}}}")); }
            let result = handle(method,&params,&mut ctx,&sessions[1]).await.unwrap();
            assert_eq!(result["result"]["value"].as_f64(),Some(2.0),"{method}: {result}");
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn heap_usage_reports_live_v8_allocations_without_running_page_tasks() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some("heap-usage".to_string());
        ctx.sessions.insert(session.clone().unwrap(), page_id);
        let before = handle("getHeapUsage", &json!({}), &mut ctx, &session).await.unwrap();
        for field in ["usedSize", "totalSize", "embedderHeapUsedSize", "backingStorageSize"] {
            assert!(before[field].as_u64().is_some(), "missing byte count: {before}");
        }
        assert!(before["usedSize"].as_u64().unwrap() > 0);
        assert!(before["totalSize"].as_u64().unwrap() >= before["usedSize"].as_u64().unwrap());
        ctx.get_session_page_mut(&session).unwrap().js.as_mut().unwrap().execute_script("heap-allocations",
            "globalThis.heapObjects = Array.from({length: 100000}, (_, i) => ({i}));\
             globalThis.heapBuffer = new ArrayBuffer(8 * 1024 * 1024);\
             globalThis.heapTimerRan = false;\
             setTimeout(() => { globalThis.heapTimerRan = true; }, 0);",
        ).unwrap();
        let after = handle("getHeapUsage", &json!({}), &mut ctx, &session).await.unwrap();
        assert!(after["usedSize"].as_u64().unwrap() > before["usedSize"].as_u64().unwrap());
        assert!(after["backingStorageSize"].as_u64().unwrap()
            >= before["backingStorageSize"].as_u64().unwrap() + 8 * 1024 * 1024);
        assert_eq!(ctx.get_session_page_mut(&session).unwrap()
            .evaluate("heapTimerRan"), json!(false));
    }

    // Issue #51 — Runtime.evaluate / callFunctionOn must read and validate
    // contextId. Pre-fix the parameter was silently dropped, so Playwright's
    // locator (which targets the utility world created by
    // Page.createIsolatedWorld) ran in the wrong context and timed out.
    //
    // Phase 5.5 (RED-then-GREEN) verification:
    //   - Without the prod fix, `valid_context_ids` does not exist on
    //     CdpContext → these tests fail to compile.
    //   - With the prod fix, all four tests pass.

    #[tokio::test]
    async fn evaluate_rejects_unknown_context_id() {
        let mut ctx = CdpContext::new();
        let err = handle(
            "evaluate",
            &json!({ "expression": "1 + 1", "contextId": 9999 }),
            &mut ctx,
            &None,
        )
        .await
        .expect_err("unknown contextId must error per CDP spec");
        assert!(
            err.contains("Cannot find context with specified id"),
            "error must match real Chrome's wording: {err}"
        );
        assert!(err.contains("9999"), "error must include the bad id: {err}");
    }

    #[tokio::test]
    async fn call_function_on_rejects_unknown_execution_context_id() {
        let mut ctx = CdpContext::new();
        let err = handle(
            "callFunctionOn",
            &json!({
                "functionDeclaration": "() => 42",
                "executionContextId": 9999,
            }),
            &mut ctx,
            &None,
        )
        .await
        .expect_err("unknown executionContextId must error per CDP spec");
        assert!(
            err.contains("Cannot find context with specified id"),
            "error must match Chrome wording: {err}"
        );
    }

    #[tokio::test]
    async fn evaluate_rejects_unadvertised_compatibility_context_ids() {
        for context_id in [1, 2] {
            let mut ctx = CdpContext::new();
            let error = handle(
                "evaluate",
                &json!({ "expression": "1 + 1", "contextId": context_id }),
                &mut ctx,
                &None,
            )
            .await
            .expect_err("an unadvertised compatibility id must not route");
            assert!(error.contains("Cannot find context"));
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn evaluate_reports_a_rejection_through_exception_details() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = "evaluate-rejection".to_string();
        ctx.sessions.insert(session_id.clone(), page_id);

        let reply = handle(
            "evaluate",
            &json!({
                "expression": "Promise.reject(new Error('boom'))",
                "returnByValue": true,
                "awaitPromise": true,
                "timeout": 3000,
            }),
            &mut ctx,
            &Some(session_id),
        )
        .await
        .expect("a rejection is answered, not failed at the protocol level");

        let details = reply
            .get("exceptionDetails")
            .expect("a thrown value is reported through exceptionDetails");
        assert_eq!(details["text"], json!("Uncaught"));
        assert_eq!(details["exception"]["subtype"], json!("error"));
        assert_eq!(details["exception"]["className"], json!("Error"));
        assert!(
            details["exception"]["description"]
                .as_str()
                .unwrap_or_default()
                .contains("boom"),
            "the description carries the page message: {details}"
        );
        // Chrome repeats the exception in `result`, so a client that reads
        // only that field still sees the error rather than a stale success.
        assert_eq!(reply["result"], details["exception"]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn call_function_on_reports_a_rejection_through_exception_details() {
        // This is the path Puppeteer's page.evaluate(fn) takes. It used to
        // answer successfully with `{}` for a rejected Error, so the caller
        // could not tell a failure from an empty object.
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = "call-rejection".to_string();
        ctx.sessions.insert(session_id.clone(), page_id);

        let reply = handle(
            "callFunctionOn",
            &json!({
                "functionDeclaration": "() => Promise.reject(new Error('boom'))",
                "returnByValue": true,
                "awaitPromise": true,
                "timeout": 3000,
            }),
            &mut ctx,
            &Some(session_id),
        )
        .await
        .expect("a rejection is answered, not failed at the protocol level");

        let details = reply
            .get("exceptionDetails")
            .expect("a rejected call is reported through exceptionDetails");
        assert_eq!(details["exception"]["subtype"], json!("error"));
        assert!(reply["result"]["value"].is_null(), "the error must not be serialized by value: {reply}");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_resolved_evaluation_carries_no_exception_details() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = "evaluate-resolved".to_string();
        ctx.sessions.insert(session_id.clone(), page_id);

        let reply = handle(
            "evaluate",
            &json!({
                "expression": "Promise.resolve(2)",
                "returnByValue": true,
                "awaitPromise": true,
                "timeout": 3000,
            }),
            &mut ctx,
            &Some(session_id),
        )
        .await
        .unwrap();
        assert_eq!(reply["result"]["value"], json!(2.0));
        assert!(reply.get("exceptionDetails").is_none());
    }
    #[tokio::test(flavor = "current_thread")]
    async fn evaluate_await_promise_reports_the_requested_timeout() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = "await-timeout-session".to_string();
        ctx.sessions.insert(session_id.clone(), page_id);

        let error = handle(
            "evaluate",
            &json!({
                "expression": "new Promise(() => {})",
                "returnByValue": true,
                "awaitPromise": true,
                "timeout": 25,
            }),
            &mut ctx,
            &Some(session_id),
        )
        .await
        .expect_err("an unsettled promise must not return stale result metadata");
        assert!(
            error.contains("25ms timeout") || error.contains("within 25ms"),
            "unexpected timeout error: {error}"
        );
    }

    #[tokio::test]
    async fn create_isolated_world_registers_id_for_evaluate() {
        // Round-trip: Page.createIsolatedWorld returns contextId N, and a
        // subsequent Runtime.evaluate targeting that contextId must NOT be
        // rejected.
        let mut ctx = CdpContext::new();
        // Bypass the page-attached path of createIsolatedWorld by direct
        // insert — mirrors the same effect as calling the page handler with
        // a real session.
        ctx.valid_context_ids.insert(100);

        let result = handle(
            "evaluate",
            &json!({ "expression": "1 + 1", "contextId": 100 }),
            &mut ctx,
            &None,
        )
        .await;
        if let Err(e) = result {
            assert!(
                !e.contains("Cannot find context"),
                "registered isolated-world contextId=100 must be accepted, got: {e}"
            );
        }
    }

    /// Regression for #122 item 7: puppeteer-extra's FrameManager.initialize
    /// fires Runtime.enable on the browser-level WebSocket BEFORE any page
    /// target exists. Real Chrome replies with `{}`; before the fix Obscura
    /// returned `{"error":{"code":-32601,"message":"No page"}}` and the
    /// puppeteer connect flow died.
    #[tokio::test]
    async fn enable_succeeds_when_no_session_attached() {
        let mut ctx = CdpContext::new();
        let result = handle("enable", &json!({}), &mut ctx, &None)
            .await
            .expect("Runtime.enable must succeed even with no session");
        assert_eq!(result, json!({}));
    }

    /// SEC-002 / #578 — Runtime.removeBinding must validate the binding name the
    /// same way addBinding does. Before the fix the name was interpolated
    /// straight into `delete globalThis['{name}']`, so a CDP client could break
    /// out of the string delimiter and run arbitrary JS in the page. This drives
    /// the real handler against a live page and asserts the injected statement
    /// never executes.
    #[tokio::test(flavor = "current_thread")]
    async fn remove_binding_rejects_injection_in_name() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some(format!("{page_id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), page_id);

        crate::domains::page::handle(
            "navigate",
            &json!({ "url": "data:text/html,<p>hi</p>", "waitUntil": "load" }),
            &mut ctx,
            &session,
        )
        .await
        .expect("navigate should succeed");

        // Canary the injection would flip from 0 to 1.
        ctx.get_session_page_mut(&session)
            .unwrap()
            .evaluate("globalThis.__pwned = 0");

        // The generated code is `delete globalThis['{name}']`, which the runtime
        // wraps as `return ( ... )`. A comma-expression payload stays a single
        // valid expression through that wrapper and runs the assignment:
        //   delete globalThis['x'] , (globalThis.__pwned = 1) , globalThis['y']
        handle(
            "removeBinding",
            &json!({ "name": "x'] , (globalThis.__pwned = 1) , globalThis['y" }),
            &mut ctx,
            &session,
        )
        .await
        .expect("removeBinding must return Ok regardless of the name");

        let pwned = ctx
            .get_session_page_mut(&session)
            .unwrap()
            .evaluate("globalThis.__pwned");
        assert_ne!(
            pwned.as_f64(),
            Some(1.0),
            "removeBinding must not execute JS injected via the binding name (got {pwned:?})"
        );
    }
}
