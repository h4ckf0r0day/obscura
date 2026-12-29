//! Regression test for issue #1667: `Accessibility.getFullAXTree` ignored its
//! `frameId` parameter, so a caller could never inspect a child frame's
//! document even though `Page.getFrameTree` listed it.

use obscura_cdp::dispatch::{dispatch, CdpContext};
use obscura_cdp::types::CdpRequest;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// `/` embeds `/child.html`, whose form is only reachable through the frame.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let read = socket.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..read]).to_string();
                let body = if request.starts_with("GET /child.html ") {
                    "<html><body><h2>Child heading</h2><input id=u aria-label=\"Message\"></body></html>"
                } else {
                    "<html><body><h1>Main heading</h1><iframe src=\"/child.html\"></iframe></body></html>"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/")
}

async fn cdp(ctx: &mut CdpContext, method: &str, params: Value, session: &str) -> Value {
    let resp = dispatch(
        &CdpRequest {
            id: 1,
            method: method.to_string(),
            params,
            session_id: Some(session.to_string()),
        },
        ctx,
    )
    .await;
    assert!(resp.error.is_none(), "CDP {method} failed: {:?}", resp.error);
    resp.result.unwrap_or_else(|| json!({}))
}

async fn cdp_error(ctx: &mut CdpContext, method: &str, params: Value, session: &str) -> String {
    dispatch(
        &CdpRequest {
            id: 2,
            method: method.to_string(),
            params,
            session_id: Some(session.to_string()),
        },
        ctx,
    )
    .await
    .error
    .expect("expected CDP error")
    .message
}

async fn attached_session(ctx: &mut CdpContext) -> String {
    let created = dispatch(
        &CdpRequest {
            id: 900,
            method: "Target.createTarget".to_string(),
            params: json!({"url": "about:blank"}),
            session_id: None,
        },
        ctx,
    )
    .await
    .result
    .expect("Target.createTarget produced no result");
    let target_id = created["targetId"].as_str().expect("no targetId").to_string();
    let attached = dispatch(
        &CdpRequest {
            id: 901,
            method: "Target.attachToTarget".to_string(),
            params: json!({"targetId": target_id, "flatten": true}),
            session_id: None,
        },
        ctx,
    )
    .await
    .result
    .expect("Target.attachToTarget produced no result");
    attached["sessionId"].as_str().expect("no sessionId").to_string()
}

fn has_node(tree: &Value, role: &str, name: &str) -> bool {
    tree["nodes"].as_array().is_some_and(|nodes| {
        nodes
            .iter()
            .any(|node| node["role"]["value"] == role && node["name"]["value"] == name)
    })
}

#[tokio::test(flavor = "current_thread")]
async fn accessibility_full_ax_tree_selects_the_requested_frame() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let url = serve().await;
    let mut ctx = CdpContext::new();
    let session = attached_session(&mut ctx).await;
    cdp(&mut ctx, "Page.navigate", json!({"url": url}), &session).await;

    let tree = cdp(&mut ctx, "Page.getFrameTree", json!({}), &session).await;
    let child = tree["frameTree"]["childFrames"][0]["frame"]["id"]
        .as_str()
        .expect("child frame id")
        .to_string();

    let main = cdp(&mut ctx, "Accessibility.getFullAXTree", json!({}), &session).await;
    assert!(has_node(&main, "heading", "Main heading"), "{main}");
    assert!(!has_node(&main, "heading", "Child heading"), "{main}");

    let child_tree = cdp(
        &mut ctx,
        "Accessibility.getFullAXTree",
        json!({"frameId": child}),
        &session,
    )
    .await;
    assert!(has_node(&child_tree, "heading", "Child heading"), "{child_tree}");
    assert!(has_node(&child_tree, "textbox", "Message"), "{child_tree}");
    assert!(!has_node(&child_tree, "heading", "Main heading"), "{child_tree}");

    let error = cdp_error(
        &mut ctx,
        "Accessibility.getFullAXTree",
        json!({"frameId": "not-a-frame"}),
        &session,
    )
    .await;
    assert!(error.contains("No frame"), "{error}");
}
