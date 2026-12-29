use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

#[tokio::test]
async fn service_worker_ready_stays_pending_without_an_active_registration() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<body></body>"));
    rt.run_page_init();
    rt.evaluate(r#"(() => {
        globalThis.state = 'pending';
        navigator.serviceWorker.ready.then(registration => {
            state = 'resolved:' + typeof registration;
            registration.unregister();
        }, () => { state = 'rejected'; });
    })()"#).unwrap();
    rt.run_event_loop_bounded(30).await.unwrap();
    assert_eq!(rt.evaluate(r#"[state, navigator.serviceWorker.ready === navigator.serviceWorker.ready,
        navigator.serviceWorker.controller]"#).unwrap(), json!(["pending", true, null]));
}
