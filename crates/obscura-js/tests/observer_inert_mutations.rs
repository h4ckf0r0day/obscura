use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

#[tokio::test(flavor = "current_thread")]
async fn inert_dom_mutations_do_not_schedule_observer_checkpoints() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        r#"<!doctype html><html><body>
            <div id="box" data-k="same" style="width:100px;height:40px">ok</div>
        </body></html>"#,
    ));
    #[cfg(feature = "render")]
    rt.set_viewport(400.0, 200.0);
    rt.run_page_init();

    // Register both observers and let initial delivery settle.
    rt.evaluate(
        r#"(() => {
            const box = document.getElementById('box');
            globalThis.__roCount = 0;
            globalThis.__ioCount = 0;
            globalThis.__ro = new ResizeObserver(() => { globalThis.__roCount++; });
            globalThis.__io = new IntersectionObserver(() => { globalThis.__ioCount++; });
            globalThis.__ro.observe(box);
            globalThis.__io.observe(box);
        })()"#,
    )
    .unwrap();
    rt.run_event_loop_bounded(40).await.unwrap();

    // Wrap the recompute hooks to count how many times DOM mutations schedule checkpoints.
    let result = rt
        .evaluate(
            r#"(() => {
                const origRo = globalThis.__obscura_recompute_resizes;
                const origIo = globalThis.__obscura_recompute_intersections;
                let roSched = 0;
                let ioSched = 0;
                globalThis.__obscura_recompute_resizes = () => { roSched++; return origRo(); };
                globalThis.__obscura_recompute_intersections = () => { ioSched++; return origIo(); };

                // Detached subtree construction & attribute writes must be inert.
                const detached = document.createElement('div');
                const child = document.createElement('span');
                detached.appendChild(child);
                detached.setAttribute('data-a', '1');
                detached.setAttribute('style', 'width: 200px');
                child.textContent = 'hello';
                detached.removeAttribute('data-a');

                // No-op writes on a connected element must also be inert.
                const box = document.getElementById('box');
                box.setAttribute('data-k', 'same');
                box.removeAttribute('data-missing');

                const afterInert = { roSched, ioSched };

                // A genuine connected geometry mutation must still schedule both hooks.
                box.style.width = '220px';
                const afterConnected = { roSched, ioSched };

                // Connected removal must also schedule both hooks.
                box.remove();
                const afterRemove = { roSched, ioSched };

                return { afterInert, afterConnected, afterRemove };
            })()"#,
        )
        .unwrap();

    assert_eq!(
        result,
        json!({
            "afterInert": { "roSched": 0, "ioSched": 0 },
            "afterConnected": { "roSched": 1, "ioSched": 1 },
            "afterRemove": { "roSched": 2, "ioSched": 2 },
        })
    );
}

#[cfg(feature = "render")]
#[tokio::test(flavor = "current_thread")]
async fn connected_mutations_and_shadow_dom_still_deliver_resize_observer() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        r#"<!doctype html><html><body>
            <div id="host"></div>
            <div id="box" style="width:100px;height:40px">ok</div>
        </body></html>"#,
    ));
    rt.set_viewport(400.0, 200.0);
    rt.run_page_init();

    rt.evaluate(
        r#"(() => {
            const box = document.getElementById('box');
            const host = document.getElementById('host');
            const sr = host.attachShadow({ mode: 'open' });
            const inner = document.createElement('div');
            inner.style.width = '60px';
            inner.style.height = '20px';
            sr.appendChild(inner);
            globalThis.__inner = inner;
            globalThis.__widths = [];
            globalThis.__shadowWidths = [];
            const detached = document.createElement('div');
            new ResizeObserver((entries) => {
                for (const e of entries) {
                    if (e.target === box) globalThis.__widths.push(e.contentRect.width);
                }
                // Inert write inside callback must not cause a rerun loop.
                detached.setAttribute('data-tick', String(globalThis.__widths.length));
            }).observe(box);
            new ResizeObserver((entries) => {
                for (const e of entries) globalThis.__shadowWidths.push(e.contentRect.width);
            }).observe(inner);
        })()"#,
    )
    .unwrap();
    rt.run_event_loop_bounded(40).await.unwrap();

    rt.evaluate("(() => { document.getElementById('box').style.width = '240px'; globalThis.__inner.style.width = '180px'; })()")
        .unwrap();
    rt.run_event_loop_bounded(40).await.unwrap();

    let widths = rt
        .evaluate("[globalThis.__widths, globalThis.__shadowWidths]")
        .unwrap();
    let box_widths = widths[0].as_array().unwrap();
    let shadow_widths = widths[1].as_array().unwrap();
    assert!(
        box_widths.len() >= 2 && box_widths.last().and_then(|v| v.as_f64()) == Some(240.0),
        "expected ResizeObserver to deliver updated connected width 240, got {:?}",
        box_widths
    );
    assert!(
        shadow_widths.len() >= 2 && shadow_widths.last().and_then(|v| v.as_f64()) == Some(180.0),
        "expected ResizeObserver to deliver updated shadow DOM width 180, got {:?}",
        shadow_widths
    );
}

