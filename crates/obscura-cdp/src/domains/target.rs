use serde_json::{json, Value};

use crate::dispatch::{AutoAttachEntry, AutoAttachSubscription, CdpContext};
use crate::types::CdpEvent;
use crate::util::url_is_file_scheme;

fn parse_target_filter(params: &Value) -> Result<Option<Vec<AutoAttachEntry>>, String> {
    let Some(raw) = params.get("filter") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let items = raw.as_array().ok_or("filter must be an array")?;
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        let obj = item.as_object().ok_or("filter entries must be objects")?;
        let target_type = match obj.get("type") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => return Err("filter entry type must be a string".to_string()),
        };
        let exclude = match obj.get("exclude") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("filter entry exclude must be a boolean".to_string()),
        };
        entries.push(AutoAttachEntry { target_type, exclude });
    }
    Ok(Some(entries))
}

// Auto-attached children belong to the browser scope that created them.
// Manually attached sessions are deliberately absent from this map.
fn auto_parent(ctx: &CdpContext, session: &str, page: &str) -> Option<Option<String>> {
    ctx.auto_attach.iter().find_map(|(parent, sub)| {
        (sub.attached_pages.get(page).is_some_and(|sid| sid == session))
            .then(|| parent.clone())
    })
}

fn detached_event(session: &str, page: &str, parent: Option<String>) -> CdpEvent {
    CdpEvent {
        method: "Target.detachedFromTarget".into(),
        params: json!({"sessionId":session, "targetId":page}),
        session_id: parent,
    }
}

// Explicit detach, filter changes and disabling a subscription must retire
// the same session-owned state. Pages and unrelated attachments stay alive.
fn detach_one(ctx: &mut CdpContext, session: &str, parent: Option<String>) {
    let Some(page) = ctx.detach_session(session) else { return; };
    let key = Some(session.to_owned());
    ctx.dom_sessions.remove(&key);
    ctx.dom_documents.remove(&key);
    if ctx.pending_load_sessions.get(&page) == Some(&key) {
        ctx.pending_load_sessions.remove(&page);
    }
    if ctx.pending_beforeunload_close.get(&page) == Some(&key) {
        ctx.pending_beforeunload_close.remove(&page);
    }
    ctx.runtime_enabled_sessions.remove(session);
    ctx.lifecycle_enabled_sessions.remove(session);
    ctx.refresh_runtime_event_collection(&page);
    #[cfg(feature = "render")]
    ctx.screencasts.remove(session);
    ctx.pending_events.push(detached_event(session, &page, parent));
}

fn detach_owned_children(ctx: &mut CdpContext, parent: &Option<String>) {
    let Some(sub) = ctx.auto_attach.remove(parent) else { return; };
    let mut children: Vec<_> = sub.attached_pages.into_values().collect();
    children.sort_unstable();
    for session in children {
        detach_one(ctx, &session, parent.clone());
    }
}

fn updated_subscription(params: &Value) -> Result<Option<AutoAttachSubscription>, String> {
    match params.get("autoAttach").and_then(Value::as_bool) {
        Some(false) => Ok(None),
        Some(true) => Ok(Some(AutoAttachSubscription {
            filter: parse_target_filter(params)?,
            attached_pages: Default::default(),
        })),
        None => Err("autoAttach boolean required".into()),
    }
}

// While a navigation or capture owns the pages, detach is deferred. Identify
// only children about to leave so their Fetch pauses can be released first.
// Invalid filters must never affect the old subscription or its pauses.
pub(crate) fn retiring_auto_sessions(
    subscriptions: &std::collections::HashMap<Option<String>, AutoAttachSubscription>,
    request: &crate::types::CdpRequest,
) -> Vec<String> {
    let parent = match request.method.as_str() {
        "Target.detachFromTarget" => match request.params.get("sessionId").and_then(Value::as_str) {
            Some(session) => Some(session.to_string()),
            None => return Vec::new(),
        },
        "Target.setAutoAttach" => {
            match updated_subscription(&request.params) {
                Ok(None) => {}
                Ok(Some(sub)) if !sub.matches_page() => {}
                _ => return Vec::new(),
            }
            request.session_id.clone()
        }
        _ => return Vec::new(),
    };
    let Some(sub) = subscriptions.get(&parent) else { return Vec::new(); };
    let mut sessions: Vec<_> = sub.attached_pages.values().cloned().collect();
    sessions.sort_unstable();
    sessions
}

