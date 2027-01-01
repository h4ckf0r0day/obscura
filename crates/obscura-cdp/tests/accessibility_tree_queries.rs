use obscura_cdp::dispatch::{dispatch, CdpContext};
use obscura_cdp::types::CdpRequest;
use serde_json::{json, Value};

async fn cdp(ctx: &mut CdpContext, method: &str, params: Value) -> Value {
    let response = dispatch(
        &CdpRequest {
            id: 1,
            method: method.to_string(),
            params,
            session_id: Some("ax-session".to_string()),
        },
        ctx,
    )
    .await;
    assert!(response.error.is_none(), "{method}: {:?}", response.error);
    response.result.unwrap()
}

async fn setup(html: &str) -> CdpContext {
    let mut ctx = CdpContext::new();
    let page = ctx.create_page();
    ctx.sessions.insert("ax-session".to_string(), page);
    cdp(&mut ctx, "Page.navigate", json!({"url": "about:blank"})).await;
    cdp(&mut ctx, "Runtime.evaluate", json!({
        "expression": format!("document.body.innerHTML = {}", serde_json::to_string(html).unwrap()),
        "returnByValue": true
    })).await;
    ctx
}

#[tokio::test(flavor = "current_thread")]
async fn root_child_and_query_ax_tree_return_nodes() {
    let mut ctx = setup(
        r#"<h1>Orders</h1><button>Apply</button>
        <div id="panel"><button>Inside</button></div>
        <button>Outside</button>"#,
    )
    .await;

    let root = cdp(&mut ctx, "Accessibility.getRootAXNode", json!({})).await;
    let root = &root["node"];
    assert_eq!(root["role"]["value"], "RootWebArea", "{root}");
    let root_id = root["nodeId"].as_str().expect("root AX node id").to_string();
    assert!(
        !root["childIds"].as_array().expect("root childIds").is_empty(),
        "{root}"
    );

    let children = cdp(&mut ctx, "Accessibility.getChildAXNodes", json!({"id": root_id})).await;
    let children = children["nodes"].as_array().expect("child nodes");
    assert!(!children.is_empty());
    assert!(
        children
            .iter()
            .all(|node| node["parentId"].as_str() == Some(root_id.as_str())),
        "{children:?}"
    );

    let document = cdp(&mut ctx, "DOM.getDocument", json!({})).await;
    let document_id = document["root"]["nodeId"].clone();

    let by_name = cdp(
        &mut ctx,
        "Accessibility.queryAXTree",
        json!({"nodeId": document_id, "accessibleName": "Apply"}),
    )
    .await;
    let by_name = by_name["nodes"].as_array().expect("named nodes");
    assert!(!by_name.is_empty(), "queryAXTree must find the named button");
    assert!(
        by_name.iter().all(|node| node["name"]["value"] == "Apply"),
        "{by_name:?}"
    );
    assert!(
        by_name.iter().any(|node| node["role"]["value"] == "button"),
        "{by_name:?}"
    );

    let buttons = cdp(
        &mut ctx,
        "Accessibility.queryAXTree",
        json!({"nodeId": document_id, "role": "button"}),
    )
    .await;
    assert_eq!(buttons["nodes"].as_array().unwrap().len(), 3, "{buttons}");

    let panel = cdp(
        &mut ctx,
        "DOM.querySelector",
        json!({"nodeId": document_id, "selector": "#panel"}),
    )
    .await;
    let panel_id = panel["nodeId"].clone();
    let inside = cdp(
        &mut ctx,
        "Accessibility.queryAXTree",
        json!({"nodeId": panel_id, "accessibleName": "Inside", "role": "button"}),
    )
    .await;
    assert_eq!(inside["nodes"].as_array().unwrap().len(), 1, "{inside}");
    let outside = cdp(
        &mut ctx,
        "Accessibility.queryAXTree",
        json!({"nodeId": panel_id, "accessibleName": "Outside"}),
    )
    .await;
    assert!(outside["nodes"].as_array().unwrap().is_empty(), "{outside}");
}