#[tokio::test(flavor = "current_thread")]
async fn document_write_in_place_text_growth_schedules_observer_checkpoints() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><html><body></body></html>"));
    #[cfg(feature = "render")]
    rt.set_viewport(400.0, 200.0);
    rt.run_page_init();

    rt.evaluate(
        r#"(() => {
            document.open();
            document.write('<div id="box" style="display:inline-block">hi');
            const box = document.getElementById('box');
            globalThis.__ro = new ResizeObserver(() => {});
            globalThis.__io = new IntersectionObserver(() => {});
            globalThis.__ro.observe(box);
            globalThis.__io.observe(box);
        })()"#,
    )
    .unwrap();
    rt.run_event_loop_bounded(40).await.unwrap();

    let counts = rt
        .evaluate(
            r#"(() => {
                const origRo = globalThis.__obscura_recompute_resizes;
                const origIo = globalThis.__obscura_recompute_intersections;
                let roSched = 0;
                let ioSched = 0;
                globalThis.__obscura_recompute_resizes = () => { roSched++; return origRo(); };
                globalThis.__obscura_recompute_intersections = () => { ioSched++; return origIo(); };

                // Appending text to an open element mutates the existing text node
                // in place with no new node placements.
                document.write(' much longer appended text content');
                const afterWrite = { roSched, ioSched };
                document.close();
                const afterClose = { roSched, ioSched };
                return { afterWrite, afterClose };
            })()"#,
        )
        .unwrap();

    assert!(
        counts["afterWrite"]["roSched"].as_f64().unwrap_or(0.0) >= 1.0
            && counts["afterWrite"]["ioSched"].as_f64().unwrap_or(0.0) >= 1.0,
        "expected document.write in-place text growth to schedule observer checkpoints, got {:?}",
        counts
    );
    assert!(
        counts["afterClose"]["roSched"].as_f64().unwrap_or(0.0)
            > counts["afterWrite"]["roSched"].as_f64().unwrap_or(0.0),
        "expected document.close to schedule observer checkpoints, got {:?}",
        counts
    );
}

#[tokio::test(flavor = "current_thread")]
async fn reusing_runtime_with_set_dom_does_not_collide_geometry_generation() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        r#"<!doctype html><html><body><div id="a">1</div></body></html>"#,
    ));
    #[cfg(feature = "render")]
    rt.set_viewport(400.0, 200.0);
    rt.run_page_init();

    // Advance generation on the first document and settle observers so JS
    // records _lastDomGeometryGeneration = 1 (or > 0).
    rt.evaluate(
        r#"(() => {
            const a = document.getElementById('a');
            globalThis.__ro1 = new ResizeObserver(() => {});
            globalThis.__ro1.observe(a);
            a.setAttribute('data-v', '1');
        })()"#,
    )
    .unwrap();
    rt.run_event_loop_bounded(40).await.unwrap();

    // Swap DOM in the same runtime without tearing down V8; the very first
    // connected write on the new document must not collide with the prior
    // _lastDomGeometryGeneration value.
    rt.set_dom(obscura_dom::parse_html(
        r#"<!doctype html><html><body><div id="b">2</div></body></html>"#,
    ));
    rt.run_page_init();

    let scheduled = rt
        .evaluate(
            r#"(() => {
                const origRo = globalThis.__obscura_recompute_resizes;
                let roSched = 0;
                globalThis.__obscura_recompute_resizes = () => { roSched++; return origRo(); };
                const b = document.getElementById('b');
                b.setAttribute('data-v', '2');
                return roSched;
            })()"#,
        )
        .unwrap();

    assert_eq!(
        scheduled.as_f64(),
        Some(1.0),
        "expected first connected write after set_dom reuse to schedule ResizeObserver, got {:?}",
        scheduled
    );
}