fn auto_attach_page(ctx: &mut CdpContext, subscriber: &Option<String>, page_id: &str) {
    if ctx
        .auto_attach
        .get(subscriber)
        .is_none_or(|sub| !sub.matches_page() || sub.attached_pages.contains_key(page_id))
    {
        return;
    }
    let session_id = ctx.next_target_session(page_id);
    ctx.attach_session(session_id.clone(), page_id.to_string());
    if let Some(sub) = ctx.auto_attach.get_mut(subscriber) {
        sub.attached_pages.insert(page_id.to_string(), session_id.clone());
    }
    if let Some(page) = ctx.get_page(page_id) {
        let params = json!({
            "sessionId": session_id,
            "targetInfo": {
                "targetId": page_id,
                "type": "page",
                "title": page.title,
                "url": page.url_string(),
                "attached": true,
                "canAccessOpener": false,
                "browserContextId": page.context.id,
            },
            "waitingForDebugger": false,
        });
        let event = match subscriber {
            Some(parent) => CdpEvent::with_session("Target.attachedToTarget", params, parent.clone()),
            None => CdpEvent::new("Target.attachedToTarget", params),
        };
        ctx.pending_events.push(event);
    }
}

fn sorted_page_auto_attach_subscribers(ctx: &CdpContext) -> Vec<Option<String>> {
    let mut subscribers: Vec<Option<String>> = ctx
        .auto_attach
        .iter()
        .filter(|(_, sub)| sub.matches_page())
        .map(|(session, _)| session.clone())
        .collect();
    subscribers.sort();
    subscribers
}

