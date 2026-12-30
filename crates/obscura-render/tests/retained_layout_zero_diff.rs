#![cfg(feature = "paint")]

use obscura_dom::parse_html;
use obscura_render::css::StylesheetCache;
use obscura_render::dom::{
    AttributeStyleMutation, NonGeometricStyleCache, RetainedStyleMutation,
};
use obscura_render::style::inline_style_change_preserves_visual_geometry;
use obscura_render::{
    AnimationSample, AnimationTimelineState, CssMediaType, LayoutStyle, RenderResourceCache,
    layout_dom, paint_prepared,
    prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state,
    prepare_dom_with_retained_styles_with_animation_state,
};

#[test]
fn layout_style_size_remains_within_ceiling() {
    assert!(
        std::mem::size_of::<LayoutStyle>() <= 2856,
        "LayoutStyle grew to {} bytes (> 2856)",
        std::mem::size_of::<LayoutStyle>()
    );
}

#[test]
fn inline_visual_geometry_classifier_allows_paint_and_rejects_transform_and_layout() {
    assert!(inline_style_change_preserves_visual_geometry(
        Some("color: red; opacity: 0.5"),
        Some("color: blue; opacity: 0.9; background-color: #eee"),
    ));
    assert!(!inline_style_change_preserves_visual_geometry(
        Some("color: red"),
        Some("color: red; transform: translateX(40px)"),
    ));
    assert!(!inline_style_change_preserves_visual_geometry(
        Some("-webkit-transform: scale(1)"),
        Some("-webkit-transform: scale(2)"),
    ));
    assert!(!inline_style_change_preserves_visual_geometry(
        Some("width: 100px"),
        Some("width: 120px"),
    ));
    assert!(!inline_style_change_preserves_visual_geometry(
        Some("padding: 4px"),
        Some("padding: 8px"),
    ));
}

#[test]
fn definite_border_box_shortcut_matches_full_layout_and_fails_closed_on_unsafe_cases() {
    let html = r#"<!doctype html><html><head><style>
        #ok { box-sizing: border-box; width: 240px; height: 120px; padding: 10px; border: 4px solid #333; }
        #clamped { box-sizing: border-box; width: 300px; max-width: 180px; height: 40px; min-height: 75px; border: 2px solid #000; }
        #hidden-parent { display: none; }
        #hidden-child { box-sizing: border-box; width: 100px; height: 50px; }
        #content-box { box-sizing: content-box; width: 200px; height: 100px; }
        #pct-width { box-sizing: border-box; width: 50%; height: 100px; }
        #flex-parent { display: flex; width: 100px; }
        #flex-child { box-sizing: border-box; width: 200px; height: 60px; }
        #contents-parent { display: contents; }
        #contents-child { box-sizing: border-box; width: 120px; height: 60px; }
        #overflow-pad { box-sizing: border-box; width: 20px; height: 20px; padding: 25px; border: 5px solid #000; }
        #replaced { box-sizing: border-box; width: 100px; height: 100px; }
    </style></head><body>
        <div id="ok"></div>
        <div id="clamped"></div>
        <div id="hidden-parent"><div id="hidden-child"></div></div>
        <div id="content-box"></div>
        <div id="pct-width"></div>
        <div id="flex-parent"><div id="flex-child"></div></div>
        <div id="contents-parent"><div id="contents-child"></div></div>
        <div id="overflow-pad"></div>
        <img id="replaced" alt="x">
    </body></html>"#;

    let tree = parse_html(html);
    let viewport = (800.0, 600.0);
    let full = layout_dom(&tree, viewport);
    let mut sheet_cache = StylesheetCache::default();
    let mut cascade =
        NonGeometricStyleCache::new_cold(&tree, viewport, CssMediaType::Screen, &mut sheet_cache);

    for id_name in ["ok", "clamped"] {
        let id = tree.get_element_by_id(id_name).expect("element exists");
        let rect = full.rects.get(&id).expect("laid out rect");
        let style = full.styles.get(&id).expect("laid out style");
        let expected_cw = (rect.width - style.border.left - style.border.right).max(0.0);
        let expected_ch = (rect.height - style.border.top - style.border.bottom).max(0.0);
        let got = cascade
            .resolve_definite_border_box_metrics(&tree, id)
            .expect("definite border-box shortcut must resolve");
        assert_eq!(got, (rect.width, rect.height, expected_cw, expected_ch), "{id_name}");
    }

    let hidden_child = tree.get_element_by_id("hidden-child").expect("hidden child");
    assert_eq!(
        cascade.resolve_definite_border_box_metrics(&tree, hidden_child),
        Some((0.0, 0.0, 0.0, 0.0))
    );

    for unsafe_id in [
        "content-box",
        "pct-width",
        "flex-child",
        "contents-child",
        "overflow-pad",
        "replaced",
    ] {
        let id = tree.get_element_by_id(unsafe_id).expect("unsafe element exists");
        assert_eq!(
            cascade.resolve_definite_border_box_metrics(&tree, id),
            None,
            "{unsafe_id} must fail closed"
        );
    }

    // Quirks mode must fail closed even on an otherwise definite border-box block.
    let quirks_tree = parse_html(
        r#"<style>#q { box-sizing: border-box; width: 200px; height: 80px; }</style><div id="q"></div>"#,
    );
    assert!(quirks_tree.is_quirks());
    let q_id = quirks_tree.get_element_by_id("q").expect("quirks element");
    let mut q_sheet_cache = StylesheetCache::default();
    let mut q_cascade = NonGeometricStyleCache::new_cold(
        &quirks_tree,
        viewport,
        CssMediaType::Screen,
        &mut q_sheet_cache,
    );
    assert_eq!(q_cascade.resolve_definite_border_box_metrics(&quirks_tree, q_id), None);
}

