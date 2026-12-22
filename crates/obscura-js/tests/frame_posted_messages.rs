use obscura_dom::parse_html;
use obscura_js::{frame::FrameRealm, runtime::ObscuraJsRuntime};

#[tokio::test(flavor = "current_thread")]
async fn parent_can_transfer_a_port_into_an_initial_blank_frame() {
    check_initial_frame_transfer(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn parent_can_transfer_a_port_into_a_srcdoc_frame() {
    check_initial_frame_transfer(true).await;
}

async fn check_initial_frame_transfer(srcdoc: bool) {
    let mut parent = ObscuraJsRuntime::new();
    parent.set_dom(parse_html("<html><body></body></html>"));
    parent.set_url("https://parent.example/");
    parent.run_page_init();
    parent.execute_script("flag", if srcdoc { "globalThis.useSrcdoc = true" }
        else { "globalThis.useSrcdoc = false" }).unwrap();
    parent.execute_script("transfer", r#"
        const frame = document.createElement('iframe');
        if (useSrcdoc) frame.srcdoc = '<p>child</p>';
        document.body.appendChild(frame);
        globalThis.windowIdentity = frame.contentWindow === frame.contentDocument.defaultView;
        frame.contentWindow.addEventListener('message', event => {
            globalThis.receivedOrigin = event.origin;
            globalThis.receivedSource = event.source === globalThis;
            if (event.ports[0]) event.ports[0].postMessage('reply');
        });
        const channel = new MessageChannel();
        channel.port1.onmessage = event => { globalThis.answer = event.data; };
        frame.contentWindow.postMessage('hello', '*', [channel.port2]);
        const duplicate = new MessageChannel();
        try { frame.contentWindow.postMessage('bad', '*', [duplicate.port2, duplicate.port2]); }
        catch (error) { globalThis.transferError = [error.name, error instanceof DOMException]; }
    "#).unwrap();
    assert_eq!(parent.evaluate("windowIdentity").unwrap(), true);
    assert_eq!(parent.evaluate("transferError").unwrap(), serde_json::json!(["DataCloneError", true]));
    let messages = parent.take_pending_frame_messages();
    assert_eq!(messages.len(), 1);
    let message = &messages[0];
    assert_eq!(message.source_frame_id, 0);
    assert_ne!(message.port_transfer_id, 0);
    let frame_id = parent.evaluate("frame._frameId").unwrap().as_f64().unwrap() as u32;
    let frame = FrameRealm::new(&mut parent, frame_id, 0,
        if srcdoc { "about:srcdoc" } else { "about:blank" }, "")
        .expect("initial frame realm");
    frame.deliver_queued_message(&mut parent, message).unwrap();
    parent.run_event_loop().await.unwrap();
    assert_eq!(parent.evaluate("answer").unwrap(), "reply");
    assert_eq!(parent.evaluate("receivedOrigin").unwrap(), "https://parent.example");
    assert_eq!(parent.evaluate("receivedSource").unwrap(), true);
    frame.execute_script(&mut parent, "postMessage('self', '*');").unwrap();
    let self_post = parent.take_pending_frame_messages();
    assert_eq!(self_post.len(), 1);
    assert_eq!(self_post[0].source_frame_id, frame_id);
    assert_eq!(self_post[0].target_frame_id, frame_id);
}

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
async fn transferred_frame_port_is_adopted_by_the_receiving_realm() {
    let mut parent = ObscuraJsRuntime::new();
    parent.set_dom(parse_html("<html><body></body></html>"));
    parent.set_url("https://parent.example/");
    parent.run_page_init();
    parent.execute_script("listener", "addEventListener('message', event => { \
        globalThis.receivedPort = event.ports[0]; \
        if (receivedPort) { \
            receivedPort.onmessage = event => { globalThis.queuedAnswer = event.data; }; \
            receivedPort.postMessage('reply'); \
        } \
    });").unwrap();
    let frame = FrameRealm::new(&mut parent, 1, 0, "https://child.example/",
        "<html><body></body></html>").expect("frame realm");
    frame.execute_script(&mut parent, "globalThis.channel = new MessageChannel(); \
        channel.port1.onmessage = event => { globalThis.answer = event.data; }; \
        parent.postMessage('hello', '*', [channel.port2]); \
        channel.port1.postMessage('queued'); \
        const shift = Array.prototype.shift, filter = Array.prototype.filter; \
        Array.prototype.shift = function() { \
            if (this[0]?.data === 'queued') { globalThis.arrayOverrideRan = true; throw Error('shift override'); } \
            return shift.call(this); \
        }; \
        Array.prototype.filter = function(callback) { \
            if (this[0]?.data === 'queued') { globalThis.arrayOverrideRan = true; throw Error('filter override'); } \
            return filter.call(this, callback); \
        };").unwrap();
    let queued = parent.take_pending_frame_messages();
    assert_eq!(queued.len(), 1);
    assert_ne!(queued[0].port_transfer_id, 0);
    let message = &queued[0];
    let unrelated = FrameRealm::new(&mut parent, 2, 0, "https://other.example/",
        "<html><body></body></html>").expect("unrelated frame");
    unrelated.execute_script(&mut parent, &format!(
        "globalThis.stolen = false; addEventListener('message', () => stolen = true); \
         __obscura_deliverMessage({}, {}, {}, '*', -1, {});",
        serde_json::to_string(&message.data_json).unwrap(),
        serde_json::to_string(&message.origin).unwrap(),
        message.source_frame_id,
        message.port_transfer_id,
    )).unwrap();
    assert_eq!(unrelated.evaluate(&mut parent, "stolen").unwrap(), false);
    parent.execute_script("delivery", &format!(
        "__obscura_deliverMessage({}, {}, {}, {}, {}, {});",
        serde_json::to_string(&message.data_json).unwrap(),
        serde_json::to_string(&message.origin).unwrap(),
        message.source_frame_id,
        serde_json::to_string(&message.target_origin).unwrap(),
        message.source_context_id.map_or(-1i64, i64::from),
        message.port_transfer_id,
    )).unwrap();
    parent.run_event_loop().await.unwrap();
    assert_eq!(parent.evaluate("receivedPort instanceof MessagePort").unwrap(), true);
    assert_eq!(parent.evaluate("queuedAnswer").unwrap(), "queued");
    assert_eq!(frame.evaluate(&mut parent, "answer").unwrap(), "reply");
    assert_eq!(frame.evaluate(&mut parent, "globalThis.arrayOverrideRan === true").unwrap(), false);
}

#[tokio::test(flavor = "current_thread")]
async fn transferred_port_in_empty_named_property_keeps_its_path() {
    let mut parent = ObscuraJsRuntime::new();
    parent.set_dom(parse_html("<html><body></body></html>"));
    parent.set_url("https://parent.example/");
    parent.run_page_init();
    let frame = FrameRealm::new(&mut parent, 1, 0, "https://child.example/",
        "<html><body></body></html>").expect("frame realm");
    frame.execute_script(&mut parent, "const channel = new MessageChannel(); \
        parent.postMessage({'': channel.port2}, '*', [channel.port2]);").unwrap();
    let queued = parent.take_pending_frame_messages();
    assert_eq!(queued.len(), 1);
    let packet: serde_json::Value = serde_json::from_str(&queued[0].data_json).unwrap();
    assert_eq!(packet["p"][0][0], serde_json::json!(["v", ""]));
}

#[tokio::test(flavor = "current_thread")]
async fn forged_transfer_path_cannot_mutate_receiver_prototype() {
    let mut parent = ObscuraJsRuntime::new();
    parent.set_dom(parse_html("<html><body></body></html>"));
    parent.set_url("https://parent.example/");
    parent.run_page_init();
    let frame = FrameRealm::new(&mut parent, 1, 0, "https://child.example/",
        "<html><body></body></html>").expect("frame realm");
    frame.execute_script(&mut parent, r#"
        const channel = new MessageChannel();
        JSON.stringify = () => '{"v":{},"p":[[["v","__proto__","polluted"],0]]}';
        parent.postMessage({}, '*', [channel.port2]);
    "#).unwrap();
    let queued = parent.take_pending_frame_messages();
    assert_eq!(queued.len(), 1);
    let message = &queued[0];
    parent.execute_script("delivery", &format!(
        "__obscura_deliverMessage({}, {}, {}, {}, {}, {});",
        serde_json::to_string(&message.data_json).unwrap(),
        serde_json::to_string(&message.origin).unwrap(),
        message.source_frame_id,
        serde_json::to_string(&message.target_origin).unwrap(),
        message.source_context_id.map_or(-1i64, i64::from),
        message.port_transfer_id,
    )).unwrap();
    assert_eq!(parent.evaluate("Object.prototype.hasOwnProperty('polluted')").unwrap(), false);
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

#[tokio::test(flavor = "current_thread")]
async fn malformed_transfer_reference_does_not_abort_delivery() {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(parse_html("<html><body></body></html>"));
    runtime.set_url("https://parent.example/");
    runtime.run_page_init();
    runtime.execute_script("listener", "globalThis.delivered = false; \
        addEventListener('message', () => delivered = true);").unwrap();
    runtime.execute_script("delivery", r#"
        __obscura_deliverMessage('{"v":{},"p":[null]}',
            'https://parent.example', 0, '*');
    "#).unwrap();
    assert_eq!(runtime.evaluate("delivered").unwrap(), true);
}
