use obscura_dom::parse_html;
use obscura_js::runtime::ObscuraJsRuntime;

#[tokio::test(flavor = "current_thread")]
async fn performance_now_uses_monotonic_sub_millisecond_clock_in_main_and_child_frame() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(parse_html("<!doctype html><html><body><iframe></iframe></body></html>"));
    rt.set_url("https://example.test/");
    rt.run_page_init();

    let result = rt
        .evaluate(
            r#"(() => {
                const origDateNow = Date.now;
                Date.now = () => 0;
                const frameWin = document.querySelector('iframe').contentWindow;
                frameWin.Date.now = () => 0;

                const mainStart = performance.now();
                const frameStart = frameWin.performance.now();

                let mainNext = mainStart;
                let frameNext = frameStart;
                let mainMonotonic = true;
                let frameMonotonic = true;
                let prevMain = mainStart;
                let prevFrame = frameStart;

                const deadline = origDateNow() + 50;
                while ((mainNext === mainStart || frameNext === frameStart) && origDateNow() < deadline) {
                    const m = performance.now();
                    const f = frameWin.performance.now();
                    if (m < prevMain) mainMonotonic = false;
                    if (f < prevFrame) frameMonotonic = false;
                    prevMain = m;
                    prevFrame = f;
                    if (mainNext === mainStart && m > mainStart) mainNext = m;
                    if (frameNext === frameStart && f > frameStart) frameNext = f;
                }

                const mainDelta = +(mainNext - mainStart).toFixed(4);
                const frameDelta = +(frameNext - frameStart).toFixed(4);
                return {
                    mainMonotonic,
                    frameMonotonic,
                    mainDelta,
                    frameDelta,
                    timeOriginPositive: Number.isFinite(performance.timeOrigin) && performance.timeOrigin > 0,
                };
            })()"#,
        )
        .expect("evaluate");

    assert_eq!(result["mainMonotonic"], true);
    assert_eq!(result["frameMonotonic"], true);
    assert_eq!(result["timeOriginPositive"], true);
    let main_delta = result["mainDelta"].as_f64().expect("mainDelta");
    let frame_delta = result["frameDelta"].as_f64().expect("frameDelta");
    assert!(
        main_delta >= 0.099 && main_delta < 5.0,
        "expected sub-ms monotonic tick in main window, got {main_delta}"
    );
    assert!(
        frame_delta >= 0.099 && frame_delta < 5.0,
        "expected sub-ms monotonic tick in child frame, got {frame_delta}"
    );
}