pub async fn handle(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    parent_session_id: &Option<String>,
) -> Result<Value, String> {
    match method {
        "setDiscoverTargets" => {
            ctx.pending_events.push(CdpEvent::new(
                "Target.targetCreated",
                json!({
                    "targetInfo": {
                        "targetId": "browser",
                        "type": "browser",
                        "title": "",
                        "url": "",
                        "attached": true,
                        "canAccessOpener": false,
                        "browserContextId": "",
                    }
                }),
            ));
            for page in &ctx.pages {
                let attached = ctx.sessions.values().any(|pid| pid == &page.id);
                ctx.pending_events.push(CdpEvent::new(
                    "Target.targetCreated",
                    json!({
                        "targetInfo": {
                            "targetId": page.id,
                            "type": "page",
                            "title": page.title,
                            "url": page.url_string(),
                            "attached": attached,
                            "canAccessOpener": false,
                            "browserContextId": page.context.id,
                        }
                    }),
                ));
            }
            Ok(json!({}))
        }
        "getTargets" => {
            let targets: Vec<Value> = ctx
                .pages
                .iter()
                .map(|page| {
                    let attached = ctx.sessions.values().any(|pid| pid == &page.id);
                    json!({
                        "targetId": page.id,
                        "type": "page",
                        "title": page.title,
                        "url": page.url_string(),
                        "attached": attached,
                        "canAccessOpener": false,
                        "browserContextId": page.context.id,
                    })
                })
                .collect();
            Ok(json!({ "targetInfos": targets }))
        }
        "createTarget" => {
            let url = params
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("about:blank");
            let context_id = params.get("browserContextId").and_then(|v| v.as_str());
            let context = match context_id {
                Some(id) => ctx
                    .browser_context(id)
                    .ok_or_else(|| format!("Browser context not found: {}", id))?,
                None => &ctx.default_context,
            };

            // Same gate as Page.navigate (GHSA-q55h-vfv9-qcr5). Without this,
            // a CDP client can call Target.createTarget {url:"file:///etc/passwd"}
            // and then Runtime.evaluate the body off the created target,
            // bypassing the page-domain check entirely.
            if url_is_file_scheme(url) && !context.allow_file_access {
                return Err(
                    "Target.createTarget to file:// is disabled. Restart with `obscura serve --allow-file-access` to enable.".to_string()
                );
            }

            let page_id = ctx.create_page_in_context(context_id)?;

            let committed_document = if let Some(page) = ctx.get_page_mut(&page_id) {
                if url == "about:blank" || url.is_empty() {
                    // create_page_in_context already installed the blank document.
                    // Chrome keeps the new tab's about:blank as the first
                    // session history entry, so history.back() can return to it.
                    page.push_history(page.url_string());
                    None
                } else {
                    match page.navigate(url).await {
                        Ok(()) => Some((page.frame_id.clone(), page.url_string())),
                        Err(error) if page.navigation_was_blocked() => {
                            ctx.remove_page(&page_id);
                            return Err(crate::domains::page::navigation_error_message(error.to_string(), true));
                        }
                        Err(_) => None,
                    }
                }
            } else {
                None
            };
            if let Some((frame_id, origin)) = committed_document {
                ctx.commit_default_context(&page_id, &frame_id, &origin);
            }

            if let Some(page) = ctx.get_page(&page_id) {
                ctx.pending_events.push(CdpEvent::new(
                    "Target.targetCreated",
                    json!({
                        "targetInfo": {
                            "targetId": page_id,
                            "type": "page",
                            "title": page.title,
                            "url": page.url_string(),
                            "attached": false,
                            "canAccessOpener": false,
                            "browserContextId": page.context.id,
                        }
                    }),
                ));
            }

            for subscriber in sorted_page_auto_attach_subscribers(ctx) {
                auto_attach_page(ctx, &subscriber, &page_id);
            }

            Ok(json!({ "targetId": page_id }))
        }
        "attachToBrowserTarget" => {
            // Playwright calls this on connect to obtain a session for the
            // implicit "browser" target. Returning Unknown method aborts
            // the connect handshake before any user code runs.
            let session_id = format!("browser-{}", uuid::Uuid::new_v4());
            ctx.attach_session(session_id.clone(), "browser".to_string());

            ctx.pending_events.push(CdpEvent::new(
                "Target.attachedToTarget",
                json!({
                    "sessionId": session_id,
                    "targetInfo": {
                        "targetId": "browser",
                        "type": "browser",
                        "title": "",
                        "url": "",
                        "attached": true,
                        "canAccessOpener": false,
                        "browserContextId": "",
                    },
                    "waitingForDebugger": false,
                }),
            ));

            Ok(json!({ "sessionId": session_id }))
        }
        "attachToTarget" => {
            let target_id = params
                .get("targetId")
                .and_then(|v| v.as_str())
                .ok_or("targetId required")?;
            if ctx.get_page(target_id).is_none() {
                return Err("Target not found".to_string());
            }
            let session_id = ctx.next_target_session(target_id);
            ctx.attach_session(session_id.clone(), target_id.to_string());

            if let Some(page) = ctx.get_page(target_id) {
                let params = json!({
                    "sessionId": session_id,
                    "targetInfo": {
                        "targetId": target_id,
                        "type": "page",
                        "title": page.title,
                        "url": page.url_string(),
                        "attached": true,
                        "canAccessOpener": false,
                        "browserContextId": page.context.id,
                    },
                    "waitingForDebugger": false,
                });
                let event = match parent_session_id {
                    Some(parent_session_id) => CdpEvent::with_session(
                        "Target.attachedToTarget",
                        params,
                        parent_session_id.clone(),
                    ),
                    None => CdpEvent::new("Target.attachedToTarget", params),
                };
                ctx.pending_events.push(event);
            }

            Ok(json!({ "sessionId": session_id }))
        }
        "closeTarget" => {
            let target_id = params
                .get("targetId")
                .and_then(|v| v.as_str())
                .ok_or("targetId required")?;
            if ctx.get_page(target_id).is_none() {
                return Err("Target not found".to_string());
            }
            close_target(ctx, target_id);
            Ok(json!({ "success": true }))
        }
        "setAutoAttach" => {
            // Validate before removing any prior subscription.
            let updated = updated_subscription(params)?;
            let is_browser_scope = match parent_session_id {
                None => true,
                Some(session) => ctx.sessions.get(session).map(String::as_str) == Some("browser"),
            };
            if !is_browser_scope {
                return Ok(json!({}));
            }
            let Some(mut subscription) = updated else {
                detach_owned_children(ctx, parent_session_id);
                return Ok(json!({}));
            };
            if !subscription.matches_page() {
                detach_owned_children(ctx, parent_session_id);
            } else if let Some(previous) = ctx.auto_attach.remove(parent_session_id) {
                subscription.attached_pages = previous.attached_pages;
            }
            ctx.auto_attach.insert(parent_session_id.clone(), subscription);
            let page_ids: Vec<String> = ctx.pages.iter().map(|page| page.id.clone()).collect();
            for page_id in page_ids {
                auto_attach_page(ctx, parent_session_id, &page_id);
            }
            Ok(json!({}))
        }
        "detachFromTarget" => {
            if let Some(session_id) = params.get("sessionId").and_then(Value::as_str) {
                let parent = ctx.sessions.get(session_id)
                    .and_then(|page| auto_parent(ctx, session_id, page))
                    .unwrap_or_else(|| parent_session_id.clone());
                // Deliver child detachments before the parent ceases to exist.
                detach_owned_children(ctx, &Some(session_id.to_owned()));
                detach_one(ctx, session_id, parent);
            }
            Ok(json!({}))
        }
        "activateTarget" => Ok(json!({})),
        "getBrowserContexts" => {
            let mut ids: Vec<&String> = ctx.browser_contexts.keys().collect();
            ids.sort();
            Ok(json!({ "browserContextIds": ids }))
        }
        "createBrowserContext" => {
            let id = ctx.create_browser_context();
            Ok(json!({ "browserContextId": id }))
        }
        "disposeBrowserContext" => {
            let context_id = params
                .get("browserContextId")
                .and_then(|v| v.as_str())
                .ok_or("browserContextId required")?;
            let sessions: Vec<_> = ctx
                .sessions
                .iter()
                .filter_map(|(session_id, page_id)| {
                    ctx.get_page(page_id)
                        .filter(|page| page.context.id == context_id)
                        .map(|_| detached_event(session_id, page_id,
                            auto_parent(ctx, session_id, page_id).flatten()))
                })
                .collect();
            let page_ids = ctx.dispose_browser_context(context_id)?;
            ctx.pending_events.extend(sessions);
            for page_id in page_ids {
                ctx.pending_events.push(CdpEvent::new(
                    "Target.targetDestroyed",
                    json!({ "targetId": page_id }),
                ));
            }
            Ok(json!({}))
        }
        "getTargetInfo" => {
            // Chrome answers for the target of the session the command was
            // sent on; only a sessionless call describes the browser target.
            let session_target = parent_session_id
                .as_ref()
                .and_then(|sid| ctx.sessions.get(sid))
                .filter(|id| ctx.get_page(id).is_some())
                .cloned();
            let target_id = params
                .get("targetId")
                .and_then(|v| v.as_str())
                .or(session_target.as_deref());
            match target_id {
                Some(id) => {
                    let page = ctx.get_page(id).ok_or("Target not found")?;
                    let attached = ctx.sessions.values().any(|pid| pid == id);
                    Ok(json!({
                        "targetInfo": {
                            "targetId": id,
                            "type": "page",
                            "title": page.title,
                            "url": page.url_string(),
                            "attached": attached,
                            "canAccessOpener": false,
                            "browserContextId": page.context.id,
                        }
                    }))
                }
                None => {
                    // canAccessOpener is required on every TargetInfo per the
                    // CDP spec. Strict clients (chromiumoxide) panic if it's
                    // missing. The browser target itself has no opener.
                    Ok(json!({
                        "targetInfo": {
                            "targetId": "browser",
                            "type": "browser",
                            "title": "",
                            "url": "",
                            "attached": true,
                            "canAccessOpener": false,
                        }
                    }))
                }
            }
        }
        _ => Err(format!("Unknown Target method: {}", method)),
    }
}

