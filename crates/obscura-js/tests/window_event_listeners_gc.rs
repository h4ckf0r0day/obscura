use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

#[test]
fn window_event_listeners_survive_memory_pressure_and_support_bubble_and_teardown() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        "<!doctype html><body><button id=\"btn\">go</button></body>",
    ));
    rt.run_page_init();

    let result = rt
        .evaluate(
            r#"(function() {
                const log = [];
                const persistent = (e) => log.push('persist:' + e.type);
                const onceHandler = (e) => log.push('once:' + e.type);
                const controller = new AbortController();
                const signalHandler = (e) => log.push('signal:' + e.type);
                const bubbleHandler = (e) => log.push('bubble:' + e.type + ':' + e.eventPhase);

                window.addEventListener('ping', persistent);
                window.addEventListener('ping', onceHandler, { once: true });
                window.addEventListener('ping', signalHandler, { signal: controller.signal });
                window.addEventListener('click', bubbleHandler);

                // Trigger minor and major allocation pressure to exercise GC.
                for (let i = 0; i < 64; i++) {
                    const tmp = new Array(2048).fill(i);
                    tmp.length;
                }

                window.dispatchEvent(new Event('ping'));
                controller.abort();
                window.dispatchEvent(new Event('ping'));

                document.getElementById('btn').dispatchEvent(new Event('click', { bubbles: true }));

                window.removeEventListener('ping', persistent);
                window.removeEventListener('click', bubbleHandler);
                window.dispatchEvent(new Event('ping'));
                document.getElementById('btn').dispatchEvent(new Event('click', { bubbles: true }));

                return log;
            })()"#,
        )
        .unwrap();

    assert_eq!(
        result,
        json!([
            "persist:ping",
            "once:ping",
            "signal:ping",
            "persist:ping",
            "bubble:click:3"
        ])
    );
}
