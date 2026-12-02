use obscura_dom::parse_html;
use obscura_js::{frame::FrameRealm, runtime::ObscuraJsRuntime};

#[tokio::test(flavor = "current_thread")]
async fn frame_posted_task_messages_keep_the_senders_origin_and_target() {
    let mut parent = ObscuraJsRuntime::new();
    parent.set_dom(parse_html("<html><body></body></html>"));
    parent.set_url("https://parent.example/");
    parent.run_page_init();
    let frame = FrameRealm::new(&mut parent, 1, 0, "https://child.example/",
        "<html><body></body></html>").expect("frame realm");
    frame.execute_script(&mut parent, r#"
        scheduler.postTask(() => parent.postMessage('from-frame-task', '*'));
    "#).unwrap();
    parent.run_event_loop().await.unwrap();
    let messages = parent.take_pending_frame_messages();
    assert_eq!(messages.len(), 1, "a frame task must queue its message to the parent");
    let message = &messages[0];
    assert_eq!(message.source_frame_id, 1);
    assert_eq!(message.target_frame_id, 0);
    assert_eq!(message.origin, "https://child.example");
    assert_eq!(message.data_json, r#"{"v":"from-frame-task"}"#);
}

#[tokio::test(flavor = "current_thread")]
async fn post_message_defaults_to_same_origin_for_both_overloads() {
    let mut parent = ObscuraJsRuntime::new();
    parent.set_dom(parse_html("<html><body></body></html>"));
    parent.set_url("https://parent.example/");
    parent.run_page_init();
    parent.execute_script("listener", "globalThis.received = []; \
        addEventListener('message', event => received.push(event.data));").unwrap();

    let cross_origin = FrameRealm::new(&mut parent, 1, 0, "https://child.example/",
        "<html><body></body></html>").expect("cross-origin frame");
    cross_origin.execute_script(&mut parent, "parent.postMessage('omitted'); \
        parent.postMessage('options', {}); \
        parent.postMessage('transfer-options', {transfer: []}); \
        parent.postMessage('null', null); \
        parent.postMessage('explicit', {targetOrigin: '*'}); \
        parent.postMessage('explicit-path', {targetOrigin: 'https://parent.example/path?x=1'});").unwrap();
    let same_origin = FrameRealm::new(&mut parent, 2, 0, "https://parent.example/frame",
        "<html><body></body></html>").expect("same-origin frame");
    same_origin.execute_script(&mut parent, "parent.postMessage('same-origin'); \
        parent.postMessage('same-options', {}); \
        parent.postMessage('same-transfer-options', {transfer: []});").unwrap();

    for message in parent.take_pending_frame_messages() {
        parent.execute_script("delivery", &format!(
            "__obscura_deliverMessage({}, {}, {}, {}, {});",
            serde_json::to_string(&message.data_json).unwrap(),
            serde_json::to_string(&message.origin).unwrap(),
            message.source_frame_id,
            serde_json::to_string(&message.target_origin).unwrap(),
            message.source_context_id.map_or(-1i64, i64::from),
        )).unwrap();
    }
    assert_eq!(parent.evaluate("JSON.stringify(received)").unwrap(),
        r#"["explicit","explicit-path","same-origin","same-options","same-transfer-options"]"#);
}

#[tokio::test(flavor = "current_thread")]
async fn post_message_rejects_invalid_target_origins() {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(parse_html("<html><body></body></html>"));
    runtime.set_url("https://parent.example/");
    runtime.run_page_init();
    assert_eq!(runtime.evaluate("JSON.stringify(['', {targetOrigin: null}].map(value => { \
        try { postMessage('secret', value); return 'accepted'; } \
        catch (error) { return error.name; } }))").unwrap(),
        r#"["SyntaxError","SyntaxError"]"#);
}
