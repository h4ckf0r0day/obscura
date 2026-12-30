use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime_with(html: &str) -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(html));
    runtime.run_page_init();
    runtime
}

#[test]
fn native_rust_dom_mutations_invalidate_cached_get_element_by_id_and_query_selector() {
    let mut runtime = runtime_with(
        r#"<!doctype html><body><div id="a" class="card">one</div><div id="b" class="other">two</div></body>"#,
    );

    let first = runtime
        .evaluate(
            r#"(() => ({
                id: document.getElementById("a")?.textContent ?? null,
                qs: document.querySelector(".card")?.id ?? null,
                missing: document.getElementById("c") === null,
            }))()"#,
        )
        .expect("initial cached reads");
    assert_eq!(first, json!({ "id": "one", "qs": "a", "missing": true }));

    // Mutate DomTree directly from Rust without executing JS (bumps ONLY dom.mutation_generation()).
    runtime.with_dom(|dom| {
        let a = dom.document_element_by_id("a").expect("a");
        let b = dom.document_element_by_id("b").expect("b");
        dom.with_node_mut(a, |node| {
            node.set_attribute("id", "c".to_owned());
            node.set_attribute("class", "retired".to_owned());
        });
        dom.with_node_mut(b, |node| {
            node.set_attribute("class", "card".to_owned());
        });
    });

    let second = runtime
        .evaluate(
            r#"(() => ({
                idA: document.getElementById("a") === null,
                idC: document.getElementById("c")?.textContent ?? null,
                qs: document.querySelector(".card")?.id ?? null,
            }))()"#,
        )
        .expect("post-native-mutation reads");
    assert_eq!(second, json!({ "idA": true, "idC": "one", "qs": "b" }));
}

#[test]
fn shadow_root_detached_document_and_scoped_query_selector_stay_isolated() {
    let mut runtime = runtime_with(
        r#"<!doctype html><body>
            <div id="dup" data-origin="light"></div>
            <section id="s1"><span class="slot" data-k="1"></span></section>
            <section id="s2"><span class="slot" data-k="2"></span></section>
            <div id="host"></div>
        </body>"#,
    );

    let result = runtime
        .evaluate(
            r#"(() => {
                const light = document.getElementById("dup");
                const host = document.getElementById("host");
                const sr = host.attachShadow({ mode: "open" });
                const inner = document.createElement("div");
                inner.id = "dup";
                inner.setAttribute("data-origin", "shadow");
                sr.appendChild(inner);

                const detached = document.implementation.createHTMLDocument("d");
                const dEl = detached.createElement("div");
                dEl.id = "dup";
                dEl.setAttribute("data-origin", "detached");
                detached.body.appendChild(dEl);

                const s1 = document.getElementById("s1");
                const s2 = document.getElementById("s2");

                return {
                    lightOrigin: document.getElementById("dup")?.getAttribute("data-origin"),
                    shadowOrigin: sr.getElementById("dup")?.getAttribute("data-origin"),
                    detachedOrigin: detached.getElementById("dup")?.getAttribute("data-origin"),
                    lightAgain: document.getElementById("dup") === light,
                    scoped1: s1.querySelector(".slot")?.getAttribute("data-k"),
                    scoped2: s2.querySelector(".slot")?.getAttribute("data-k"),
                    invalidQs: document.querySelector("[unclosed") === null,
                    invalidScoped: s1.querySelector("[unclosed") === null,
                };
            })()"#,
        )
        .expect("isolated caches");

    assert_eq!(
        result,
        json!({
            "lightOrigin": "light",
            "shadowOrigin": "shadow",
            "detachedOrigin": "detached",
            "lightAgain": true,
            "scoped1": "1",
            "scoped2": "2",
            "invalidQs": true,
            "invalidScoped": true
        })
    );
}

#[test]
fn dynamic_pseudo_class_selectors_are_never_served_stale() {
    let mut runtime = runtime_with(
        r#"<!doctype html><body>
            <input id="cb" type="checkbox">
            <input id="txt" type="text">
        </body>"#,
    );

    let result = runtime
        .evaluate(
            r#"(() => {
                const cb = document.getElementById("cb");
                const txt = document.getElementById("txt");
                const beforeChecked = document.querySelector("input:checked") === null;
                cb.checked = true;
                const afterChecked = document.querySelector("input:checked") === cb;
                cb.checked = false;
                const afterUnchecked = document.querySelector("input:checked") === null;

                const beforeFocus = document.querySelector("input:focus") === null;
                txt.focus();
                const afterFocus = document.querySelector("input:focus") === txt;

                return { beforeChecked, afterChecked, afterUnchecked, beforeFocus, afterFocus };
            })()"#,
        )
        .expect("dynamic pseudo-classes");

    assert_eq!(
        result,
        json!({
            "beforeChecked": true,
            "afterChecked": true,
            "afterUnchecked": true,
            "beforeFocus": true,
            "afterFocus": true
        })
    );
}

#[test]
fn bounded_read_cache_handles_over_256_entries_and_invalidates_on_mutation() {
    let mut html = String::from("<!doctype html><body>");
    for i in 0..320 {
        html.push_str(&format!(r#"<div id="n{i}" class="c{i}">{i}</div>"#));
    }
    html.push_str("</body>");
    let mut runtime = runtime_with(&html);

    let result = runtime
        .evaluate(
            r#"(() => {
                let matched = 0;
                for (let i = 0; i < 320; i++) {
                    if (document.getElementById("n" + i)?.textContent === String(i)
                        && document.querySelector(".c" + i)?.id === "n" + i) {
                        matched++;
                    }
                }
                const target = document.getElementById("n300");
                target.id = "renamed300";
                return {
                    matched,
                    oldMissing: document.getElementById("n300") === null,
                    newFound: document.getElementById("renamed300") === target,
                };
            })()"#,
        )
        .expect("bounded cache 320 entries");

    assert_eq!(
        result,
        json!({ "matched": 320, "oldMissing": true, "newFound": true })
    );
}

#[cfg(feature = "render")]
#[test]
fn computed_style_cache_invalidates_on_native_mutation_stylesheet_and_viewport() {
    let mut runtime = runtime_with(
        r#"<!doctype html><head><style>
            #box { color: rgb(10, 20, 30); }
            @media (min-width: 900px) { #box { color: rgb(40, 50, 60); } }
        </style></head><body><div id="box">hi</div></body>"#,
    );
    runtime.set_viewport(800.0, 600.0);

    let before = runtime
        .evaluate(r#"getComputedStyle(document.getElementById("box")).color"#)
        .expect("initial computed style");
    assert_eq!(before, json!("rgb(10, 20, 30)"));

    // Viewport resize must invalidate cached getComputedStyle snapshot.
    runtime.set_viewport(1024.0, 768.0);
    let after_resize = runtime
        .evaluate(r#"getComputedStyle(document.getElementById("box")).color"#)
        .expect("post-resize computed style");
    assert_eq!(after_resize, json!("rgb(40, 50, 60)"));

    // Native Rust DOM attribute mutation must invalidate cached getComputedStyle snapshot.
    runtime.with_dom(|dom| {
        let box_id = dom.document_element_by_id("box").expect("box");
        dom.with_node_mut(box_id, |node| {
            node.set_attribute("style", "color: rgb(200, 10, 10)".to_owned());
        });
    });

    let after_native = runtime
        .evaluate(r#"getComputedStyle(document.getElementById("box")).color"#)
        .expect("post-native computed style");
    assert_eq!(after_native, json!("rgb(200, 10, 10)"));
}
