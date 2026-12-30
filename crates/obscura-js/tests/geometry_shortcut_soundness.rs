#![cfg(feature = "render")]

use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime_with(html: &str) -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(html));
    runtime.run_page_init();
    runtime
}

#[test]
fn definite_border_box_shortcut_preserves_pending_mutations_for_rect_reads() {
    let mut runtime = runtime_with(
        r#"<!doctype html><html><head><style>
            body { margin: 0; }
            #box { box-sizing: border-box; width: 120px; height: 60px; padding: 8px; border: 3px solid #222; }
            #sibling { box-sizing: border-box; width: 100px; height: 40px; }
        </style></head><body>
            <div id="box"></div>
            <div id="sibling"></div>
        </body></html>"#,
    );

    let result = runtime
        .evaluate(
            r#"(() => {
                const box = document.getElementById("box");
                const sib = document.getElementById("sibling");
                const initialRect = sib.getBoundingClientRect();

                // Mutate #box height and read its box metrics (shortcut eligible),
                // then immediately read #sibling's bounding rect (must reflect pending height!).
                box.style.height = "150px";
                box.style.width = "210px";
                const ow = box.offsetWidth;
                const oh = box.offsetHeight;
                const cw = box.clientWidth;
                const ch = box.clientHeight;
                const afterRect = sib.getBoundingClientRect();

                return {
                    ow,
                    oh,
                    cw,
                    ch,
                    initialY: Math.round(initialRect.y),
                    afterY: Math.round(afterRect.y),
                    deltaY: Math.round(afterRect.y - initialRect.y),
                };
            })()"#,
        )
        .expect("shortcut preserves pending mutations");

    assert_eq!(
        result,
        json!({
            "ow": 210,
            "oh": 150,
            "cw": 204,
            "ch": 144,
            "initialY": 60,
            "afterY": 150,
            "deltaY": 90
        })
    );
}

#[test]
fn flex_shrink_display_none_and_quirks_mode_match_exact_layout() {
    let mut runtime = runtime_with(
        r#"<!doctype html><html><head><style>
            body { margin: 0; }
            #flex { display: flex; width: 100px; }
            #a, #b { box-sizing: border-box; width: 100px; height: 50px; flex-shrink: 1; }
            #hide { display: none; }
            #inner { box-sizing: border-box; width: 180px; height: 90px; }
        </style></head><body>
            <div id="flex"><div id="a"></div><div id="b"></div></div>
            <div id="hide"><div id="inner"></div></div>
        </body></html>"#,
    );

    let result = runtime
        .evaluate(
            r#"(() => {
                const a = document.getElementById("a");
                const inner = document.getElementById("inner");
                return {
                    flexShrunkWidth: a.offsetWidth,
                    hiddenWidth: inner.offsetWidth,
                    hiddenClientWidth: inner.clientWidth,
                };
            })()"#,
        )
        .expect("flex and display:none metrics");

    assert_eq!(
        result,
        json!({
            "flexShrunkWidth": 50,
            "hiddenWidth": 0,
            "hiddenClientWidth": 0
        })
    );

    // Quirks mode must not use the border-box shortcut.
    let mut quirks = runtime_with(
        r#"<style>#q { box-sizing: border-box; width: 160px; height: 70px; border: 5px solid #000; }</style><div id="q"></div>"#,
    );
    let q_res = quirks
        .evaluate(
            r#"(() => {
                const q = document.getElementById("q");
                return { ow: q.offsetWidth, oh: q.offsetHeight, cw: q.clientWidth, ch: q.clientHeight };
            })()"#,
        )
        .expect("quirks metrics");
    assert_eq!(q_res, json!({ "ow": 160, "oh": 70, "cw": 150, "ch": 60 }));
}

#[test]
fn inline_transform_updates_bounding_rect_while_paint_only_preserves_geometry_and_updates_computed_style() {
    let mut runtime = runtime_with(
        r#"<!doctype html><html><head><style>
            body { margin: 0; }
            #card { box-sizing: border-box; width: 120px; height: 60px; color: rgb(1, 2, 3); opacity: 1; }
        </style></head><body>
            <div id="card">hello</div>
        </body></html>"#,
    );

    let result = runtime
        .evaluate(
            r#"(() => {
                const card = document.getElementById("card");
                const x0 = Math.round(card.getBoundingClientRect().x);

                // Paint-only inline mutation: rect stays identical, getComputedStyle still updates!
                card.style.color = "rgb(10, 20, 30)";
                card.style.opacity = "0.25";
                const xAfterPaint = Math.round(card.getBoundingClientRect().x);
                const computedOpacity = getComputedStyle(card).opacity;
                const computedColor = getComputedStyle(card).color;

                // Visual transform inline mutation: MUST NOT bypass rect calculation!
                card.style.transform = "translateX(40px)";
                const xAfterTransform = Math.round(card.getBoundingClientRect().x);

                return {
                    x0,
                    xAfterPaint,
                    computedOpacity,
                    computedColor,
                    xAfterTransform,
                };
            })()"#,
        )
        .expect("inline visual geometry and transform checks");

    assert_eq!(
        result,
        json!({
            "x0": 0,
            "xAfterPaint": 0,
            "computedOpacity": "0.25",
            "computedColor": "rgb(10, 20, 30)",
            "xAfterTransform": 40
        })
    );
}

