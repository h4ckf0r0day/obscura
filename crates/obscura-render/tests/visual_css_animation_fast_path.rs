#![cfg(feature = "paint")]

use std::collections::HashMap;
use obscura_dom::parse_html;
use obscura_render::{
    AnimationFillMode, AnimationSample, AnimationTimelineState, AnimationTiming,
    RenderResourceCache, StylesheetCache, WaapiAnimation, WaapiKeyframe, WaapiPlayState,
    paint_prepared_with_scroll,
    prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state,
    prepare_dom_with_retained_styles_with_animation_state,
};

fn assert_prepared_matches_oracle(
    tree: &obscura_dom::DomTree,
    candidate: &mut obscura_render::PreparedRender,
    candidate_resources: &mut RenderResourceCache,
    oracle: &mut obscura_render::PreparedRender,
    oracle_resources: &mut RenderResourceCache,
    check_nodes: &[obscura_dom::tree::NodeId],
) {
    assert_eq!(candidate.animation_sample(), oracle.animation_sample());
    assert_eq!(candidate.has_active_css_animations(), oracle.has_active_css_animations());
    assert_eq!(candidate.layout().rects, oracle.layout().rects);
    assert_eq!(candidate.layout().translates, oracle.layout().translates);
    assert_eq!(candidate.layout().transforms, oracle.layout().transforms);
    assert_eq!(candidate.layout().clip_rects, oracle.layout().clip_rects);
    assert_eq!(candidate.content_size(), oracle.content_size());
    assert_eq!(candidate.viewport_fixed_nodes(), oracle.viewport_fixed_nodes());
    for &node in check_nodes {
        assert_eq!(
            format!("{:?}", candidate.layout().styles[&node]),
            format!("{:?}", oracle.layout().styles[&node]),
            "LayoutStyle mismatch for node {node:?}"
        );
    }
    let c_scroll = candidate.resolve_scroll_state(tree, (0.0, 0.0), &HashMap::new());
    let o_scroll = oracle.resolve_scroll_state(tree, (0.0, 0.0), &HashMap::new());
    let c_pixels = paint_prepared_with_scroll(tree, candidate, candidate_resources, &c_scroll)
        .expect("candidate paint");
    let o_pixels = paint_prepared_with_scroll(tree, oracle, oracle_resources, &o_scroll)
        .expect("oracle paint");
    assert_eq!(c_pixels.data(), o_pixels.data(), "painted pixels diverged");
}

#[test]
fn declarative_visual_transform_opacity_var_and_important_match_full_rebuild() {
    let html = r#"<!doctype html><style>
        html, body { margin: 0; padding: 0; background: #fff; }
        :root { --shift: 48px; }
        @keyframes spin {
            from { transform: rotate(0deg); }
            to { transform: rotate(360deg); }
        }
        @keyframes fade {
            0% { opacity: 0; }
            50% { opacity: 0.75; }
            100% { opacity: 1; }
        }
        @keyframes var-slide {
            from { transform: translateX(0px); opacity: 0.2; }
            to { transform: translateX(var(--shift)); opacity: 1; }
        }
        #spinner {
            width: 32px; height: 32px; background: #165dff;
            transform: rotate(0deg);
            opacity: 0.6 !important;
            animation: spin 1000ms linear infinite;
        }
        #fader {
            width: 40px; height: 40px; background: #00b42a;
            transform: rotate(25deg) !important;
            animation: fade 1000ms linear infinite;
        }
        #slider {
            width: 30px; height: 20px; background: #f53f3f;
            transform: translateX(0px);
            animation: var-slide 1000ms linear infinite;
        }
    </style>
    <div id="spinner"></div>
    <div id="fader"></div>
    <div id="slider"></div>"#;

    let tree = parse_html(html);
    let nodes = ["spinner", "fader", "slider"]
        .map(|id| tree.get_element_by_id(id).unwrap());
    let viewport = (200.0, 200.0);

    let mut c_res = RenderResourceCache::with_loader(|_url: &str| None);
    let mut c_cache = StylesheetCache::default();
    let mut c_tl = AnimationTimelineState::default();
    let mut candidate = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
        &tree,
        viewport,
        None,
        &mut c_res,
        &[],
        &mut c_cache,
        AnimationSample::document(0.0),
        &mut c_tl,
    )
    .expect("initial prepare");

    for t in [250.0, 625.0, 900.0] {
        candidate = prepare_dom_with_retained_styles_with_animation_state(
            &tree,
            viewport,
            None,
            &mut c_res,
            &[],
            &mut c_cache,
            candidate,
            &[],
            AnimationSample::document(t),
            &mut c_tl,
        )
        .expect("retained advance");

        let mut o_res = RenderResourceCache::with_loader(|_url: &str| None);
        let mut o_cache = StylesheetCache::default();
        let mut o_tl = AnimationTimelineState::default();
        let mut oracle = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
            &tree,
            viewport,
            None,
            &mut o_res,
            &[],
            &mut o_cache,
            AnimationSample::document(t),
            &mut o_tl,
        )
        .expect("oracle prepare");

        assert_prepared_matches_oracle(
            &tree,
            &mut candidate,
            &mut c_res,
            &mut oracle,
            &mut o_res,
            &nodes,
        );
    }
}