/// Detach the target's sessions, announce destruction, and release its state.
pub(crate) fn close_target(ctx: &mut CdpContext, target_id: &str) {
    let mut sessions = ctx.sessions
        .iter()
        .filter(|(_, page_id)| page_id.as_str() == target_id)
        .map(|(session_id, _)| session_id.clone())
        .collect::<Vec<_>>();
    sessions.sort_unstable();
    for session_id in sessions {
        let parent = auto_parent(ctx, &session_id, target_id).flatten();
        ctx.pending_events.push(detached_event(&session_id, target_id, parent));
    }
    ctx.pending_events.push(CdpEvent::new(
        "Target.targetDestroyed",
        json!({ "targetId": target_id }),
    ));

    ctx.remove_page(target_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn startup_denials_use_runtime_errors_and_unknown_methods_stay_unknown() {
        let mut ctx = CdpContext::new();
        for (method, code) in [("Target.createTarget", -32000), ("Target.notARealMethod", -32601)] {
            let request = crate::types::CdpRequest {
                id: 1,
                method: method.into(),
                params: json!({"url":"http://127.0.0.1:9/"}),
                session_id: None,
            };
            let response = crate::dispatch::dispatch(&request, &mut ctx).await;
            assert_eq!(response.id, 1);
            assert_eq!(response.error.unwrap().code, code);
            assert!(ctx.pages.is_empty());
            assert!(ctx.sessions.is_empty());
            assert!(ctx.pending_events.is_empty());
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn startup_policy_refusals_leave_no_target_or_session() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut ctx = CdpContext::new();
        let existing = ctx.create_page();
        let isolated = ctx.create_browser_context();
        for context_id in [None, Some(isolated.as_str())] {
            for host in ["127.0.0.1", "localhost", "[::1]"] {
                let result = handle("createTarget", &json!({
                    "url": format!("http://{host}:{port}/marker"),
                    "browserContextId": context_id,
                }), &mut ctx, &None).await;
                let error = result.expect_err("startup navigation must report a policy refusal");
                assert!(error.contains("not allowed"), "{error}");
                assert_eq!(ctx.pages.len(), 1);
                assert!(ctx.get_page(&existing).is_some());
                assert!(ctx.sessions.is_empty());
                assert!(ctx.pending_events.is_empty());
                assert_eq!(ctx.current_loader_ids.len(), 1);
                assert_eq!(ctx.lifecycle_timestamps.len(), 1);
                assert!(tokio::time::timeout(std::time::Duration::from_millis(10), listener.accept()).await.is_err(),
                    "a refused target must not contact the listener");
            }
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn startup_navigation_keeps_private_opt_in_and_connection_failures() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 2048];
            assert!(socket.read(&mut request).await.unwrap() > 0);
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 37\r\nConnection: close\r\n\r\n<title>marker</title><p>permitted</p>").await.unwrap();
        });
        let context = std::sync::Arc::new(obscura_browser::BrowserContext::with_storage_and_network(
            "startup-allowed".into(), None, false, None, None, true,
        ));
        let mut ctx = CdpContext::new_with_shared_context(context);
        let created = handle("createTarget", &json!({"url": format!("http://{address}/")}), &mut ctx, &None)
            .await.expect("explicit private-network opt-in remains supported");
        assert_eq!(ctx.get_page(created["targetId"].as_str().unwrap()).unwrap().title, "marker");
        server.await.unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let created = handle("createTarget", &json!({"url": format!("http://{address}/")}), &mut ctx, &None)
            .await.expect("ordinary connection failures still create a target");
        assert!(ctx.get_page(created["targetId"].as_str().unwrap()).is_some());
    }

    #[tokio::test]
    async fn browser_contexts_are_real_and_do_not_clear_default_cookies() {
        let mut ctx = CdpContext::new();
        ctx.default_context.cookie_jar.set_cookie(
            "sid=default",
            &url::Url::parse("https://example.com").unwrap(),
        );

        let created = handle("createBrowserContext", &json!({}), &mut ctx, &None)
            .await
            .expect("context creation should succeed");
        let context_id = created["browserContextId"].as_str().unwrap();
        assert_ne!(context_id, "default");
        assert!(ctx
            .browser_context(context_id)
            .unwrap()
            .cookie_jar
            .get_all_cookies()
            .is_empty());
        assert_eq!(ctx.default_context.cookie_jar.get_all_cookies().len(), 1);

        let listed = handle("getBrowserContexts", &json!({}), &mut ctx, &None)
            .await
            .expect("context listing should succeed");
        assert_eq!(listed["browserContextIds"], json!([context_id]));
    }

    #[tokio::test]
    async fn disposing_context_removes_only_its_pages() {
        let mut ctx = CdpContext::new();
        let context_id = ctx.create_browser_context();
        let isolated_page = ctx.create_page_in_context(Some(&context_id)).unwrap();
        let default_page = ctx.create_page();

        handle(
            "disposeBrowserContext",
            &json!({"browserContextId": context_id}),
            &mut ctx,
            &None,
        )
        .await
        .expect("context disposal should succeed");

        assert!(ctx.get_page(&isolated_page).is_none());
        assert!(ctx.get_page(&default_page).is_some());
        assert!(ctx.browser_contexts.is_empty());
    }

    #[tokio::test]
    async fn attach_to_browser_target_returns_session_id() {
        let mut ctx = CdpContext::new();
        let result = handle("attachToBrowserTarget", &json!({}), &mut ctx, &None)
            .await
            .expect("attachToBrowserTarget should succeed");

        let session_id = result["sessionId"].as_str().unwrap();
        assert_eq!(
            ctx.sessions.get(session_id).map(String::as_str),
            Some("browser")
        );

        // Playwright/Puppeteer expect a Target.attachedToTarget event before
        // they finish wiring up the session — without it the connect promise
        // hangs.
        let attached_evt = ctx
            .pending_events
            .iter()
            .find(|e| e.method == "Target.attachedToTarget")
            .expect("attachedToTarget event must be emitted");
        assert_eq!(attached_evt.params["sessionId"], session_id);
        assert_eq!(attached_evt.params["targetInfo"]["type"], "browser");
    }

    #[tokio::test]
    async fn browser_attachments_detach_independently() {
        let mut ctx = CdpContext::new();
        for detach_second in [false, true] {
            let first = handle("attachToBrowserTarget", &json!({}), &mut ctx, &None)
                .await.unwrap();
            let second = handle("attachToBrowserTarget", &json!({}), &mut ctx, &None)
                .await.unwrap();
            assert_ne!(first["sessionId"], second["sessionId"]);
            let (removed, retained) = if detach_second { (&second, &first) } else { (&first, &second) };
            handle("detachFromTarget", &json!({"sessionId": removed["sessionId"]}), &mut ctx, &None)
                .await.unwrap();
            assert!(!ctx.sessions.contains_key(removed["sessionId"].as_str().unwrap()));
            assert_eq!(ctx.sessions.get(retained["sessionId"].as_str().unwrap()).map(String::as_str), Some("browser"));
            handle("detachFromTarget", &json!({"sessionId": retained["sessionId"]}), &mut ctx, &None)
                .await.unwrap();
            assert!(ctx.sessions.is_empty());
        }
    }

    #[tokio::test]
    async fn explicit_page_attachment_is_unique_and_scoped_to_its_parent_session() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let managed_session = format!("{page_id}-session");
        ctx.sessions
            .insert(managed_session.clone(), page_id.clone());
        let parent_session = Some("browser-session".to_string());

        let first = handle(
            "attachToTarget",
            &json!({"targetId": page_id, "flatten": true}),
            &mut ctx,
            &parent_session,
        )
        .await
        .expect("first explicit attachment should succeed");
        let first_session = first["sessionId"].as_str().unwrap().to_string();

        assert_ne!(first_session, managed_session);
        assert_eq!(
            ctx.sessions.get(&first_session).map(String::as_str),
            Some(page_id.as_str())
        );
        let first_event = ctx.pending_events.last().unwrap();
        assert_eq!(first_event.method, "Target.attachedToTarget");
        assert_eq!(first_event.session_id.as_deref(), Some("browser-session"));
        assert_eq!(first_event.params["sessionId"], first_session);

        let second = handle(
            "attachToTarget",
            &json!({"targetId": page_id, "flatten": true}),
            &mut ctx,
            &parent_session,
        )
        .await
        .expect("second explicit attachment should succeed");
        assert_ne!(second["sessionId"], first["sessionId"]);
    }

    #[tokio::test]
    async fn detaching_explicit_session_removes_its_page_route() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let parent_session = Some("browser-session".to_string());
        let attached = handle(
            "attachToTarget",
            &json!({"targetId": page_id}),
            &mut ctx,
            &parent_session,
        )
        .await
        .unwrap();
        let session_id = attached["sessionId"].as_str().unwrap().to_string();
        ctx.pending_events.clear();

        handle(
            "detachFromTarget",
            &json!({"sessionId": session_id}),
            &mut ctx,
            &parent_session,
        )
        .await
        .expect("detach should succeed");
        assert!(!ctx.sessions.contains_key(&session_id));
        assert!(ctx.get_page(&page_id).is_some(), "detach must not destroy the target");
        assert_eq!(ctx.pending_events.len(), 1);
        let event = &ctx.pending_events[0];
        assert_eq!(event.method, "Target.detachedFromTarget");
        assert_eq!(event.session_id, parent_session);
        assert_eq!(event.params["sessionId"], session_id);
        assert_eq!(event.params["targetId"], page_id);
    }

    #[tokio::test]
    async fn closing_target_detaches_every_actual_page_session() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let parent_session = Some("browser-session".to_string());
        let first = handle(
            "attachToTarget",
            &json!({"targetId": page_id, "flatten": true}),
            &mut ctx,
            &parent_session,
        ).await.unwrap()["sessionId"].as_str().unwrap().to_string();
        let second = handle(
            "attachToTarget",
            &json!({"targetId": page_id, "flatten": true}),
            &mut ctx,
            &parent_session,
        ).await.unwrap()["sessionId"].as_str().unwrap().to_string();
        ctx.pending_events.clear();

        handle(
            "closeTarget",
            &json!({"targetId": page_id}),
            &mut ctx,
            &None,
        ).await.unwrap();

        let detached = ctx.pending_events.iter()
            .filter(|event| event.method == "Target.detachedFromTarget")
            .map(|event| event.params["sessionId"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(detached, vec![first.as_str(), second.as_str()]);
        let fabricated = format!("{page_id}-session");
        assert!(!detached.contains(&fabricated.as_str()));
    }

    #[tokio::test]
    async fn unknown_target_method_still_errors() {
        let mut ctx = CdpContext::new();
        let err = handle("notARealMethod", &json!({}), &mut ctx, &None)
            .await
            .expect_err("unknown methods must surface as errors");
        assert!(err.contains("Unknown Target method"));
    }

    /// Regression for #122 item 5: every TargetInfo payload must carry the
    /// `canAccessOpener` field. The browser-target branch of getTargetInfo
    /// (no targetId passed → no page) used to omit it; strict CDP clients
    /// like chromiumoxide panic when the field is missing.
    #[tokio::test]
    async fn get_target_info_browser_target_includes_can_access_opener() {
        let mut ctx = CdpContext::new();
        // No targetId → falls through to the browser-target branch.
        let result = handle("getTargetInfo", &json!({}), &mut ctx, &None)
            .await
            .expect("getTargetInfo with no targetId must return browser info");

        let info = &result["targetInfo"];
        assert_eq!(info["type"], "browser", "must be the browser target");
        assert!(
            info.get("canAccessOpener").is_some(),
            "canAccessOpener must be present on every TargetInfo, got: {result}"
        );
        assert_eq!(info["canAccessOpener"], false);
    }
}