#[test]
fn style_attribute_selector_disables_visual_geometry_inline_bypass() {
    let mut runtime = runtime_with(
        r#"<!doctype html><html><head><style>
            body { margin: 0; }
            #box { box-sizing: border-box; width: 100px; height: 50px; }
            #box[style*="opacity"] { width: 250px; }
        </style></head><body>
            <div id="box"></div>
        </body></html>"#,
    );

    let result = runtime
        .evaluate(
            r#"(() => {
                const box = document.getElementById("box");
                const w0 = Math.round(box.getBoundingClientRect().width);
                box.style.opacity = "0.5";
                const w1 = Math.round(box.getBoundingClientRect().width);
                return { w0, w1 };
            })()"#,
        )
        .expect("style attribute selector guard");

    assert_eq!(result, json!({ "w0": 100, "w1": 250 }));
}

#[test]
fn class_toggle_updates_inherited_child_color_soundly() {
    let mut runtime = runtime_with(
        r#"<!doctype html><html><head><style>
            .card { box-sizing: border-box; width: 180px; height: 60px; color: rgb(10, 20, 30); }
            .card.active { color: rgb(200, 10, 20); }
        </style></head><body>
            <div id="card" class="card"><span id="child">text</span></div>
        </body></html>"#,
    );

    let result = runtime
        .evaluate(
            r#"(() => {
                const card = document.getElementById("card");
                const child = document.getElementById("child");
                const beforeRect = card.getBoundingClientRect();
                const beforeChildColor = getComputedStyle(child).color;
                card.className = "card active";
                const afterRect = card.getBoundingClientRect();
                const afterCardColor = getComputedStyle(card).color;
                const afterChildColor = getComputedStyle(child).color;
                return {
                    sameWidth: Math.round(beforeRect.width) === Math.round(afterRect.width),
                    beforeChildColor,
                    afterCardColor,
                    afterChildColor,
                };
            })()"#,
        )
        .expect("inherited child color update");

    assert_eq!(
        result,
        json!({
            "sameWidth": true,
            "beforeChildColor": "rgb(10, 20, 30)",
            "afterCardColor": "rgb(200, 10, 20)",
            "afterChildColor": "rgb(200, 10, 20)"
        })
    );
}

#[test]
fn single_text_content_preserves_empty_selector_and_style_element_updates() {
    let mut runtime = runtime_with(
        r#"<!doctype html><html><head><style id="dyn">
            #label { box-sizing: border-box; width: 120px; height: 40px; }
            #label:empty { width: 240px; }
            #box { box-sizing: border-box; width: 100px; height: 40px; }
        </style></head><body>
            <div id="label">initial</div>
            <div id="box"></div>
        </body></html>"#,
    );

    let result = runtime
        .evaluate(
            r##"(() => {
                const label = document.getElementById("label");
                const box = document.getElementById("box");
                const dyn = document.getElementById("dyn");
                const wInitial = Math.round(label.getBoundingClientRect().width);

                // In-place non-empty -> non-empty single text update.
                label.textContent = "updated";
                const wUpdated = Math.round(label.getBoundingClientRect().width);

                // Clearing single text node must flip :empty.
                label.textContent = "";
                const wEmpty = Math.round(label.getBoundingClientRect().width);

                // Restoring text from empty must unflip :empty.
                label.textContent = "back";
                const wBack = Math.round(label.getBoundingClientRect().width);

                // Mutating <style>.textContent must invalidate cached stylesheet
                // for both non-empty and cleared text updates.
                const boxBefore = Math.round(box.getBoundingClientRect().width);
                dyn.textContent = "#box { box-sizing: border-box; width: 280px; height: 40px; color: rgb(7, 8, 9); }";
                const boxAfter = Math.round(box.getBoundingClientRect().width);
                const boxColorAfter = getComputedStyle(box).color;
                dyn.textContent = "";
                const boxClearedColor = getComputedStyle(box).color;

                return {
                    wInitial,
                    wUpdated,
                    wEmpty,
                    wBack,
                    boxBefore,
                    boxAfter,
                    boxColorAfter,
                    clearedChanged: boxClearedColor !== boxColorAfter,
                };
            })()"##,
        )
        .expect("single text content soundness");

    assert_eq!(
        result,
        json!({
            "wInitial": 120,
            "wUpdated": 120,
            "wEmpty": 240,
            "wBack": 120,
            "boxBefore": 100,
            "boxAfter": 280,
            "boxColorAfter": "rgb(7, 8, 9)",
            "clearedChanged": true
        })
    );
}