#[test]
fn shadow_dom_declarative_keyframes_match_full_rebuild() {
    let html = r#"<!doctype html><div id="host"><template shadowrootmode="open"><style>
        @keyframes spin { from { transform: rotate(0deg); } to { transform: rotate(360deg); } }
        #s { width: 24px; height: 24px; background: #722ed1; transform: rotate(0deg); animation: spin 1000ms linear infinite; }
    </style><div id="s"></div></template></div>"#;
    let tree = parse_html(html);
    let host = tree.get_element_by_id("host").unwrap();
    let sr = tree.shadow_root(host).expect("declarative shadow root");
    let box_el = tree
        .children(sr)
        .into_iter()
        .find(|&n| {
            tree.with_node(n, |node| {
                matches!(&node.data, obscura_dom::tree::NodeData::Element { name, .. } if name.local.as_ref() == "div")
            }) == Some(true)
        })
        .expect("shadow animated child");

    let viewport = (120.0, 120.0);
    let mut c_res = RenderResourceCache::with_loader(|_url: &str| None);
    let mut c_cache = StylesheetCache::default();
    let mut c_tl = AnimationTimelineState::default();
    let mut candidate = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
        &tree,
        viewport,
        None,
        &mut c_res,
        &[],
        &mut c_cache,
        AnimationSample::document(0.0),
        &mut c_tl,
    )
    .expect("initial shadow prepare");

    for t in [250.0, 750.0] {
        candidate = prepare_dom_with_retained_styles_with_animation_state(
            &tree,
            viewport,
            None,
            &mut c_res,
            &[],
            &mut c_cache,
            candidate,
            &[],
            AnimationSample::document(t),
            &mut c_tl,
        )
        .expect("shadow retained advance");

        let mut o_res = RenderResourceCache::with_loader(|_url: &str| None);
        let mut o_cache = StylesheetCache::default();
        let mut o_tl = AnimationTimelineState::default();
        let mut oracle = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
            &tree,
            viewport,
            None,
            &mut o_res,
            &[],
            &mut o_cache,
            AnimationSample::document(t),
            &mut o_tl,
        )
        .expect("shadow oracle prepare");

        assert_prepared_matches_oracle(
            &tree,
            &mut candidate,
            &mut c_res,
            &mut oracle,
            &mut o_res,
            &[box_el],
        );
    }
}

