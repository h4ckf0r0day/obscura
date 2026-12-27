//! `Target.setAutoAttach` must control whether `Target.createTarget` attaches a
//! page session and emits `Target.attachedToTarget`, matching Chrome's CDP
//! lifecycle rather than unconditionally auto-attaching every created target.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use obscura_cdp::dispatch::{dispatch, CdpContext};
use obscura_cdp::types::CdpRequest;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_tungstenite::{connect_async, tungstenite::Message};

async fn cdp(
    ctx: &mut CdpContext,
    id: u64,
    method: &str,
    params: Value,
    session: Option<&str>,
) -> Value {
    let resp = dispatch(
        &CdpRequest {
            id,
            method: method.to_string(),
            params,
            session_id: session.map(str::to_string),
        },
        ctx,
    )
    .await;
    assert!(resp.error.is_none(), "CDP {method} failed: {:?}", resp.error);
    resp.result.unwrap_or_else(|| json!({}))
}

#[tokio::test(flavor = "current_thread")]
async fn create_target_without_auto_attach_does_not_attach_or_emit_attached_event() {
    let mut ctx = CdpContext::new();
    let created = cdp(&mut ctx, 1, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let target_id = created["targetId"].as_str().expect("targetId").to_string();

    assert!(ctx.sessions.is_empty(), "createTarget must not attach without setAutoAttach");
    assert!(
        ctx.pending_events.iter().any(|e| e.method == "Target.targetCreated"
            && e.params["targetInfo"]["targetId"] == target_id
            && e.params["targetInfo"]["attached"] == false),
        "expected Target.targetCreated with attached=false: {:?}",
        ctx.pending_events
    );
    assert!(
        !ctx.pending_events.iter().any(|e| e.method == "Target.attachedToTarget"),
        "createTarget must not emit unsolicited Target.attachedToTarget: {:?}",
        ctx.pending_events
    );

    let targets = cdp(&mut ctx, 2, "Target.getTargets", json!({}), None).await;
    assert_eq!(targets["targetInfos"][0]["attached"], false);
    let info = cdp(&mut ctx, 20, "Target.getTargetInfo", json!({"targetId": target_id}), None).await;
    assert_eq!(info["targetInfo"]["attached"], false);

    ctx.pending_events.clear();
    let attached = cdp(
        &mut ctx,
        3,
        "Target.attachToTarget",
        json!({"targetId": target_id, "flatten": true}),
        None,
    )
    .await;
    let session_id = attached["sessionId"].as_str().expect("sessionId");
    assert_eq!(ctx.sessions.len(), 1);
    assert_eq!(ctx.sessions.get(session_id).map(String::as_str), Some(target_id.as_str()));

    let targets = cdp(&mut ctx, 4, "Target.getTargets", json!({}), None).await;
    assert_eq!(targets["targetInfos"][0]["attached"], true);
    let info = cdp(&mut ctx, 21, "Target.getTargetInfo", json!({"targetId": target_id}), None).await;
    assert_eq!(info["targetInfo"]["attached"], true);
}

#[tokio::test(flavor = "current_thread")]
async fn set_auto_attach_on_browser_root_attaches_existing_and_future_pages() {
    let mut ctx = CdpContext::new();
    let existing = cdp(&mut ctx, 1, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let first_id = existing["targetId"].as_str().unwrap().to_string();
    assert!(ctx.sessions.is_empty());
    ctx.pending_events.clear();

    cdp(
        &mut ctx,
        2,
        "Target.setAutoAttach",
        json!({"autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true}),
        None,
    )
    .await;
    let attached_existing: Vec<_> = ctx
        .pending_events
        .iter()
        .filter(|e| e.method == "Target.attachedToTarget")
        .collect();
    assert_eq!(attached_existing.len(), 1, "{:?}", ctx.pending_events);
    assert_eq!(attached_existing[0].session_id, None);
    assert_eq!(attached_existing[0].params["targetInfo"]["targetId"], first_id);
    let first_session = attached_existing[0].params["sessionId"].as_str().unwrap().to_string();

    // Calling setAutoAttach again does not duplicate the attachment.
    ctx.pending_events.clear();
    cdp(
        &mut ctx,
        3,
        "Target.setAutoAttach",
        json!({"autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true}),
        None,
    )
    .await;
    assert!(
        !ctx.pending_events.iter().any(|e| e.method == "Target.attachedToTarget"),
        "repeated setAutoAttach must not duplicate existing attachments: {:?}",
        ctx.pending_events
    );

    // Future createTarget auto-attaches and emits targetCreated before attachedToTarget.
    ctx.pending_events.clear();
    let created = cdp(&mut ctx, 4, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let second_id = created["targetId"].as_str().unwrap().to_string();
    let created_pos = ctx
        .pending_events
        .iter()
        .position(|e| e.method == "Target.targetCreated" && e.params["targetInfo"]["targetId"] == second_id)
        .expect("Target.targetCreated");
    let attached_pos = ctx
        .pending_events
        .iter()
        .position(|e| e.method == "Target.attachedToTarget" && e.params["targetInfo"]["targetId"] == second_id)
        .expect("Target.attachedToTarget");
    assert!(created_pos < attached_pos);

    // Disabling auto-attach detaches this subscriber’s existing automatic sessions.
    ctx.pending_events.clear();
    cdp(
        &mut ctx,
        5,
        "Target.setAutoAttach",
        json!({"autoAttach": false, "waitForDebuggerOnStart": false}),
        None,
    )
    .await;
    assert!(!ctx.sessions.contains_key(&first_session));
    assert_eq!(ctx.pending_events.iter().filter(|e| e.method == "Target.detachedFromTarget").count(), 2);
    assert!(ctx.sessions.is_empty());

    let third = cdp(&mut ctx, 6, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let third_id = third["targetId"].as_str().unwrap();
    assert!(
        !ctx.pending_events.iter().any(|e| e.method == "Target.attachedToTarget"),
        "disabled setAutoAttach must not attach new target: {:?}",
        ctx.pending_events
    );
    assert!(!ctx.sessions.values().any(|pid| pid == third_id));
}

#[tokio::test(flavor = "current_thread")]
async fn set_auto_attach_on_browser_session_scopes_events_and_cleans_up_on_detach() {
    let mut ctx = CdpContext::new();
    let browser = cdp(&mut ctx, 1, "Target.attachToBrowserTarget", json!({}), None).await;
    let browser_sid = browser["sessionId"].as_str().unwrap().to_string();
    ctx.pending_events.clear();

    cdp(
        &mut ctx,
        2,
        "Target.setAutoAttach",
        json!({"autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true}),
        Some(&browser_sid),
    )
    .await;
    let created = cdp(&mut ctx, 3, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let page_id = created["targetId"].as_str().unwrap();

    let attached = ctx
        .pending_events
        .iter()
        .find(|e| e.method == "Target.attachedToTarget")
        .expect("browser session auto-attach event");
    assert_eq!(attached.session_id.as_deref(), Some(browser_sid.as_str()));
    assert_eq!(attached.params["targetInfo"]["targetId"], page_id);

    let child = attached.params["sessionId"].as_str().unwrap().to_owned();
    let manual = cdp(&mut ctx, 30, "Target.attachToTarget",
        json!({"targetId": page_id, "flatten": true}), None).await;
    ctx.pending_events.clear();
    cdp(&mut ctx, 4, "Target.detachFromTarget", json!({"sessionId": browser_sid}), None).await;
    assert!(!ctx.sessions.contains_key(&child));
    assert!(ctx.sessions.contains_key(manual["sessionId"].as_str().unwrap()));
    let events: Vec<_> = ctx.pending_events.iter()
        .filter(|event| event.method == "Target.detachedFromTarget").collect();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].session_id.as_deref(), Some(browser_sid.as_str()));
    assert_eq!(events[0].params["sessionId"], child);
    assert!(events[1].session_id.is_none());
    assert_eq!(events[1].params["sessionId"], browser_sid);
    ctx.pending_events.clear();

    let second = cdp(&mut ctx, 5, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let second_id = second["targetId"].as_str().unwrap();
    assert!(
        !ctx.pending_events.iter().any(|e| e.method == "Target.attachedToTarget"),
        "detached browser session must not keep auto-attaching: {:?}",
        ctx.pending_events
    );
    assert!(!ctx.sessions.values().any(|pid| pid == second_id));
}

#[tokio::test(flavor = "current_thread")]
async fn set_auto_attach_on_page_session_does_not_enable_browser_auto_attach() {
    let mut ctx = CdpContext::new();
    let first = cdp(&mut ctx, 1, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let first_id = first["targetId"].as_str().unwrap();
    let attached = cdp(
        &mut ctx,
        2,
        "Target.attachToTarget",
        json!({"targetId": first_id, "flatten": true}),
        None,
    )
    .await;
    let page_sid = attached["sessionId"].as_str().unwrap().to_string();

    // Clients enable Target.setAutoAttach on a page session to follow child frames/workers.
    cdp(
        &mut ctx,
        3,
        "Target.setAutoAttach",
        json!({"autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true}),
        Some(&page_sid),
    )
    .await;
    ctx.pending_events.clear();

    let second = cdp(&mut ctx, 4, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let second_id = second["targetId"].as_str().unwrap();
    assert!(
        !ctx.pending_events.iter().any(|e| e.method == "Target.attachedToTarget"),
        "page-level setAutoAttach must not auto-attach top-level pages: {:?}",
        ctx.pending_events
    );
    assert!(!ctx.sessions.values().any(|pid| pid == second_id));
}

#[tokio::test(flavor = "current_thread")]
async fn set_auto_attach_filter_controls_page_attachment() {
    let mut ctx = CdpContext::new();
    cdp(
        &mut ctx,
        1,
        "Target.setAutoAttach",
        json!({
            "autoAttach": true,
            "waitForDebuggerOnStart": false,
            "flatten": true,
            "filter": [{"type": "page", "exclude": true}, {"type": "tab", "exclude": true}, {}]
        }),
        None,
    )
    .await;
    ctx.pending_events.clear();

    let first = cdp(&mut ctx, 2, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let first_id = first["targetId"].as_str().unwrap().to_string();
    assert!(
        !ctx.pending_events.iter().any(|e| e.method == "Target.attachedToTarget"),
        "filter excluding both page and tab must not auto-attach: {:?}",
        ctx.pending_events
    );

    // Updating the filter to Playwright's standard page-including filter attaches the existing page once.
    ctx.pending_events.clear();
    cdp(
        &mut ctx,
        3,
        "Target.setAutoAttach",
        json!({
            "autoAttach": true,
            "waitForDebuggerOnStart": false,
            "flatten": true,
            "filter": [{"type": "browser", "exclude": true}, {"type": "tab", "exclude": true}, {}]
        }),
        None,
    )
    .await;
    let attached_existing: Vec<_> = ctx
        .pending_events
        .iter()
        .filter(|e| e.method == "Target.attachedToTarget"
            && e.params["targetInfo"]["targetId"] == first_id)
        .collect();
    assert_eq!(
        attached_existing.len(),
        1,
        "updated Playwright filter must attach existing page once: {:?}",
        ctx.pending_events
    );

    // Subsequent page creation also attaches once under Playwright's filter.
    ctx.pending_events.clear();
    let second = cdp(&mut ctx, 4, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let second_id = second["targetId"].as_str().unwrap().to_string();
    let attached_new: Vec<_> = ctx
        .pending_events
        .iter()
        .filter(|e| e.method == "Target.attachedToTarget"
            && e.params["targetInfo"]["targetId"] == second_id)
        .collect();
    assert_eq!(
        attached_new.len(),
        1,
        "Playwright filter must attach newly created page once: {:?}",
        ctx.pending_events
    );
}

#[tokio::test(flavor = "current_thread")]
async fn set_auto_attach_puppeteer_tab_filter_attaches_existing_and_new_pages() {
    let mut ctx = CdpContext::new();
    let existing = cdp(&mut ctx, 1, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let existing_id = existing["targetId"].as_str().unwrap().to_string();
    ctx.pending_events.clear();

    // Puppeteer subscribes at browser level excluding `page` and admitting `tab` via `{}`.
    cdp(
        &mut ctx,
        2,
        "Target.setAutoAttach",
        json!({
            "autoAttach": true,
            "waitForDebuggerOnStart": true,
            "flatten": true,
            "filter": [{"type": "page", "exclude": true}, {}]
        }),
        None,
    )
    .await;
    let attached_existing: Vec<_> = ctx
        .pending_events
        .iter()
        .filter(|e| e.method == "Target.attachedToTarget"
            && e.params["targetInfo"]["targetId"] == existing_id)
        .collect();
    assert_eq!(
        attached_existing.len(),
        1,
        "Puppeteer tab filter must attach existing page once: {:?}",
        ctx.pending_events
    );

    // Repeating setAutoAttach with the same filter must not duplicate attachment.
    ctx.pending_events.clear();
    cdp(
        &mut ctx,
        3,
        "Target.setAutoAttach",
        json!({
            "autoAttach": true,
            "waitForDebuggerOnStart": true,
            "flatten": true,
            "filter": [{"type": "page", "exclude": true}, {}]
        }),
        None,
    )
    .await;
    assert!(
        !ctx.pending_events.iter().any(|e| e.method == "Target.attachedToTarget"),
        "repeated Puppeteer setAutoAttach must not duplicate attachments: {:?}",
        ctx.pending_events
    );

    // Creating a new target (Puppeteer browser.newPage()) must auto-attach once.
    ctx.pending_events.clear();
    let created = cdp(&mut ctx, 4, "Target.createTarget", json!({"url": "about:blank"}), None).await;
    let created_id = created["targetId"].as_str().unwrap().to_string();
    let attached_created: Vec<_> = ctx
        .pending_events
        .iter()
        .filter(|e| e.method == "Target.attachedToTarget"
            && e.params["targetInfo"]["targetId"] == created_id)
        .collect();
    assert_eq!(
        attached_created.len(),
        1,
        "Puppeteer tab filter must attach newly created page once: {:?}",
        ctx.pending_events
    );
}

#[tokio::test(flavor = "current_thread")]
async fn websocket_wire_respects_set_auto_attach_and_event_ordering() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let server = tokio::task::spawn_local(async move {
                let _ = obscura_cdp::server::start(port).await;
            });
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            let (mut ws, _) = loop {
                match connect_async(format!("ws://127.0.0.1:{port}/devtools/browser")).await {
                    Ok(conn) => break conn,
                    Err(err) => {
                        assert!(tokio::time::Instant::now() < deadline, "server failed: {err}");
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }
            };

            async fn send_and_collect(
                ws: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
                req: Value,
            ) -> (Vec<Value>, Value) {
                let id = req["id"].as_u64().unwrap();
                ws.send(Message::Text(req.to_string().into())).await.unwrap();
                let mut events = Vec::new();
                let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                loop {
                    let frame = tokio::time::timeout_at(deadline, ws.next())
                        .await
                        .expect("timeout")
                        .expect("ws closed")
                        .unwrap();
                    let Message::Text(text) = frame else { continue };
                    let msg: Value = serde_json::from_str(&text).unwrap();
                    if msg.get("id").and_then(Value::as_u64) == Some(id) {
                        return (events, msg);
                    }
                    events.push(msg);
                }
            }

            // 1. Without Target.setAutoAttach: createTarget does not emit Target.attachedToTarget.
            let (events, reply) = send_and_collect(
                &mut ws,
                json!({"id": 1, "method": "Target.createTarget", "params": {"url": "about:blank"}}),
            )
            .await;
            let first_target = reply["result"]["targetId"].as_str().unwrap().to_string();
            assert!(
                !events.iter().any(|e| e["method"] == "Target.attachedToTarget"),
                "unsolicited Target.attachedToTarget over WS: {events:?}"
            );

            // Explicit attach works and gives a usable session.
            let (events, reply) = send_and_collect(
                &mut ws,
                json!({"id": 2, "method": "Target.attachToTarget", "params": {"targetId": first_target, "flatten": true}}),
            )
            .await;
            let explicit_sid = reply["result"]["sessionId"].as_str().unwrap().to_string();
            assert!(events.iter().any(|e| e["method"] == "Target.attachedToTarget"
                && e["params"]["sessionId"] == explicit_sid));

            // 2. Enabling Target.setAutoAttach over WS must not be swallowed by fast_path_response.
            let (events, reply) = send_and_collect(
                &mut ws,
                json!({
                    "id": 3,
                    "method": "Target.setAutoAttach",
                    "params": {"autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true}
                }),
            )
            .await;
            assert!(reply.get("error").is_none(), "{reply}");
            assert!(
                events.iter().any(|e| e["method"] == "Target.attachedToTarget"
                    && e["params"]["targetInfo"]["targetId"] == first_target),
                "setAutoAttach over WS did not attach existing page: {events:?}"
            );

            // Future createTarget now emits Target.attachedToTarget BEFORE the response.
            let (events, reply) = send_and_collect(
                &mut ws,
                json!({"id": 4, "method": "Target.createTarget", "params": {"url": "about:blank"}}),
            )
            .await;
            let second_target = reply["result"]["targetId"].as_str().unwrap().to_string();
            let auto_sid = events
                .iter()
                .find(|e| e["method"] == "Target.attachedToTarget"
                    && e["params"]["targetInfo"]["targetId"] == second_target)
                .and_then(|e| e["params"]["sessionId"].as_str())
                .expect("auto-attached session before createTarget response")
                .to_string();

            let (_, eval_reply) = send_and_collect(
                &mut ws,
                json!({
                    "id": 5,
                    "sessionId": auto_sid,
                    "method": "Runtime.evaluate",
                    "params": {"expression": "1 + 1", "returnByValue": true}
                }),
            )
            .await;
            assert_eq!(eval_reply["result"]["result"]["value"].as_f64(), Some(2.0));

            let _ = ws.close(None).await;
            server.abort();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn auto_attach_reconfiguration_preserves_manual_and_other_parent_sessions() {
    let mut ctx = CdpContext::new();
    let page = cdp(&mut ctx, 1, "Target.createTarget", json!({"url":"about:blank"}), None).await;
    let tid = page["targetId"].as_str().unwrap();
    let manual = cdp(&mut ctx, 2, "Target.attachToTarget", json!({"targetId":tid,"flatten":true}), None).await;
    let manual = manual["sessionId"].as_str().unwrap();
    let parent = cdp(&mut ctx, 3, "Target.attachToBrowserTarget", json!({}), None).await;
    let parent = parent["sessionId"].as_str().unwrap();
    let enable = json!({"autoAttach":true,"flatten":true,"waitForDebuggerOnStart":false});
    cdp(&mut ctx, 4, "Target.setAutoAttach", enable.clone(), None).await;
    let root_child = ctx.sessions.iter().find(|(sid, owner)| sid.as_str()!=manual && owner.as_str()==tid)
        .unwrap().0.clone();
    for update in [
        json!({"autoAttach":false,"waitForDebuggerOnStart":false}),
        json!({"autoAttach":true,"flatten":true,"waitForDebuggerOnStart":false,"filter":[]}),
    ] {
        ctx.pending_events.clear();
        cdp(&mut ctx, 5, "Target.setAutoAttach", enable.clone(), Some(parent)).await;
        let auto = ctx.pending_events.iter().find(|e| e.method=="Target.attachedToTarget").unwrap()
            .params["sessionId"].as_str().unwrap().to_owned();
        assert_eq!(ctx.sessions.values().filter(|owner| owner.as_str()==tid).count(), 3);
        ctx.pending_events.clear();
        cdp(&mut ctx, 6, "Target.setAutoAttach", enable.clone(), Some(parent)).await;
        assert!(ctx.pending_events.is_empty());
        cdp(&mut ctx, 7, "Target.setAutoAttach", update.clone(), Some(parent)).await;
        cdp(&mut ctx, 8, "Target.setAutoAttach", update, Some(parent)).await;
        assert_eq!(ctx.pending_events.len(), 1);
        let event = &ctx.pending_events[0];
        assert_eq!(event.method, "Target.detachedFromTarget");
        assert_eq!(event.session_id.as_deref(), Some(parent));
        assert_eq!(event.params["sessionId"], auto);
        assert!(!ctx.sessions.contains_key(&auto));
        assert!(ctx.sessions.contains_key(manual));
        assert!(ctx.sessions.contains_key(&root_child));
        assert!(ctx.get_page(tid).is_some());
    }
    cdp(&mut ctx, 9, "Target.setAutoAttach", enable, Some(parent)).await;
    ctx.pending_events.clear();
    cdp(&mut ctx, 10, "Target.closeTarget", json!({"targetId":tid}), None).await;
    assert_eq!(ctx.pending_events.iter().filter(|e| e.method=="Target.detachedFromTarget").count(), 3);
    assert_eq!(ctx.pending_events.iter().filter(|e| e.method=="Target.detachedFromTarget" &&
        e.session_id.as_deref()==Some(parent)).count(), 1);
}
