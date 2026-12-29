use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        "<!doctype html><body><main></main><input></body>",
    ));
    rt.run_page_init();
    rt
}

#[test]
fn mutation_hooks_follow_geometry_observer_registration() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const root = document.querySelector('main');
        const list = root.childNodes;
        const input = document.querySelector('input');
        input.focus();
        let ro = 0, io = 0;
        const resize = globalThis.__obscura_recompute_resizes;
        const intersect = globalThis.__obscura_recompute_intersections;
        globalThis.__obscura_recompute_resizes = () => { ro++; resize(); };
        globalThis.__obscura_recompute_intersections = () => { io++; intersect(); };

        const item = document.createElement('span');
        item.textContent = 'hello';
        item.setAttribute('data-id', 'one');
        root.appendChild(item);
        const empty = [ro, io, list.length, item.isConnected];
        const mutations = new MutationObserver(() => {});
        mutations.observe(root, {childList:true});
        item.remove();
        const removed = [ro, io, list.length, item.isConnected, mutations.takeRecords().length];
        mutations.disconnect();

        const resizeObserver = new ResizeObserver(() => {});
        const intersectionObserver = new IntersectionObserver(() => {});
        intersectionObserver.disconnect();
        function write(value) {
            ro = io = 0;
            root.setAttribute('style', 'width:' + value + 'px');
            return [ro, io];
        }
        resizeObserver.observe(root);
        const resizeOnly = write(120);
        resizeObserver.disconnect();
        intersectionObserver.observe(root);
        const intersectionOnly = write(130);
        intersectionObserver.disconnect();
        const idle = write(140);
        const focused = document.activeElement === input;
        input.remove();
        return [empty, removed, resizeOnly, intersectionOnly, idle,
                focused, document.activeElement !== input];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([
            [0, 0, 1, true],
            [0, 0, 0, false, 1],
            [1, 1],
            [1, 1],
            [0, 0],
            true,
            true
        ])
    );
}

#[cfg(feature = "render")]
#[tokio::test(flavor = "current_thread")]
async fn late_observation_delivers_initial_and_changed_geometry() {
    let mut rt = runtime();
    rt.set_viewport(400.0, 200.0);
    rt.evaluate(
        r#"(() => {
        const box = document.createElement('div');
        box.style.cssText = 'width:100px;height:20px';
        document.querySelector('main').appendChild(box);
        globalThis.widths = [];
        globalThis.hits = [];
        new ResizeObserver(entries => widths.push(entries[0].contentRect.width)).observe(box);
        new IntersectionObserver(entries => hits.push(entries[0].isIntersecting)).observe(box);
    })()"#,
    )
    .unwrap();
    rt.run_event_loop_bounded(100).await.unwrap();
    assert_eq!(
        rt.evaluate("[widths, hits]").unwrap(),
        json!([[100], [true]])
    );
    rt.evaluate(
        "document.querySelector('div').style.cssText = 'width:180px;height:20px;margin-top:500px'",
    )
    .unwrap();
    rt.run_event_loop_bounded(100).await.unwrap();
    assert_eq!(
        rt.evaluate("[widths, hits]").unwrap(),
        json!([[100, 180], [true, false]])
    );
}