#[test]
fn combined_declarative_css_and_waapi_on_same_node_match_full_rebuild() {
    let html = r#"<!doctype html><style>
        html, body { margin: 0; padding: 0; background: #fff; }
        @keyframes fade { from { opacity: 0.2; } to { opacity: 1; } }
        @keyframes spin { from { transform: rotate(0deg); } to { transform: rotate(360deg); } }
        #a { width: 32px; height: 32px; background: #165dff; transform: translateX(0px); animation: fade 1000ms linear infinite; }
        #b { width: 32px; height: 32px; background: #f77234; transform: rotate(0deg); animation: spin 1000ms linear infinite; }
    </style><div id="a"></div><div id="b"></div>"#;
    let tree = parse_html(html);
    let a = tree.get_element_by_id("a").unwrap();
    let b = tree.get_element_by_id("b").unwrap();

    let make_tl = || {
        let mut tl = AnimationTimelineState::default();
        tl.register_waapi(WaapiAnimation {
            id: 1,
            node: a,
            keyframes: vec![WaapiKeyframe {
                offset: 1.0,
                opacity: None,
                transform: Some("translateX(60px)".into()),
            }],
            timing: AnimationTiming {
                duration_ms: 1000.0,
                fill_mode: AnimationFillMode::Both,
                ..Default::default()
            },
            easing: None,
            linear_easing: None,
            start_time_ms: 0.0,
            hold_time_ms: None,
            play_state: WaapiPlayState::Running,
        });
        tl.register_waapi(WaapiAnimation {
            id: 2,
            node: b,
            keyframes: vec![WaapiKeyframe {
                offset: 1.0,
                opacity: Some(0.25),
                transform: None,
            }],
            timing: AnimationTiming {
                duration_ms: 1000.0,
                fill_mode: AnimationFillMode::Both,
                ..Default::default()
            },
            easing: None,
            linear_easing: None,
            start_time_ms: 0.0,
            hold_time_ms: None,
            play_state: WaapiPlayState::Running,
        });
        tl
    };

    let viewport = (200.0, 140.0);
    let mut c_res = RenderResourceCache::with_loader(|_url: &str| None);
    let mut c_cache = StylesheetCache::default();
    let mut c_tl = make_tl();
    let mut candidate = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
        &tree,
        viewport,
        None,
        &mut c_res,
        &[],
        &mut c_cache,
        AnimationSample::document(0.0),
        &mut c_tl,
    )
    .expect("initial combined prepare");

    for t in [250.0, 600.0] {
        candidate = prepare_dom_with_retained_styles_with_animation_state(
            &tree,
            viewport,
            None,
            &mut c_res,
            &[],
            &mut c_cache,
            candidate,
            &[],
            AnimationSample::document(t),
            &mut c_tl,
        )
        .expect("combined retained advance");

        let mut o_res = RenderResourceCache::with_loader(|_url: &str| None);
        let mut o_cache = StylesheetCache::default();
        let mut o_tl = make_tl();
        let mut oracle = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
            &tree,
            viewport,
            None,
            &mut o_res,
            &[],
            &mut o_cache,
            AnimationSample::document(t),
            &mut o_tl,
        )
        .expect("combined oracle prepare");

        assert_prepared_matches_oracle(
            &tree,
            &mut candidate,
            &mut c_res,
            &mut oracle,
            &mut o_res,
            &[a, b],
        );
    }
}

#[test]
fn delayed_cb_flip_and_non_visual_fall_back_with_oracle_parity() {
    // `fill-mode: none` leaves CB_TRIGGER_TRANSFORM=false at t=0 and flips it
    // to true at t=150ms, changing the containing block of `.fixed`.
    let html = r#"<!doctype html><style>
        html, body { margin: 0; padding: 0; background: #fff; }
        @keyframes pop { from { transform: translateX(0px); } to { transform: translateX(40px); } }
        #delayed-cb { margin: 20px 0 0 30px; width: 40px; height: 40px; background: red; animation: pop 500ms linear 100ms none; }
        #delayed-cb > .fixed { position: fixed; left: 5px; top: 5px; width: 10px; height: 10px; background: blue; }
    </style>
    <div id="delayed-cb"><div class="fixed" id="fixed-child"></div></div>"#;
    let tree = parse_html(html);
    let nodes = ["delayed-cb", "fixed-child"].map(|id| tree.get_element_by_id(id).unwrap());
    let viewport = (200.0, 120.0);

    let mut c_res = RenderResourceCache::with_loader(|_url: &str| None);
    let mut c_cache = StylesheetCache::default();
    let mut c_tl = AnimationTimelineState::default();
    let mut candidate = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
        &tree,
        viewport,
        None,
        &mut c_res,
        &[],
        &mut c_cache,
        AnimationSample::document(0.0),
        &mut c_tl,
    )
    .expect("initial delayed-cb prepare");

    for t in [150.0, 350.0, 700.0] {
        candidate = prepare_dom_with_retained_styles_with_animation_state(
            &tree,
            viewport,
            None,
            &mut c_res,
            &[],
            &mut c_cache,
            candidate,
            &[],
            AnimationSample::document(t),
            &mut c_tl,
        )
        .expect("delayed-cb advance");

        let mut o_res = RenderResourceCache::with_loader(|_url: &str| None);
        let mut o_cache = StylesheetCache::default();
        let mut o_tl = AnimationTimelineState::default();
        let mut oracle = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
            &tree,
            viewport,
            None,
            &mut o_res,
            &[],
            &mut o_cache,
            AnimationSample::document(t),
            &mut o_tl,
        )
        .expect("delayed-cb oracle");

        assert_prepared_matches_oracle(
            &tree,
            &mut candidate,
            &mut c_res,
            &mut oracle,
            &mut o_res,
            &nodes,
        );
    }
}