#[test]
fn zero_layout_diff_retained_reuse_updates_paint_style_and_falls_back_on_geometry_change() {
    let tree = parse_html(
        r#"<!doctype html><html><head><style>
            .card { box-sizing: border-box; width: 200px; height: 80px; background-color: rgb(10, 20, 30); opacity: 1; }
            .card.accent { background-color: rgb(40, 50, 60); opacity: 0.5; }
            .card.wide { width: 320px; }
        </style></head><body>
            <div id="target" class="card">hello</div>
        </body></html>"#,
    );
    let target = tree.get_element_by_id("target").expect("target");
    let viewport = (800.0, 600.0);
    let mut resources = RenderResourceCache::default();
    let mut cache = StylesheetCache::default();
    let mut timeline = AnimationTimelineState::default();

    let initial = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        AnimationSample::document(0.0),
        &mut timeline,
    )
    .expect("initial prepare");
    assert_eq!(initial.border_size(target), Some((200.0, 80.0)));
    assert_eq!(initial.layout().styles[&target].opacity, Some(1.0));

    // 1) Paint-only class toggle -> zero-layout-diff in-place style update.
    tree.with_node_mut(target, |node| {
        node.set_attribute("class", "card accent".to_owned());
    });
    let paint_mutation = RetainedStyleMutation::Attribute(AttributeStyleMutation {
        node: target,
        name: "class".to_owned(),
        old_value: Some("card".to_owned()),
        new_value: Some("card accent".to_owned()),
    });
    let after_paint = prepare_dom_with_retained_styles_with_animation_state(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        initial,
        &[paint_mutation],
        AnimationSample::document(0.0),
        &mut timeline,
    )
    .expect("retained paint-only prepare");
    assert_eq!(after_paint.border_size(target), Some((200.0, 80.0)));
    assert_eq!(after_paint.layout().styles[&target].opacity, Some(0.5));

    // 2) Geometry-changing class toggle -> must fall back to full Taffy layout.
    tree.with_node_mut(target, |node| {
        node.set_attribute("class", "card wide".to_owned());
    });
    let geom_mutation = RetainedStyleMutation::Attribute(AttributeStyleMutation {
        node: target,
        name: "class".to_owned(),
        old_value: Some("card accent".to_owned()),
        new_value: Some("card wide".to_owned()),
    });
    let after_geom = prepare_dom_with_retained_styles_with_animation_state(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        after_paint,
        &[geom_mutation],
        AnimationSample::document(0.0),
        &mut timeline,
    )
    .expect("geometry-changing prepare");
    assert_eq!(after_geom.border_size(target), Some((320.0, 80.0)));
    assert_eq!(after_geom.layout().styles[&target].opacity, Some(1.0));
}

