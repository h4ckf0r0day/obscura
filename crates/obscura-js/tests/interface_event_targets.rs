use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

#[tokio::test(flavor = "current_thread")]
async fn screen_performance_and_permission_status_are_event_targets() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<body></body>"));
    rt.run_page_init();
    let value = rt.evaluate_for_cdp(r#"(async () => {
        const probe = target => {
            let calls = 0;
            const listener = () => { calls++; };
            target.addEventListener('change', listener);
            target.dispatchEvent(new Event('change'));
            target.removeEventListener('change', listener);
            target.dispatchEvent(new Event('change'));
            return [target instanceof EventTarget, calls];
        };
        const status = await navigator.permissions.query({name: 'geolocation'});
        const other = await navigator.permissions.query({name: 'geolocation'});
        let handled = 0, illegal = false;
        status.onchange = () => { handled++; };
        status.dispatchEvent(new Event('change'));
        other.dispatchEvent(new Event('change'));
        status.onchange = null;
        status.dispatchEvent(new Event('change'));
        try { new PermissionStatus(); } catch (e) { illegal = e instanceof TypeError; }
        return {
            targets: [screen, performance, status].map(probe),
            status: [Object.prototype.toString.call(status), status instanceof PermissionStatus,
                status.name, status.state, status.onchange],
            handled, illegal,
            intact: [screen.width > 0, performance.now() >= 0, performance instanceof Performance],
        };
    })()"#, true, true).await.unwrap().value.unwrap();
    assert_eq!(value, json!({
        "targets": [[true, 1], [true, 1], [true, 1]],
        "status": ["[object PermissionStatus]", true, "geolocation", "prompt", null],
        "handled": 1,
        "illegal": true,
        "intact": [true, true, true],
    }));
}