#[test]
fn finite_end_crossing_negative_delay_same_property_waapi_and_cancel_match_oracle() {
    // 1. Finite animations crossing end (fill: none & fill: forwards) + negative delay.
    let html = r#"<!doctype html><style>
        html, body { margin: 0; padding: 0; background: #fff; }
        @keyframes spin { from { transform: rotate(0deg); } to { transform: rotate(360deg); } }
        @keyframes fade { from { opacity: 0.1; } to { opacity: 0.9; } }
        #spin-nobase { width: 24px; height: 24px; background: #165dff; animation: spin 500ms linear 1 none; }
        #fade-fwd { width: 24px; height: 24px; background: #00b42a; animation: fade 500ms linear 1 forwards; }
        #neg-delay { width: 24px; height: 24px; background: #f53f3f; animation: spin 1000ms linear -400ms 1 forwards; }
        #same-prop { width: 24px; height: 24px; background: #722ed1; transform: translateX(0px); animation: spin 500ms linear 1 forwards; }
    </style>
    <div id="spin-nobase"></div>
    <div id="fade-fwd"></div>
    <div id="neg-delay"></div>
    <div id="same-prop"></div>"#;
    let tree = parse_html(html);
    let nodes = ["spin-nobase", "fade-fwd", "neg-delay", "same-prop"]
        .map(|id| tree.get_element_by_id(id).unwrap());
    let same_prop = nodes[3];
    let make_tl = || {
        let mut tl = AnimationTimelineState::default();
        // Same-property (transform) WAAPI running past the CSS animation's 500ms end.
        tl.register_waapi(WaapiAnimation {
            id: 7,
            node: same_prop,
            keyframes: vec![WaapiKeyframe {
                offset: 1.0,
                opacity: None,
                transform: Some("translateX(50px)".into()),
            }],
            timing: AnimationTiming {
                duration_ms: 1000.0,
                fill_mode: AnimationFillMode::Both,
                ..Default::default()
            },
            easing: None,
            linear_easing: None,
            start_time_ms: 0.0,
            hold_time_ms: None,
            play_state: WaapiPlayState::Running,
        });
        tl
    };
    let viewport = (200.0, 140.0);
    let mut c_res = RenderResourceCache::with_loader(|_url: &str| None);
    let mut c_cache = StylesheetCache::default();
    let mut c_tl = make_tl();
    let mut candidate = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
        &tree,
        viewport,
        None,
        &mut c_res,
        &[],
        &mut c_cache,
        AnimationSample::document(0.0),
        &mut c_tl,
    )
    .expect("initial finite prepare");

    for t in [250.0, 550.0, 800.0, 1100.0] {
        candidate = prepare_dom_with_retained_styles_with_animation_state(
            &tree,
            viewport,
            None,
            &mut c_res,
            &[],
            &mut c_cache,
            candidate,
            &[],
            AnimationSample::document(t),
            &mut c_tl,
        )
        .expect("finite advance");

        let mut o_res = RenderResourceCache::with_loader(|_url: &str| None);
        let mut o_cache = StylesheetCache::default();
        let mut o_tl = make_tl();
        let mut oracle = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
            &tree,
            viewport,
            None,
            &mut o_res,
            &[],
            &mut o_cache,
            AnimationSample::document(t),
            &mut o_tl,
        )
        .expect("finite oracle");

        assert_prepared_matches_oracle(
            &tree,
            &mut candidate,
            &mut c_res,
            &mut oracle,
            &mut o_res,
            &nodes,
        );
    }

    // 2. Cancelling WAAPI on a sibling while a CSS animation remains active must
    // still restore the cancelled node's base style.
    c_tl.cancel_waapi(7);
    candidate = prepare_dom_with_retained_styles_with_animation_state(
        &tree,
        viewport,
        None,
        &mut c_res,
        &[],
        &mut c_cache,
        candidate,
        &[],
        AnimationSample::document(1200.0),
        &mut c_tl,
    )
    .expect("post-cancel advance");

    let mut o_res = RenderResourceCache::with_loader(|_url: &str| None);
    let mut o_cache = StylesheetCache::default();
    let mut o_tl = make_tl();
    o_tl.cancel_waapi(7);
    let mut oracle = prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
        &tree,
        viewport,
        None,
        &mut o_res,
        &[],
        &mut o_cache,
        AnimationSample::document(1200.0),
        &mut o_tl,
    )
    .expect("post-cancel oracle");

    assert_prepared_matches_oracle(
        &tree,
        &mut candidate,
        &mut c_res,
        &mut oracle,
        &mut o_res,
        &nodes,
    );
}