#[test]
fn color_toggle_on_text_leaf_and_inline_span_updates_painted_pixels() {
    let count_channel_dominant = |pixels: &[u8], red: bool| -> usize {
        pixels
            .chunks_exact(4)
            .filter(|px| {
                let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
                a > 0
                    && if red {
                        r > 140 && r > g.saturating_add(50) && r > b.saturating_add(50)
                    } else {
                        b > 140 && b > r.saturating_add(50) && b > g.saturating_add(50)
                    }
            })
            .count()
    };

    let tree = parse_html(
        r#"<!doctype html><html><head><style>
            body { margin: 0; background: #ffffff; font-size: 24px; }
            #leaf { box-sizing: border-box; width: 240px; height: 48px; color: rgb(220, 10, 10); }
            #leaf.blue { color: rgb(10, 20, 230); }
            #para { box-sizing: border-box; width: 320px; height: 48px; color: rgb(30, 30, 30); }
            #span { color: rgb(220, 10, 10); }
            #span.blue { color: rgb(10, 20, 230); }
        </style></head><body>
            <div id="leaf">HELLO</div>
            <p id="para">before <span id="span">WORLD</span> after</p>
        </body></html>"#,
    );
    let leaf = tree.get_element_by_id("leaf").expect("leaf");
    let span = tree.get_element_by_id("span").expect("span");
    let viewport = (360.0, 140.0);
    let mut resources = RenderResourceCache::default();
    let mut cache = StylesheetCache::default();
    let mut timeline = AnimationTimelineState::default();

    let mut prepared = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        AnimationSample::document(0.0),
        &mut timeline,
    )
    .expect("initial prepare");
    let px0 = paint_prepared(&tree, &mut prepared, &mut resources, (0.0, 0.0)).expect("paint 0");
    let red0 = count_channel_dominant(px0.data(), true);
    let blue0 = count_channel_dominant(px0.data(), false);
    assert!(red0 > 20, "expected initial red text pixels, got {red0}");
    assert_eq!(blue0, 0, "expected zero initial blue text pixels");

    // 1) Toggle color on leaf text element -> painted pixels must update from red to blue.
    tree.with_node_mut(leaf, |node| {
        node.set_attribute("class", "blue".to_owned());
    });
    let mut after_leaf = prepare_dom_with_retained_styles_with_animation_state(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        prepared,
        &[RetainedStyleMutation::Attribute(AttributeStyleMutation {
            node: leaf,
            name: "class".to_owned(),
            old_value: None,
            new_value: Some("blue".to_owned()),
        })],
        AnimationSample::document(0.0),
        &mut timeline,
    )
    .expect("after leaf color toggle");
    let px1 =
        paint_prepared(&tree, &mut after_leaf, &mut resources, (0.0, 0.0)).expect("paint 1");
    let red1 = count_channel_dominant(px1.data(), true);
    let blue1 = count_channel_dominant(px1.data(), false);
    assert!(
        blue1 > 10 && red1 < red0,
        "expected leaf toggle to paint blue pixels and reduce red: red {red0}->{red1}, blue {blue0}->{blue1}"
    );

    // 2) Toggle color on inline <span> inside ancestor <p> IFC -> remaining red pixels must turn blue.
    tree.with_node_mut(span, |node| {
        node.set_attribute("class", "blue".to_owned());
    });
    let mut after_span = prepare_dom_with_retained_styles_with_animation_state(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        after_leaf,
        &[RetainedStyleMutation::Attribute(AttributeStyleMutation {
            node: span,
            name: "class".to_owned(),
            old_value: None,
            new_value: Some("blue".to_owned()),
        })],
        AnimationSample::document(0.0),
        &mut timeline,
    )
    .expect("after span color toggle");
    let px2 =
        paint_prepared(&tree, &mut after_span, &mut resources, (0.0, 0.0)).expect("paint 2");
    let red2 = count_channel_dominant(px2.data(), true);
    let blue2 = count_channel_dominant(px2.data(), false);
    assert_eq!(
        red2, 0,
        "expected zero remaining red pixels after inline span toggle, got {red2}"
    );
    assert!(
        blue2 > blue1,
        "expected more blue pixels after inline span toggle: {blue1}->{blue2}"
    );
}
