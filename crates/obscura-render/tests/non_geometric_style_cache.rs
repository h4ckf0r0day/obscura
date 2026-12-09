#![cfg(feature = "paint")]

use obscura_dom::parse_html;
use obscura_render::css::StylesheetCache;
use obscura_render::dom::NonGeometricStyleCache;
use obscura_render::{prepare_dom, CssMediaType, RenderResourceCache};

#[test]
fn non_geometric_cache_matches_prepared_render_across_expanded_properties_and_custom_vars() {
    let tree = parse_html(
        r#"<html><head><style>
            :root { --primary: #165dff; --shared: 12px; }
            .parent {
                overflow-x: hidden;
                overflow-y: visible;
                color: rgb(10, 20, 30);
                --branch: parent-val;
            }
            .child {
                overflow: inherit;
                box-sizing: border-box;
                display: flex;
                flex-direction: column-reverse;
                flex-wrap: wrap;
                align-items: center;
                justify-content: space-between;
                align-content: flex-end;
                text-overflow: ellipsis;
                vertical-align: middle;
                table-layout: fixed;
                border-top: 2px dashed;
                border-right: 1px solid rgb(255, 0, 0);
                outline: 1px dotted rgb(0, 128, 0);
                --local: child-val;
            }
            .sibling {
                overflow: clip visible;
                display: grid;
                grid-auto-flow: column dense;
                --branch: sibling-val;
            }
        </style></head><body>
            <div class="parent">
                <div id="a" class="child">A</div>
            </div>
            <div id="b" class="sibling">B</div>
        </body></html>"#,
    );
    let viewport = (800.0, 600.0);
    let mut resources = RenderResourceCache::default();
    let prepared = prepare_dom(&tree, viewport, None, &mut resources).expect("prepared render");
    let mut sheet_cache = StylesheetCache::default();
    let mut cache = NonGeometricStyleCache::new_cold(
        &tree,
        viewport,
        CssMediaType::Screen,
        &mut sheet_cache,
    );

    let id_a = tree.get_element_by_id("a").unwrap();
    let id_b = tree.get_element_by_id("b").unwrap();

    for (label, id) in [("a", id_a), ("b", id_b)] {
        let full = prepared.computed_style(id).expect("full computed style");
        let fast = cache.resolve(&tree, id, "overflow").expect("fast non-geometric style");
        for (prop, fast_val) in &fast {
            let full_val = full
                .get(prop)
                .unwrap_or_else(|| panic!("property {prop} missing from full computed_style"));
            assert_eq!(
                fast_val, full_val,
                "mismatch on #{label} for property {prop}: fast={fast_val:?} vs full={full_val:?}"
            );
        }
    }

    // Verify specific computed values including CSS Overflow axis coupling & inheritance.
    let fast_a = cache.resolve(&tree, id_a, "overflow").unwrap();
    assert_eq!(fast_a.get("overflow").map(String::as_str), Some("hidden auto"));
    assert_eq!(fast_a.get("overflow-x").map(String::as_str), Some("hidden"));
    assert_eq!(fast_a.get("overflow-y").map(String::as_str), Some("auto"));
    assert_eq!(fast_a.get("box-sizing").map(String::as_str), Some("border-box"));
    assert_eq!(fast_a.get("flex-direction").map(String::as_str), Some("column-reverse"));
    assert_eq!(fast_a.get("border-top-style").map(String::as_str), Some("dashed"));
    assert_eq!(fast_a.get("border-top-color").map(String::as_str), Some("rgb(10, 20, 30)"));
    assert_eq!(fast_a.get("border-right-color").map(String::as_str), Some("rgb(255, 0, 0)"));
    assert_eq!(fast_a.get("outline-style").map(String::as_str), Some("dotted"));
    assert_eq!(fast_a.get("outline-color").map(String::as_str), Some("rgb(0, 128, 0)"));

    let fast_b = cache.resolve(&tree, id_b, "overflow").unwrap();
    assert_eq!(fast_b.get("overflow").map(String::as_str), Some("clip visible"));
    assert_eq!(fast_b.get("grid-auto-flow").map(String::as_str), Some("column dense"));

    // Custom properties must re-hydrate even after branch switching pruned #a's map.
    assert_eq!(
        cache.resolve_custom_property(&tree, id_b, "--branch").as_deref(),
        Some("sibling-val")
    );
    assert_eq!(
        cache.resolve_custom_property(&tree, id_a, "--primary").as_deref(),
        Some("#165dff")
    );
    assert_eq!(
        cache.resolve_custom_property(&tree, id_a, "--branch").as_deref(),
        Some("parent-val")
    );
    assert_eq!(
        cache.resolve_custom_property(&tree, id_a, "--local").as_deref(),
        Some("child-val")
    );
    assert_eq!(
        cache.resolve_custom_property(&tree, id_a, "--missing").as_deref(),
        Some("")
    );
}

#[test]
fn non_geometric_cache_check_visibility_matches_prepared_render() {
    let tree = parse_html(
        r#"<html><head><style>
            .none { display: none; }
            .contents { display: contents; }
            .hidden { visibility: hidden; }
            .zero { opacity: 0; }
        </style></head><body>
            <div id="visible">ok</div>
            <div class="none"><span id="in-none">no</span></div>
            <div id="is-contents" class="contents"><span id="in-contents">yes</span></div>
            <div class="hidden"><span id="in-hidden">hidden</span></div>
            <div class="zero"><span id="in-zero">zero</span></div>
            <details><summary id="sum">open</summary><p id="in-closed-details">closed</p></details>
        </body></html>"#,
    );
    let viewport = (800.0, 600.0);
    let mut resources = RenderResourceCache::default();
    let prepared = prepare_dom(&tree, viewport, None, &mut resources).expect("prepared render");
    let mut sheet_cache = StylesheetCache::default();
    let mut cache = NonGeometricStyleCache::new_cold(
        &tree,
        viewport,
        CssMediaType::Screen,
        &mut sheet_cache,
    );

    for name in [
        "visible",
        "in-none",
        "is-contents",
        "in-contents",
        "in-hidden",
        "in-zero",
        "sum",
        "in-closed-details",
    ] {
        let id = tree.get_element_by_id(name).unwrap();
        for check_opacity in [false, true] {
            for check_vis in [false, true] {
                let expected = prepared.check_visibility(&tree, id, check_opacity, check_vis);
                let actual = cache
                    .check_visibility(&tree, id, check_opacity, check_vis)
                    .expect("cascade check_visibility");
                assert_eq!(
                    actual, expected,
                    "check_visibility mismatch on #{name} (opacity={check_opacity}, vis={check_vis})"
                );
            }
        }
    }
}

#[test]
fn non_geometric_cache_bails_out_when_border_color_is_animated() {
    let tree = parse_html(
        r#"<html><head><style>
            @keyframes pulse { from { border-top-color: red; } to { border-top-color: blue; } }
            #anim { border-top: 2px solid red; animation: pulse 1s linear infinite; }
        </style></head><body><div id="anim">x</div></body></html>"#,
    );
    let viewport = (800.0, 600.0);
    let mut sheet_cache = StylesheetCache::default();
    let mut cache = NonGeometricStyleCache::new_cold(
        &tree,
        viewport,
        CssMediaType::Screen,
        &mut sheet_cache,
    );
    let id = tree.get_element_by_id("anim").unwrap();
    assert!(
        cache.resolve(&tree, id, "border-top-color").is_none(),
        "animated border-top-color must fall back to live animation sampling"
    );
}

#[test]
fn non_geometric_cache_matches_prepared_render_for_box_sizing_inherit_table_valign_and_rtl_borders() {
    let tree = parse_html(
        r#"<html><head><style>
            html { box-sizing: border-box; }
            body, .inherit-box { box-sizing: inherit; }
            .top-row { vertical-align: top; }
            .logical { border-inline-start: 2px solid rgb(255, 0, 0); }
        </style></head><body>
            <div id="box" class="inherit-box">box</div>
            <table>
                <tr><td id="td-default">cell</td></tr>
                <tr class="top-row"><td id="td-top">cell</td></tr>
            </table>
            <div dir="rtl"><div id="rtl" class="logical">rtl</div></div>
        </body></html>"#,
    );
    let viewport = (800.0, 600.0);
    let mut resources = RenderResourceCache::default();
    let prepared = prepare_dom(&tree, viewport, None, &mut resources).expect("prepared render");
    let mut sheet_cache = StylesheetCache::default();
    let mut cache = NonGeometricStyleCache::new_cold(
        &tree,
        viewport,
        CssMediaType::Screen,
        &mut sheet_cache,
    );

    for name in ["box", "td-default", "td-top", "rtl"] {
        let id = tree.get_element_by_id(name).unwrap();
        let full = prepared.computed_style(id).expect("full computed style");
        let fast = cache.resolve(&tree, id, "box-sizing").expect("fast non-geometric style");
        for (prop, fast_val) in &fast {
            assert_eq!(
                fast_val,
                full.get(prop).unwrap(),
                "mismatch on #{name} for {prop}"
            );
        }
    }

    let box_style = cache.resolve(&tree, tree.get_element_by_id("box").unwrap(), "box-sizing").unwrap();
    assert_eq!(box_style.get("box-sizing").map(String::as_str), Some("border-box"));

    let td_def = cache.resolve(&tree, tree.get_element_by_id("td-default").unwrap(), "vertical-align").unwrap();
    assert_eq!(td_def.get("vertical-align").map(String::as_str), Some("middle"));

    let td_top = cache.resolve(&tree, tree.get_element_by_id("td-top").unwrap(), "vertical-align").unwrap();
    assert_eq!(td_top.get("vertical-align").map(String::as_str), Some("top"));

    let rtl = cache.resolve(&tree, tree.get_element_by_id("rtl").unwrap(), "border-right-style").unwrap();
    assert_eq!(rtl.get("border-right-style").map(String::as_str), Some("solid"));
    assert_eq!(rtl.get("border-right-color").map(String::as_str), Some("rgb(255, 0, 0)"));
    assert_eq!(rtl.get("border-left-style").map(String::as_str), Some("none"));
}

#[test]
fn non_geometric_cache_bails_out_for_unnamed_style_container_queries() {
    let tree = parse_html(
        r#"<html><head><style>
            .host { --theme: dark; }
            @container style(--theme: dark) {
                #target { overflow: hidden; display: none; --out: matched; }
            }
        </style></head><body>
            <div class="host"><div id="target">x</div></div>
        </body></html>"#,
    );
    let viewport = (800.0, 600.0);
    let mut sheet_cache = StylesheetCache::default();
    let mut cache = NonGeometricStyleCache::new_cold(
        &tree,
        viewport,
        CssMediaType::Screen,
        &mut sheet_cache,
    );
    let id = tree.get_element_by_id("target").unwrap();
    assert!(cache.resolve(&tree, id, "overflow").is_none());
    assert!(cache.resolve_custom_property(&tree, id, "--out").is_none());
    assert!(cache.check_visibility(&tree, id, false, false).is_none());
}
