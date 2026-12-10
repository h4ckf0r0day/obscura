#![cfg(feature = "paint")]

use std::collections::{HashMap, HashSet};

use obscura_dom::tree::{DomTree, NodeData, NodeId, ShadowRootMode};
use obscura_dom::{parse_fragment, parse_html};
use obscura_render::{
    paint_prepared, prepare_dom_with_dynamic_fonts_and_stylesheet_cache,
    prepare_dom_with_retained_styles, AttributeStyleMutation, PreparedRender, RenderResourceCache,
    RetainedStyleMutation, StylesheetCache, TreeStyleMutation,
};

#[path = "../../test-support/allocations.rs"]
mod allocations;

fn new_element(tree: &DomTree, tag: &str) -> NodeId {
    let frag = parse_fragment(&format!("<{tag}></{tag}>"));
    let src_id = frag
        .descendants(frag.document())
        .into_iter()
        .find(|id| {
            frag.borrow_node(*id).is_some_and(|n| {
                n.as_element()
                    .is_some_and(|el| el.local.as_ref().eq_ignore_ascii_case(tag))
            })
        })
        .expect("parsed element");
    let data = frag.get_node(src_id).unwrap().data.clone();
    tree.new_node(data)
}

fn new_text(tree: &DomTree, contents: &str) -> NodeId {
    tree.new_node(NodeData::Text {
        contents: contents.to_string(),
    })
}

fn set_attr(tree: &DomTree, node: NodeId, name: &str, value: &str) {
    tree.with_node_mut(node, |n| n.set_attribute(name, value.to_string()));
}

fn get_attr(tree: &DomTree, node: NodeId, name: &str) -> Option<String> {
    tree.with_node(node, |n| n.get_attribute(name).map(str::to_owned))
        .flatten()
}

fn assert_prepared_parity(
    tree: &DomTree,
    viewport: (f32, f32),
    candidate: &mut PreparedRender,
    label: &str,
) {
    let mut oracle_resources = RenderResourceCache::default();
    let mut oracle_cache = StylesheetCache::default();
    let mut oracle = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
        tree,
        viewport,
        None,
        &mut oracle_resources,
        &[],
        &mut oracle_cache,
    )
    .expect("oracle prepare");

    assert_eq!(
        candidate.content_size(),
        oracle.content_size(),
        "{label}: content_size mismatch"
    );
    assert_eq!(
        candidate.viewport_fixed_nodes(),
        oracle.viewport_fixed_nodes(),
        "{label}: viewport_fixed_nodes mismatch"
    );
    assert_eq!(
        candidate.scroll_container_nodes().collect::<Vec<_>>(),
        oracle.scroll_container_nodes().collect::<Vec<_>>(),
        "{label}: scroll_container_nodes mismatch"
    );

    {
        let cl = candidate.layout();
        let ol = oracle.layout();
        assert_eq!(cl.rects, ol.rects, "{label}: rects mismatch");
        assert_eq!(
            cl.inline_fragments, ol.inline_fragments,
            "{label}: inline_fragments mismatch"
        );
        assert_eq!(
            cl.clip_rects, ol.clip_rects,
            "{label}: clip_rects mismatch"
        );
        assert_eq!(
            cl.translates, ol.translates,
            "{label}: translates mismatch"
        );
        assert_eq!(
            cl.transforms, ol.transforms,
            "{label}: transforms mismatch"
        );
        assert_eq!(
            cl.custom_properties, ol.custom_properties,
            "{label}: custom_properties mismatch"
        );

        let c_style_keys: HashSet<NodeId> = cl.styles.keys().copied().collect();
        let o_style_keys: HashSet<NodeId> = ol.styles.keys().copied().collect();
        assert_eq!(c_style_keys, o_style_keys, "{label}: style keys mismatch");
        for id in &o_style_keys {
            assert_eq!(
                format!("{:?}", cl.styles[id]),
                format!("{:?}", ol.styles[id]),
                "{label}: style mismatch for node {id:?}"
            );
        }
    }

    let style_keys: Vec<NodeId> = oracle.layout().styles.keys().copied().collect();
    let scroll_requests: HashMap<NodeId, (f32, f32)> = oracle
        .scroll_container_nodes()
        .map(|id| (id, (15.0, 25.0)))
        .collect();
    let c_scroll = candidate.resolve_scroll_state(tree, (0.0, 40.0), &scroll_requests);
    let o_scroll = oracle.resolve_scroll_state(tree, (0.0, 40.0), &scroll_requests);
    for id in &style_keys {
        assert_eq!(
            candidate.element_scroll_metrics(*id, &c_scroll),
            oracle.element_scroll_metrics(*id, &o_scroll),
            "{label}: element_scroll_metrics mismatch for {id:?}"
        );
        assert_eq!(
            candidate.viewport_rect_with_scroll(*id, &c_scroll),
            oracle.viewport_rect_with_scroll(*id, &o_scroll),
            "{label}: viewport_rect_with_scroll mismatch for {id:?}"
        );
        assert_eq!(
            candidate.viewport_client_rects_with_scroll(*id, &c_scroll),
            oracle.viewport_client_rects_with_scroll(*id, &o_scroll),
            "{label}: viewport_client_rects_with_scroll mismatch for {id:?}"
        );
    }

    let mut cand_res = RenderResourceCache::default();
    let c_pix = paint_prepared(tree, candidate, &mut cand_res, (0.0, 0.0)).expect("candidate paint");
    let o_pix =
        paint_prepared(tree, &mut oracle, &mut oracle_resources, (0.0, 0.0)).expect("oracle paint");
    assert_eq!(
        c_pix.data(),
        o_pix.data(),
        "{label}: painted RGBA pixels mismatch"
    );
}

fn make_rows_html(row_count: usize, extra_css: &str) -> String {
    let mut rows = String::new();
    for i in 0..row_count {
        rows.push_str(&format!(
            "<div class='row'><div class='cell'>Row {i}</div>\
             <div class='cell'>Longer description text for row {i}</div>\
             <div class='cell'><span class='tag'>Active</span></div></div>"
        ));
    }
    format!(
        "<!doctype html><html><head><style>\
         body {{ margin: 0; font-family: sans-serif; }}\
         .row {{ display: flex; padding: 8px; border-bottom: 1px solid #eee; }}\
         .cell {{ width: 220px; padding: 0 8px; font-size: 13px; line-height: 20px; }}\
         .tag {{ display: inline-flex; padding: 0 8px; background: #e8f3ff; color: #165dff; }}\
         {extra_css}\
         </style></head><body><div id='app'>{rows}</div></body></html>"
    )
}

fn create_mirror(tree: &DomTree, style_attr: &str) -> NodeId {
    let mirror = new_element(tree, "div");
    set_attr(tree, mirror, "style", style_attr);
    mirror
}

#[test]
fn offscreen_fixed_mirror_binary_search_lifecycle_hits_fast_path_matches_oracle_and_recycles_slots()
{
    let viewport = (1280.0, 720.0);
    let tree = parse_html(&make_rows_html(40, ""));
    let body = tree.query_selector("body").unwrap().unwrap();
    let mut resources = RenderResourceCache::default();
    let mut cache = StylesheetCache::default();
    let mut prepared = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
    )
    .unwrap();
    assert_eq!(prepared.isolated_oof_patch_count(), 0);
    let baseline_active_items = prepared.layout().text_engine.len();
    let baseline_slot_capacity = prepared.layout().text_engine.slot_capacity();

    let mirror_style = "position: fixed; left: 0; top: -9999px; width: 180px; \
                        font-size: 13px; line-height: 20px; word-break: break-all; \
                        overflow: hidden; visibility: hidden;";
    let long_text = "Payin_Ecom_CS_Graph_Leiden_Member_Very_Long_Datasource_Name_0123456789";

    // Cell 0: append mirror + initial text -> must hit fast path.
    let mirror0 = create_mirror(&tree, mirror_style);
    tree.append_child(body, mirror0);
    let mut current_text = new_text(&tree, &format!("{}...", &long_text[..35]));
    tree.append_child(mirror0, current_text);
    prepared = prepare_dom_with_retained_styles(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        prepared,
        &[
            RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: mirror0,
                old_parent: None,
                new_parent: body,
            }),
            RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: current_text,
                old_parent: None,
                new_parent: mirror0,
            }),
        ],
    )
    .unwrap();
    let mut expected_hits = 1;
    assert_eq!(prepared.isolated_oof_patch_count(), expected_hits);
    assert_prepared_parity(&tree, viewport, &mut prepared, "cell0 mount");
    let h_mid = prepared.layout().rects[&mirror0].height;
    assert!(h_mid >= 20.0, "expected positive mirror height, got {h_mid}");

    // Binary-search text replacements inside mirror0 -> every step must hit fast path.
    let mut observed_heights = Vec::new();
    for len in [70usize, 10, 50, 22, 65, 16] {
        tree.remove_child(current_text);
        let next_text = new_text(&tree, &format!("{}...", &long_text[..len]));
        tree.append_child(mirror0, next_text);
        prepared = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut resources,
            &[],
            &mut cache,
            prepared,
            &[
                RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                    node: current_text,
                    old_parent: mirror0,
                    had_next_element_sibling: false,
                }),
                RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                    node: next_text,
                    old_parent: None,
                    new_parent: mirror0,
                }),
            ],
        )
        .unwrap();
        current_text = next_text;
        expected_hits += 1;
        assert_eq!(
            prepared.isolated_oof_patch_count(),
            expected_hits,
            "cell0 len={len} should hit fast path"
        );
        assert_prepared_parity(&tree, viewport, &mut prepared, &format!("cell0 len={len}"));
        observed_heights.push(prepared.layout().rects[&mirror0].height);
    }
    assert!(
        observed_heights[0] > observed_heights[1],
        "expected wrapped height {} > single-line height {}",
        observed_heights[0],
        observed_heights[1]
    );

    // Cross-cell batch: remove mirror0 and mount mirror1 + text in the SAME flush.
    tree.remove_child(mirror0);
    let mirror1 = create_mirror(&tree, mirror_style);
    tree.append_child(body, mirror1);
    let text1 = new_text(&tree, "Short text");
    tree.append_child(mirror1, text1);
    prepared = prepare_dom_with_retained_styles(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        prepared,
        &[
            RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: mirror0,
                old_parent: body,
                had_next_element_sibling: false,
            }),
            RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: mirror1,
                old_parent: None,
                new_parent: body,
            }),
            RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: text1,
                old_parent: None,
                new_parent: mirror1,
            }),
        ],
    )
    .unwrap();
    expected_hits += 1;
    assert_eq!(prepared.isolated_oof_patch_count(), expected_hits);
    assert_prepared_parity(&tree, viewport, &mut prepared, "cross-cell remove+mount");
    assert!(!prepared.layout().rects.contains_key(&mirror0));

    // Final pure removal batch (live_roots is empty) -> must hit fast path & reclaim slot.
    tree.remove_child(mirror1);
    prepared = prepare_dom_with_retained_styles(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        prepared,
        &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
            node: mirror1,
            old_parent: body,
            had_next_element_sibling: false,
        })],
    )
    .unwrap();
    expected_hits += 1;
    assert_eq!(prepared.isolated_oof_patch_count(), expected_hits);
    assert_prepared_parity(&tree, viewport, &mut prepared, "final unmount");
    assert!(!prepared.layout().rects.contains_key(&mirror1));
    assert_eq!(prepared.layout().text_engine.len(), baseline_active_items);

    // Run 30 consecutive mount/replace/unmount cycles and verify O(1) slot capacity.
    for cycle in 0..30 {
        let m = create_mirror(&tree, mirror_style);
        tree.append_child(body, m);
        let t0 = new_text(&tree, &format!("cycle {cycle} initial long string for wrapping"));
        tree.append_child(m, t0);
        prepared = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut resources,
            &[],
            &mut cache,
            prepared,
            &[
                RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                    node: m,
                    old_parent: None,
                    new_parent: body,
                }),
                RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                    node: t0,
                    old_parent: None,
                    new_parent: m,
                }),
            ],
        )
        .unwrap();
        expected_hits += 1;
        assert_eq!(prepared.isolated_oof_patch_count(), expected_hits);

        tree.remove_child(m);
        prepared = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut resources,
            &[],
            &mut cache,
            prepared,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: m,
                old_parent: body,
                had_next_element_sibling: false,
            })],
        )
        .unwrap();
        expected_hits += 1;
        assert_eq!(prepared.isolated_oof_patch_count(), expected_hits);
    }
    assert_eq!(prepared.layout().text_engine.len(), baseline_active_items);
    assert!(
        prepared.layout().text_engine.slot_capacity() <= baseline_slot_capacity + 2,
        "text_engine slots leaked across 30 cycles: baseline={baseline_slot_capacity}, final={}",
        prepared.layout().text_engine.slot_capacity()
    );

    // O(1) allocation check across small vs large sibling document (no full-tree rebuild).
    let measure_patch_bytes = |rows: usize| -> usize {
        let doc = parse_html(&make_rows_html(rows, ""));
        let doc_body = doc.query_selector("body").unwrap().unwrap();
        let mut res = RenderResourceCache::default();
        let mut sc = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &doc,
            viewport,
            None,
            &mut res,
            &[],
            &mut sc,
        )
        .unwrap();
        let m = create_mirror(&doc, mirror_style);
        doc.append_child(doc_body, m);
        let mut t = new_text(&doc, "warmup text");
        doc.append_child(m, t);
        pr = prepare_dom_with_retained_styles(
            &doc,
            viewport,
            None,
            &mut res,
            &[],
            &mut sc,
            pr,
            &[
                RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                    node: m,
                    old_parent: None,
                    new_parent: doc_body,
                }),
                RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                    node: t,
                    old_parent: None,
                    new_parent: m,
                }),
            ],
        )
        .unwrap();
        let (pr, bytes) = allocations::measure(|| {
            for step in 0..8 {
                doc.remove_child(t);
                let next = new_text(&doc, &format!("iteration {step} long text to wrap lines"));
                doc.append_child(m, next);
                pr = prepare_dom_with_retained_styles(
                    &doc,
                    viewport,
                    None,
                    &mut res,
                    &[],
                    &mut sc,
                    pr,
                    &[
                        RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                            node: t,
                            old_parent: m,
                            had_next_element_sibling: false,
                        }),
                        RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                            node: next,
                            old_parent: None,
                            new_parent: m,
                        }),
                    ],
                )
                .unwrap();
                t = next;
            }
            pr
        });
        assert_eq!(pr.isolated_oof_patch_count(), 9);
        bytes
    };
    let small_bytes = measure_patch_bytes(8);
    let large_bytes = measure_patch_bytes(160);
    assert!(
        large_bytes < small_bytes + 512 * 1024,
        "isolated OOF patch scaled with unrelated document size: small={small_bytes}, large={large_bytes}"
    );
}

#[test]
fn visible_fixed_and_absolute_subtrees_with_inline_spans_scroll_containers_and_html_border_hit_fast_path(
) {
    let viewport = (800.0, 600.0);
    let html = "<!doctype html><html><head><style>\
        html { margin: 12px; border: 6px solid #444; }\
        body { margin: 0; font-family: sans-serif; }\
        #scroller { width: 300px; height: 120px; overflow: auto; border: 2px solid #ccc; }\
        #card { position: relative; width: 320px; height: 220px; border: 4px solid #333; padding: 10px; margin: 16px; }\
        #transformed { transform: translate(20px, 30px); width: 280px; height: 160px; background: #f8f8f8; }\
        #colflex { display: flex; flex-direction: column; width: 240px; position: relative; }\
        .hl { background: #ffeb3b; padding: 0 2px; }\
        .rel-tag { position: relative; top: 2px; color: #165dff; }\
        @container (min-width: 400px) { .dormant { color: red; } }\
        </style></head><body>\
        <div id='scroller'><div style='height:400px'>scroll content</div></div>\
        <div id='card'><p>Card body</p></div>\
        <div id='transformed'><p>Transformed host</p></div>\
        <div id='colflex'><div style='height:40px'>row</div></div>\
        </body></html>";
    let tree = parse_html(html);
    let body = tree.query_selector("body").unwrap().unwrap();
    let card = tree.get_element_by_id("card").unwrap();
    let transformed = tree.get_element_by_id("transformed").unwrap();
    let colflex = tree.get_element_by_id("colflex").unwrap();

    let mut resources = RenderResourceCache::default();
    let mut cache = StylesheetCache::default();
    let mut prepared = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
    )
    .unwrap();

    // 1. Visible fixed overlay with overflow:hidden and inline <span> descendants
    //    under html { margin: 12px; border: 6px solid } (verifies ICB origin).
    let overlay = create_mirror(
        &tree,
        "position: fixed; left: 24px; top: 20px; width: 160px; height: 48px; \
         overflow: hidden; background: #eef; padding: 4px;",
    );
    let span1 = new_element(&tree, "span");
    set_attr(&tree, span1, "class", "hl");
    let s1_txt = new_text(&tree, "Prefix ");
    tree.append_child(span1, s1_txt);
    let mid_txt = new_text(&tree, "wrapping prose inside overlay ");
    let span2 = new_element(&tree, "span");
    set_attr(&tree, span2, "class", "rel-tag");
    let s2_txt = new_text(&tree, "...");
    tree.append_child(span2, s2_txt);
    tree.append_child(overlay, span1);
    tree.append_child(overlay, mid_txt);
    tree.append_child(overlay, span2);
    tree.append_child(body, overlay);
    prepared = prepare_dom_with_retained_styles(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        prepared,
        &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
            node: overlay,
            old_parent: None,
            new_parent: body,
        })],
    )
    .unwrap();
    assert_eq!(prepared.isolated_oof_patch_count(), 1);
    assert_prepared_parity(&tree, viewport, &mut prepared, "visible fixed with spans");

    // 2. Absolute popover inside bordered+padded position:relative card (with % width & % padding).
    let popover = create_mirror(
        &tree,
        "position: absolute; top: 12px; left: 16px; width: 50%; padding: 5%; \
         background: #fff3cd; border: 1px solid #d39e00;",
    );
    let pop_txt = new_text(&tree, "Absolute inside relative card");
    tree.append_child(popover, pop_txt);
    tree.append_child(card, popover);
    prepared = prepare_dom_with_retained_styles(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        prepared,
        &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
            node: popover,
            old_parent: None,
            new_parent: card,
        })],
    )
    .unwrap();
    assert_eq!(prepared.isolated_oof_patch_count(), 2);
    assert_prepared_parity(&tree, viewport, &mut prepared, "absolute inside relative card");

    // 3. Fixed box captured by a transformed ancestor (not viewport-fixed!).
    let captured = create_mirror(
        &tree,
        "position: fixed; top: 8px; left: 10px; width: 120px; background: #d1ecf1;",
    );
    let cap_txt = new_text(&tree, "Captured fixed");
    tree.append_child(captured, cap_txt);
    tree.append_child(transformed, captured);
    prepared = prepare_dom_with_retained_styles(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        prepared,
        &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
            node: captured,
            old_parent: None,
            new_parent: transformed,
        })],
    )
    .unwrap();
    assert_eq!(prepared.isolated_oof_patch_count(), 3);
    assert_prepared_parity(&tree, viewport, &mut prepared, "fixed under transform");
    assert!(!prepared.viewport_fixed_nodes().contains(&captured));

    // 4. Inline style mutation on existing overlay (width & padding).
    let old_style = get_attr(&tree, overlay, "style");
    let new_style = "position: fixed; left: 30px; top: 24px; width: 200px; height: 60px; \
                     overflow: hidden; background: #dde; padding: 6px;";
    set_attr(&tree, overlay, "style", new_style);
    prepared = prepare_dom_with_retained_styles(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        prepared,
        &[RetainedStyleMutation::Attribute(AttributeStyleMutation {
            node: overlay,
            name: "style".into(),
            old_value: old_style,
            new_value: Some(new_style.into()),
        })],
    )
    .unwrap();
    assert_eq!(prepared.isolated_oof_patch_count(), 4);
    assert_prepared_parity(&tree, viewport, &mut prepared, "overlay inline style update");

    // 5. Auto-height column flex parent with zero-basis absolute child.
    let col_abs = create_mirror(
        &tree,
        "position: absolute; top: 4px; left: 4px; width: 80px; flex: 1 1 0px; background: #cfc;",
    );
    let col_txt = new_text(&tree, "flex child");
    tree.append_child(col_abs, col_txt);
    tree.append_child(colflex, col_abs);
    prepared = prepare_dom_with_retained_styles(
        &tree,
        viewport,
        None,
        &mut resources,
        &[],
        &mut cache,
        prepared,
        &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
            node: col_abs,
            old_parent: None,
            new_parent: colflex,
        })],
    )
    .unwrap();
    assert_eq!(prepared.isolated_oof_patch_count(), 5);
    assert_prepared_parity(&tree, viewport, &mut prepared, "column-flex zero-basis abs child");
}

#[test]
fn bail_out_cases_preserve_exact_oracle_parity() {
    let viewport = (640.0, 480.0);

    // Case 1: :last-child rule on body > div affects previous sibling when mirror mounts/unmounts.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0} body>div:last-child{background:#ff0;height:40px}</style>\
             <body><div id='a'>first</div></body>",
        );
        let body = tree.query_selector("body").unwrap().unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;top:-9999px;left:0;width:100px");
        tree.append_child(body, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout :last-child mount");
        tree.remove_child(m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: m,
                old_parent: body,
                had_next_element_sibling: false,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout :last-child unmount");
    }

    // Case 2: :has() rule on body matching mounted mirror class.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0} body:has(.mirror) #app{background:#f00;padding:12px}</style>\
             <body><div id='app'>content</div></body>",
        );
        let body = tree.query_selector("body").unwrap().unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;top:-9999px;left:0;width:100px");
        set_attr(&tree, m, "class", "mirror");
        tree.append_child(body, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout :has()");
    }

    // Case 3: position:absolute overflowing document height (grows then shrinks content_size).
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style><body><div style='height:100px'>base</div></body>",
        );
        let body = tree.query_selector("body").unwrap().unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let tall = create_mirror(
            &tree,
            "position:absolute;top:1200px;left:0;width:100px;height:100px",
        );
        tree.append_child(body, tall);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: tall,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout overflow grow");
        assert!(pr.content_size().1 >= 1300.0);

        tree.remove_child(tall);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: tall,
                old_parent: body,
                had_next_element_sibling: false,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout overflow shrink");
        assert_eq!(pr.content_size().1, 480.0);
    }

    // Case 4: static-position dependent fixed element (top:auto) & static<->fixed transitions.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style>\
             <body><div style='height:80px'>top</div><div id='x' style='height:20px'>box</div></body>",
        );
        let body = tree.query_selector("body").unwrap().unwrap();
        let x = tree.get_element_by_id("x").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let auto_top = create_mirror(&tree, "position:fixed;left:10px;width:100px;height:20px");
        tree.append_child(body, auto_top);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: auto_top,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 1);
        assert_prepared_parity(&tree, viewport, &mut pr, "auto-top static position in block parent");

        let old = get_attr(&tree, x, "style");
        let fixed_s = "position:fixed;top:10px;left:10px;width:50px;height:20px";
        set_attr(&tree, x, "style", fixed_s);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Attribute(AttributeStyleMutation {
                node: x,
                name: "style".into(),
                old_value: old,
                new_value: Some(fixed_s.into()),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout static->fixed");

        let static_s = "height:30px";
        set_attr(&tree, x, "style", static_s);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Attribute(AttributeStyleMutation {
                node: x,
                name: "style".into(),
                old_value: Some(fixed_s.into()),
                new_value: Some(static_s.into()),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout fixed->static");
    }

    // Case 5: Absolute ::before pseudo (mount & unmount), emoji, non-trailing scroller.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0} \
             .abs-before::before{content:'';position:absolute;top:0;left:0;width:12px;height:12px;background:#f00} \
             #later-scroll{width:100px;height:50px;overflow:auto}</style>\
             <body><div id='first'>first</div><div id='later-scroll'><div style='height:200px'>s</div></div></body>",
        );
        let body = tree.query_selector("body").unwrap().unwrap();
        let later = tree.get_element_by_id("later-scroll").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();

        let non_trailing = create_mirror(
            &tree,
            "position:fixed;top:5px;left:5px;width:60px;height:30px;overflow:hidden",
        );
        tree.insert_before(later, non_trailing);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: non_trailing,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout non-trailing scroll container");

        // Removing a non-trailing scroll container must also bail out (no tombstone leak).
        tree.remove_child(non_trailing);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: non_trailing,
                old_parent: body,
                had_next_element_sibling: true,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout non-trailing scroll removal");

        // position:absolute ::before pseudo-element mount and unmount.
        let with_abs_before = create_mirror(&tree, "position:fixed;top:50px;left:10px;width:120px;height:24px");
        set_attr(&tree, with_abs_before, "class", "abs-before");
        tree.append_child(body, with_abs_before);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: with_abs_before,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout absolute ::before mount");

        tree.remove_child(with_abs_before);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: with_abs_before,
                old_parent: body,
                had_next_element_sibling: false,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout absolute ::before unmount");

        // Emoji text on a previously non-emoji document.
        let emoji_box = create_mirror(&tree, "position:fixed;top:100px;left:10px;width:120px");
        let emoji_txt = new_text(&tree, "Status: \u{1F680}");
        tree.append_child(emoji_box, emoji_txt);
        tree.append_child(body, emoji_box);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: emoji_box,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout emoji font load");
    }

    // Case 6: Animated ancestor (paused/forwards CSS animation inheriting color/font-size).
    {
        let tree = parse_html(
            "<!doctype html><style>\
             @keyframes tint { from { color: rgb(255, 0, 0); font-size: 24px; } to { color: rgb(0, 0, 255); font-size: 24px; } }\
             body { margin: 0; }\
             #anim { animation: tint 1s linear forwards; animation-play-state: paused; }\
             </style><body><div id='anim'><p>host</p></div></body>",
        );
        let anim = tree.get_element_by_id("anim").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;top:10px;left:10px;width:120px");
        let txt = new_text(&tree, "Inherited animated text");
        tree.append_child(m, txt);
        tree.append_child(anim, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: anim,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout animated ancestor");
    }

    // Case 7: Pure-text IFC parent fold/unfold (no <p> wrapper).
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0} #ifc{position:relative;width:300px}</style>\
             <body><div id='ifc'>Hello <span>world</span></div></body>",
        );
        let ifc = tree.get_element_by_id("ifc").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:absolute;top:0;left:0;width:40px;height:20px");
        tree.append_child(ifc, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: ifc,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout pure-text IFC unfold");

        tree.remove_child(m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: m,
                old_parent: ifc,
                had_next_element_sibling: false,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout pure-text IFC refold");
    }

    // Case 8: Flex parent with centered item + OOF child carrying margin:auto.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0} #flex{display:flex;justify-content:center;width:400px}</style>\
             <body><div id='flex'><div style='width:80px;height:20px;background:#0a0'>item</div></div></body>",
        );
        let flex = tree.get_element_by_id("flex").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let modal = create_mirror(
            &tree,
            "position:fixed;top:0;left:0;right:0;width:100px;height:30px;margin:auto;background:#ccc",
        );
        tree.append_child(flex, modal);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: modal,
                old_parent: None,
                new_parent: flex,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout flex parent margin:auto OOF");
    }

    // Case 9: Grid CB, <tr> CB, inline <span> CB.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0} \
             #grid{display:grid;position:relative;grid-template-columns:100px 100px;height:80px} \
             tr.rel{position:relative} \
             span.rel{position:relative;display:inline}</style>\
             <body><div id='grid'><div>a</div></div>\
             <table><tr id='row' class='rel'><td>cell</td></tr></table>\
             <div><span id='inl' class='rel'>inline</span></div></body>",
        );
        let grid = tree.get_element_by_id("grid").unwrap();
        let row = tree.get_element_by_id("row").unwrap();
        let inl = tree.get_element_by_id("inl").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();

        let g_abs = create_mirror(
            &tree,
            "position:absolute;grid-column:2;top:4px;left:4px;width:40px;height:20px;background:#f90",
        );
        tree.append_child(grid, g_abs);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: g_abs,
                old_parent: None,
                new_parent: grid,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout grid CB");

        let r_abs = create_mirror(&tree, "position:absolute;top:2px;left:2px;width:30px;height:10px");
        tree.append_child(row, r_abs);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: r_abs,
                old_parent: None,
                new_parent: row,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout table-row CB");

        let i_abs = create_mirror(&tree, "position:absolute;top:2px;left:2px;width:30px;height:10px");
        tree.append_child(inl, i_abs);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: i_abs,
                old_parent: None,
                new_parent: inl,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout inline span CB");
    }

    // Case 10: Multiple OOF scroll containers mounted in the same batch (deterministic order).
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style><body><div>base</div></body>",
        );
        let body = tree.query_selector("body").unwrap().unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m1 = create_mirror(&tree, "position:fixed;top:0;left:0;width:50px;height:30px;overflow:hidden");
        let m2 = create_mirror(&tree, "position:fixed;top:40px;left:0;width:50px;height:30px;overflow:hidden");
        tree.append_child(body, m1);
        tree.append_child(body, m2);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[
                RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                    node: m1,
                    old_parent: None,
                    new_parent: body,
                }),
                RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                    node: m2,
                    old_parent: None,
                    new_parent: body,
                }),
            ],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout multi-scroll-container batch");
    }

    // Case 11a: Closed <details> ancestor.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style>\
             <body><details id='det'><summary>closed</summary></details></body>",
        );
        let det = tree.get_element_by_id("det").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let hidden_oof = create_mirror(
            &tree,
            "position:fixed;top:10px;left:10px;width:80px;height:40px;background:#f00",
        );
        tree.append_child(det, hidden_oof);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: hidden_oof,
                old_parent: None,
                new_parent: det,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout closed details ancestor");
    }

    // Case 11b: <progress> / <meter> replaced elements inside OOF subtree.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style><body><div>base</div></body>",
        );
        let body = tree.query_selector("body").unwrap().unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let prog_box = create_mirror(&tree, "position:fixed;top:60px;left:10px;width:100px");
        let prog = new_element(&tree, "progress");
        tree.append_child(prog_box, prog);
        tree.append_child(body, prog_box);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: prog_box,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout progress replaced element");
    }

    // Case 12: Fixed element inside a position:sticky ancestor.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0} #s{position:sticky;top:0;height:60px}</style>\
             <body><div id='s'>sticky</div><div style='height:900px'>tall</div></body>",
        );
        let sticky = tree.get_element_by_id("s").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;top:4px;left:4px;width:40px;height:20px");
        tree.append_child(sticky, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: sticky,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout sticky ancestor");
    }

    // Case 13: Inline <span> wrapper inside pure-text IFC & display:contents inside flex.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0} \
             #card{position:relative;width:300px} \
             #flex{display:flex;justify-content:center;width:400px} \
             #contents{display:contents}</style>\
             <body><div id='card'><span id='wrap'>Hello world</span></div>\
             <div id='flex'><div id='contents'></div><div style='width:80px;height:20px;background:#0a0'>item</div></div></body>",
        );
        let wrap = tree.get_element_by_id("wrap").unwrap();
        let contents = tree.get_element_by_id("contents").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();

        let inline_oof = create_mirror(&tree, "position:absolute;top:0;left:0;width:40px;height:20px");
        tree.append_child(wrap, inline_oof);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: inline_oof,
                old_parent: None,
                new_parent: wrap,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout inline parent inside IFC");

        tree.remove_child(inline_oof);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: inline_oof,
                old_parent: wrap,
                had_next_element_sibling: false,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout inline parent refold IFC");

        let flex_contents_oof = create_mirror(
            &tree,
            "position:fixed;top:0;left:0;right:0;width:80px;height:20px;margin:auto;background:#ccc",
        );
        tree.append_child(contents, flex_contents_oof);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: flex_contents_oof,
                old_parent: None,
                new_parent: contents,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(
            &tree,
            viewport,
            &mut pr,
            "bailout display:contents wrapper inside flex",
        );
    }

    // Case 14: Multi-column parent (column-count: 2 with break-inside: avoid children).
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0} \
             #mc{column-count:2;width:300px} \
             .item{break-inside:avoid;height:40px;background:#def}</style>\
             <body><div id='mc'><div class='item'>A</div><div class='item'>B</div></div></body>",
        );
        let mc = tree.get_element_by_id("mc").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;top:10px;left:10px;width:40px;height:20px");
        tree.append_child(mc, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: mc,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout multicol parent");
    }

    // Case 15: OOF root carrying float: left under a block parent.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style><body><div id='blk'><p>prose</p></div></body>",
        );
        let blk = tree.get_element_by_id("blk").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let floated_oof = create_mirror(
            &tree,
            "position:fixed;float:left;top:10px;left:10px;width:60px;height:20px;background:#fca",
        );
        tree.append_child(blk, floated_oof);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: floated_oof,
                old_parent: None,
                new_parent: blk,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout float on OOF root");
    }
}

#[test]
fn isolated_oof_static_position_auto_insets_match_oracle() {
    let viewport = (800.0, 600.0);

    // 1. Real-world Arco Typography.Ellipsis pattern:
    //    `position: fixed; z-index: -999; opacity: 0; padding: 0; margin: 0; width: 228px;`
    //    with NO explicit top/left/right/bottom appended to <body> after a full-height #root.
    {
        let tree = parse_html(
            "<!doctype html><style>\
             html, body { height: 100%; margin: 0; padding: 0; }\
             #root { height: 100%; }\
             .header { height: 48px; background: #eee; }\
             .content { height: 220px; }\
             </style>\
             <body>\
               <div id='root'><div class='header'>Header</div><div class='content'>Main</div></div>\
             </body>",
        );
        let body = tree.query_selector("body").unwrap().unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();

        let mirror = create_mirror(
            &tree,
            "width: 228px; z-index: -999; position: fixed; opacity: 0; padding: 0; margin: 0;",
        );
        let span = new_element(&tree, "span");
        let text = new_text(&tree, "pipo_oec_pay_order_detail_long_identifier_for_ellipsis_probe");
        tree.append_child(span, text);
        tree.append_child(mirror, span);
        tree.append_child(body, mirror);

        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: mirror,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 1);
        assert_prepared_parity(&tree, viewport, &mut pr, "auto-inset fixed mirror append");

        for (step, slice) in [
            "pipo_oec_pay_order_detail_long_identifier",
            "pipo_oec_pay_order_detail",
            "pipo_oec_pay_order_detail_long_id",
            "pipo_oec_pay_order_detail_lo",
        ]
        .iter()
        .enumerate()
        {
            tree.with_node_mut(text, |n| {
                if let NodeData::Text { contents } = &mut n.data {
                    *contents = (*slice).to_string();
                }
            });
            pr = prepare_dom_with_retained_styles(
                &tree,
                viewport,
                None,
                &mut res,
                &[],
                &mut cache,
                pr,
                &[RetainedStyleMutation::Tree(TreeStyleMutation::Text {
                    node: text,
                    parent: Some(span),
                })],
            )
            .unwrap();
            assert_eq!(pr.isolated_oof_patch_count(), 2 + step as u64);
            assert_prepared_parity(&tree, viewport, &mut pr, &format!("auto-inset text step {step}"));
        }

        tree.remove_child(mirror);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: mirror,
                old_parent: body,
                had_next_element_sibling: false,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 6);
        assert_prepared_parity(&tree, viewport, &mut pr, "auto-inset fixed mirror remove");
    }

    // 2. position: absolute with inset: auto + non-zero margin inside a positioned block
    //    parent with padding, border, and preceding collapsible bottom margins.
    {
        let tree = parse_html(
            "<!doctype html><style>\
             body { margin: 0; }\
             #cb { position: relative; padding: 14px 10px 12px 22px; border: 3px solid #999; width: 400px; }\
             #prev { margin-bottom: 16px; }\
             #prev p { margin: 0 0 24px 0; height: 30px; }\
             </style>\
             <body><div id='cb'><div id='prev'><p>line</p></div></div></body>",
        );
        let cb = tree.get_element_by_id("cb").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();

        let abs = create_mirror(
            &tree,
            "position: absolute; width: 140px; margin: 12px 0 0 18px; background: #eef;",
        );
        let text = new_text(&tree, "hello world");
        tree.append_child(abs, text);
        tree.append_child(cb, abs);

        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: abs,
                old_parent: None,
                new_parent: cb,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 1);
        assert_prepared_parity(
            &tree,
            viewport,
            &mut pr,
            "auto-inset absolute with collapsible prev margin + own margin append",
        );

        tree.with_node_mut(text, |n| {
            if let NodeData::Text { contents } = &mut n.data {
                *contents = "longer text wrapping onto multiple lines in abs box".to_string();
            }
        });
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Text {
                node: text,
                parent: Some(abs),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 2);
        assert_prepared_parity(
            &tree,
            viewport,
            &mut pr,
            "auto-inset absolute subsequent text edit (fast path 1)",
        );

        // Switch from explicit top/left back to inset: auto on a single axis, then both axes.
        let explicit_style =
            "position: absolute; top: 5px; left: 9px; width: 140px; margin: 12px 0 0 18px; background: #eef;";
        let old = get_attr(&tree, abs, "style");
        set_attr(&tree, abs, "style", explicit_style);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Attribute(AttributeStyleMutation {
                node: abs,
                name: "style".into(),
                old_value: old,
                new_value: Some(explicit_style.into()),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 3);
        assert_prepared_parity(&tree, viewport, &mut pr, "explicit inset switch");

        let one_axis_style =
            "position: absolute; top: 5px; width: 140px; margin: 12px 0 0 18px; background: #eef;";
        set_attr(&tree, abs, "style", one_axis_style);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Attribute(AttributeStyleMutation {
                node: abs,
                name: "style".into(),
                old_value: Some(explicit_style.into()),
                new_value: Some(one_axis_style.into()),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 4);
        assert_prepared_parity(&tree, viewport, &mut pr, "one-axis auto left switch");
    }

    // 3. Negative bottom margin on preceding sibling + inserting before the first sibling (prev_inflow == None).
    {
        let tree = parse_html(
            "<!doctype html><style>\
             body { margin: 0; }\
             #wrap { padding: 11px 0 0 13px; border: 2px solid #888; width: 400px; }\
             #neg { height: 40px; margin-bottom: -10px; }\
             #tail { height: 30px; }\
             </style>\
             <body><div id='wrap'><div id='neg'>neg</div><div id='tail'>tail</div></div></body>",
        );
        let wrap = tree.get_element_by_id("wrap").unwrap();
        let neg = tree.get_element_by_id("neg").unwrap();
        let tail = tree.get_element_by_id("tail").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();

        // Insert before first child (prev_inflow == None).
        let first = create_mirror(&tree, "position: fixed; width: 60px; height: 18px;");
        tree.insert_before(neg, first);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: first,
                old_parent: None,
                new_parent: wrap,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 1);
        assert_prepared_parity(&tree, viewport, &mut pr, "auto-inset inserted before first child");

        // Insert between #neg (margin-bottom: -10px) and #tail.
        let after_neg = create_mirror(&tree, "position: fixed; width: 60px; height: 18px;");
        tree.insert_before(tail, after_neg);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: after_neg,
                old_parent: None,
                new_parent: wrap,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 2);
        assert_prepared_parity(&tree, viewport, &mut pr, "auto-inset after negative bottom margin");
    }

    // 4. Exact production Arco Table + `.arco-typography` (inside `overflow: auto` scroll container
    //    and `<td>`) with `white-space: nowrap` (no explicit width) -> `width: 228px` style switch,
    //    inline `<svg>` copy icon inside `<span>`, binary-search `set_text_content`, and unmount.
    {
        let tree = parse_html(
            "<!doctype html><style>\
             html, body { height: 100%; margin: 0; padding: 0; font-size: 14px; }\
             .table-scroll { width: 420px; max-height: 240px; overflow: auto; border: 1px solid #ddd; }\
             table { width: 700px; border-collapse: collapse; }\
             td { padding: 8px 12px; border-bottom: 1px solid #eee; vertical-align: top; }\
             .sticky-act { position: sticky; right: 0; width: 120px; background: #fff; }\
             .arco-typography { margin: 0; overflow: hidden; }\
             .arco-typography-operation-copy { display: inline-flex; align-items: center; margin-left: 4px; }\
             </style>\
             <body>\
               <div class='table-scroll'>\
                 <table><tbody><tr>\
                   <td><div id='typo' class='arco-typography'>pipo_oec_pay_order_detail_long_identifier<span class='arco-typography-operation-copy'><svg viewBox='0 0 48 48' width='1em' height='1em'><path d='M8 8h32v32H8z'/></svg></span></div></td>\
                   <td class='sticky-act'>Action</td>\
                 </tr></tbody></table>\
               </div>\
             </body>",
        );
        let typo = tree.get_element_by_id("typo").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();

        // Phase 1: Mount single-line `white-space: nowrap` mirror (no width, overflows `.table-scroll`!)
        let mirror = create_mirror(
            &tree,
            "white-space: nowrap; z-index: -999; position: fixed; opacity: 0; padding: 0; margin: 0;",
        );
        let span = new_element(&tree, "span");
        let text = new_text(
            &tree,
            "pipo_oec_pay_order_detail_very_long_risk_rule_name_identifier_that_overflows_scroll_container_widely",
        );
        let copy_span = new_element(&tree, "span");
        set_attr(&tree, copy_span, "class", "arco-typography-operation-copy");
        let svg_frag = parse_fragment("<svg viewBox='0 0 48 48' width='1em' height='1em'><path d='M8 8h32v32H8z'/></svg>");
        let svg_src = svg_frag
            .descendants(svg_frag.document())
            .into_iter()
            .find(|id| svg_frag.borrow_node(*id).is_some_and(|n| n.as_element().is_some_and(|e| e.local.as_ref() == "svg")))
            .unwrap();
        let svg = tree.new_node(svg_frag.get_node(svg_src).unwrap().data.clone());
        let path = new_element(&tree, "path");
        set_attr(&tree, path, "d", "M8 8h32v32H8z");
        tree.append_child(svg, path);
        tree.append_child(copy_span, svg);
        tree.append_child(span, text);
        tree.append_child(span, copy_span);
        tree.append_child(mirror, span);
        tree.append_child(typo, mirror);

        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: mirror,
                old_parent: None,
                new_parent: typo,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 1);
        assert_prepared_parity(
            &tree,
            viewport,
            &mut pr,
            "real arco nowrap mirror with svg inside overflow:auto table",
        );

        // Phase 2: Switch inline style from `white-space: nowrap` to `width: 228px`.
        let old_style = get_attr(&tree, mirror, "style");
        let wrapped_style =
            "width: 228px; z-index: -999; position: fixed; opacity: 0; padding: 0; margin: 0;";
        set_attr(&tree, mirror, "style", wrapped_style);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Attribute(AttributeStyleMutation {
                node: mirror,
                name: "style".into(),
                old_value: old_style,
                new_value: Some(wrapped_style.into()),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 2);
        assert_prepared_parity(
            &tree,
            viewport,
            &mut pr,
            "real arco mirror switch nowrap -> width:228px",
        );

        // Phase 3: Binary-search `set_text_content` mutations on text node inside mirror.
        for (step, slice) in [
            "pipo_oec_pay_order_detail_very_long_risk...",
            "pipo_oec_pay_order_detail...",
            "pipo_oec_pay_order_detail_very_lo...",
        ]
        .iter()
        .enumerate()
        {
            tree.with_node_mut(text, |n| {
                if let NodeData::Text { contents } = &mut n.data {
                    *contents = (*slice).to_string();
                }
            });
            pr = prepare_dom_with_retained_styles(
                &tree,
                viewport,
                None,
                &mut res,
                &[],
                &mut cache,
                pr,
                &[RetainedStyleMutation::Tree(TreeStyleMutation::Text {
                    node: text,
                    parent: Some(span),
                })],
            )
            .unwrap();
            assert_eq!(pr.isolated_oof_patch_count(), 3 + step as u64);
            assert_prepared_parity(
                &tree,
                viewport,
                &mut pr,
                &format!("real arco mirror text step {step}"),
            );
        }

        // Phase 4: Remove mirror and verify scroll container metrics & slot count restore exactly.
        tree.remove_child(mirror);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: mirror,
                old_parent: typo,
                had_next_element_sibling: false,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 6);
        assert_prepared_parity(
            &tree,
            viewport,
            &mut pr,
            "real arco mirror unmount from overflow:auto table",
        );
    }
}

#[test]
fn isolated_oof_static_position_unsafe_contexts_bail_out_cleanly() {
    let viewport = (800.0, 600.0);

    // 1. Centered flex parent: static position depends on OOF box's own dimensions.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}#fx{display:flex;align-items:center;justify-content:center;width:300px;height:120px}</style>\
             <body><div id='fx'><div>child</div></div></body>",
        );
        let fx = tree.get_element_by_id("fx").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;width:80px;height:20px;background:#ccc");
        tree.append_child(fx, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: fx,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout auto-inset in flex parent");
    }

    // 2. RTL block parent.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}#rtl{direction:rtl;width:300px}</style>\
             <body><div id='rtl'><div style='height:30px'>a</div></div></body>",
        );
        let rtl = tree.get_element_by_id("rtl").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;width:80px;height:20px;background:#ccc");
        tree.append_child(rtl, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: rtl,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout auto-inset in RTL parent");
    }

    // 3. Preceding sibling with position: relative; top: 15px (shifted visual y != committed y).
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}#rel{position:relative;top:15px;height:40px}</style>\
             <body><div id='rel'>shifted</div></body>",
        );
        let body = tree.query_selector("body").unwrap().unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;width:80px;height:20px;background:#ccc");
        tree.append_child(body, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout auto-inset after relative-shifted sibling");
    }

    // 4. Block parent with inline/text siblings (IFC).
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style><body><div id='ifc'>hello <span>world</span></div></body>",
        );
        let ifc = tree.get_element_by_id("ifc").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;width:80px;height:20px;background:#ccc");
        tree.append_child(ifc, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: ifc,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout auto-inset append into IFC parent");
    }

    // 5. Preceding sibling with definite percentage height + non-zero trailing child bottom margin.
    {
        let tree = parse_html(
            "<!doctype html><style>\
             html, body { height: 100%; margin: 0; }\
             #pct { height: 100%; }\
             #pct p { margin: 0 0 24px 0; height: 30px; }\
             </style>\
             <body><div id='pct'><p>line</p></div></body>",
        );
        let body = tree.query_selector("body").unwrap().unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;width:80px;height:20px;background:#ccc");
        tree.append_child(body, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(
            &tree,
            viewport,
            &mut pr,
            "bailout auto-inset after ambiguous percentage-height trailing margin",
        );
    }

    // 6. Inline-static-position OOF (`<span style="position:fixed">`) in mixed block:
    //    both switching display inline->block AND switching to explicit insets must bail out.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='p'>hello <span id='m' style='position:fixed;width:50px;height:20px'>x</span><div>b</div></div></body>",
        );
        let m = tree.get_element_by_id("m").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();

        let old = get_attr(&tree, m, "style");
        let block_s = "display:block;position:fixed;width:50px;height:20px";
        set_attr(&tree, m, "style", block_s);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Attribute(AttributeStyleMutation {
                node: m,
                name: "style".into(),
                old_value: old,
                new_value: Some(block_s.into()),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout static_position_inline -> block");
    }

    // 7. Parent with percentage padding (Taffy resolves padding against container outer width).
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}#p{width:200px;box-sizing:border-box;padding:10%}</style>\
             <body><div id='p'></div></body>",
        );
        let p = tree.get_element_by_id("p").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;width:50px;height:20px");
        tree.append_child(p, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: p,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout auto-inset in percent-padding parent");
    }

    // 8. Preceding sibling edge cases for collapsible bottom margin:
    //    text-align:center, aspect-ratio, boxless inline wrapper, <button display:block>, contain:size.
    for (label, html) in [
        (
            "bailout prev text-align:center",
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='prev' style='text-align:center'><div style='height:40px;margin-bottom:30px'>hi</div></div></body>",
        ),
        (
            "bailout prev aspect-ratio",
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='prev' style='aspect-ratio:2/1'><div style='height:40px;margin-bottom:30px'>hi</div></div></body>",
        ),
        (
            "bailout prev boxless inline wrapper",
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='prev'><a><div style='height:40px;margin-bottom:30px'>hi</div></a></div></body>",
        ),
        (
            "bailout prev block button with children",
            "<!doctype html><style>body{margin:0}</style>\
             <body><button style='display:block;padding:0;border:0;margin:0'><div style='height:30px;margin-bottom:25px'>x</div></button></body>",
        ),
        (
            "bailout prev contain:size",
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='prev' style='contain:size;min-height:40px'><div style='height:20px;margin-bottom:30px'>x</div></div></body>",
        ),
    ] {
        let tree = parse_html(html);
        let body = tree.query_selector("body").unwrap().unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;width:60px;height:20px");
        tree.append_child(body, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0, "{label}");
        assert_prepared_parity(&tree, viewport, &mut pr, label);
    }

    // 9. Disallowed SVG resource/embedded tags (`<use>`, `<image>`, `<foreignObject>`) inside OOF mirror.
    for (label, svg_markup) in [
        (
            "bailout svg use",
            "<svg viewBox='0 0 24 24' width='16' height='16'><use href='#icon'></use></svg>",
        ),
        (
            "bailout svg image",
            "<svg viewBox='0 0 24 24' width='16' height='16'><image href='x.png' width='16' height='16'></image></svg>",
        ),
        (
            "bailout svg foreignObject",
            "<svg viewBox='0 0 24 24' width='16' height='16'><foreignObject width='16' height='16'><div>hi</div></foreignObject></svg>",
        ),
        (
            "bailout svg text",
            "<svg viewBox='0 0 40 20' width='40' height='20'><text x='0' y='14'>hi</text></svg>",
        ),
    ] {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='host'><div>content</div></div></body>",
        );
        let host = tree.get_element_by_id("host").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;top:10px;left:10px;width:80px;height:40px");
        let frag = parse_fragment(svg_markup);
        fn clone_subtree(src: &DomTree, src_id: NodeId, dst: &DomTree) -> NodeId {
            let new_id = dst.new_node(src.get_node(src_id).unwrap().data.clone());
            for child in src.children(src_id) {
                let cloned = clone_subtree(src, child, dst);
                dst.append_child(new_id, cloned);
            }
            new_id
        }
        let svg_src = frag
            .descendants(frag.document())
            .into_iter()
            .find(|id| {
                frag.borrow_node(*id).is_some_and(|n| {
                    n.as_element()
                        .is_some_and(|el| el.local.as_ref().eq_ignore_ascii_case("svg"))
                })
            })
            .expect("parsed svg");
        let svg = clone_subtree(&frag, svg_src, &tree);
        tree.append_child(m, svg);
        tree.append_child(host, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: host,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0, "{label}");
        assert_prepared_parity(&tree, viewport, &mut pr, label);
    }

    // 10. Mixed-block parent with stretched/constrained height (row-flex, column-flex,
    //     absolute top+bottom, explicit height/min-height, -webkit-line-clamp).
    for (label, html) in [
        (
            "bailout mixed-block in row-flex grandparent",
            "<!doctype html><style>body{margin:0}#gp{display:flex;height:120px}</style>\
             <body><div id='gp'><div id='p'>hello <span style='display:inline-flex'>icon</span></div></div></body>",
        ),
        (
            "bailout mixed-block in column-flex grandparent",
            "<!doctype html><style>body{margin:0}#gp{display:flex;flex-direction:column;height:120px}#p{flex-grow:1}</style>\
             <body><div id='gp'><div id='p'>hello <span style='display:inline-flex'>icon</span></div></div></body>",
        ),
        (
            "bailout mixed-block absolute top+bottom",
            "<!doctype html><style>body{margin:0}#p{position:absolute;top:0;bottom:0;left:0;width:200px}</style>\
             <body><div id='p'>hello <span style='display:inline-flex'>icon</span></div></body>",
        ),
        (
            "bailout mixed-block explicit height",
            "<!doctype html><style>body{margin:0}#p{height:90px;width:200px}</style>\
             <body><div id='p'>hello <span style='display:inline-flex'>icon</span></div></body>",
        ),
        (
            "bailout mixed-block webkit-line-clamp",
            "<!doctype html><style>body{margin:0}#p{width:120px;display:block;-webkit-line-clamp:2}</style>\
             <body><div id='p'>hello world <span style='display:inline-flex'>icon</span></div></body>",
        ),
        (
            "bailout mixed-block in inline-block grandparent",
            "<!doctype html><style>body{margin:0}#gp{display:inline-block;height:200px}</style>\
             <body><span id='gp'>hello<div id='p' style='position:relative;width:100px'><span style='display:inline-block;height:20px'>x</span></div></span></body>",
        ),
        (
            "bailout mixed-block span wrapping oof after block margin",
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='p' style='position:relative;width:200px'><div style='height:20px;margin-bottom:40px'>blk</div><span><div style='position:absolute;top:0;left:0;width:10px;height:10px'></div></span></div></body>",
        ),
        (
            "bailout mixed-block negative margin preceding block",
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='p' style='position:relative;width:200px;padding:10px'><div style='height:20px;margin-bottom:-60px'>blk</div><span style='display:inline-block;height:10px'>x</span></div></body>",
        ),
        (
            "bailout mixed-block protruding float in preceding block",
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='p' style='position:relative;width:200px;overflow:hidden'><div style='height:10px'><div style='float:left;width:50px;height:100px'>f</div></div><span>hi</span></div></body>",
        ),
        (
            "bailout mixed-block br display block",
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='p' style='position:relative;width:200px'><div style='height:20px'>a</div><br style='display:block'></div></body>",
        ),
    ] {
        let tree = parse_html(html);
        let p = tree.get_element_by_id("p").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;width:60px;height:20px;background:#ccc");
        tree.append_child(p, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: p,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0, "{label}");
        assert_prepared_parity(&tree, viewport, &mut pr, label);
    }

    // 11. Non-trailing OOF inserted before inline siblings inside a mixed-block parent.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='p'><span id='first' style='display:inline-flex'>icon</span>trailing text</div></body>",
        );
        let p = tree.get_element_by_id("p").unwrap();
        let first = tree.get_element_by_id("first").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;width:60px;height:20px;background:#ccc");
        tree.insert_before(first, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: p,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout non-trailing OOF in mixed-block");
    }
}

#[test]
fn isolated_oof_svg_replaced_slots_recycle_and_scroll_metrics_match_oracle() {
    let viewport = (900.0, 600.0);
    let tree = parse_html(
        "<!doctype html><style>\
         body { margin: 0; font-family: sans-serif; font-size: 13px; line-height: 20px; }\
         .table-scroll { width: 520px; max-height: 300px; overflow: auto; border: 1px solid #eee; }\
         table { width: 820px; border-collapse: collapse; }\
         td { padding: 8px 12px; border-bottom: 1px solid #f0f0f0; }\
         .arco-typography { margin: 0; word-break: break-word; }\
         .arco-typography-operation-copy { display: inline-flex; align-items: center; margin-left: 4px; }\
         </style><body>\
         <div id='scroller' class='table-scroll'><table><tbody>\
         <tr><td><div id='typo' class='arco-typography'>\
         initial_long_cell_text_for_testing_ellipsis\
         <span class='arco-typography-operation-copy'>\
         <svg viewBox='0 0 48 48' width='1em' height='1em'><path d='M8 8h32v32H8z'/></svg>\
         </span></div></td><td>Other column</td></tr>\
         </tbody></table></div></body>",
    );
    let scroller = tree.get_element_by_id("scroller").unwrap();
    let typo = tree.get_element_by_id("typo").unwrap();
    let mut res = RenderResourceCache::default();
    let mut cache = StylesheetCache::default();
    let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
        &tree, viewport, None, &mut res, &[], &mut cache,
    )
    .unwrap();
    let baseline_active = pr.layout().text_engine.len();
    let baseline_cap = pr.layout().text_engine.slot_capacity();
    let baseline_scroll_state = pr.resolve_scroll_state(&tree, (0.0, 0.0), &HashMap::new());
    let baseline_metrics = pr
        .element_scroll_metrics(scroller, &baseline_scroll_state)
        .unwrap();
    let mut expected_patches = 0u64;
    let mut first_cycle_peak_cap = 0usize;

    for cycle in 0..20 {
        let mirror = create_mirror(
            &tree,
            "white-space: nowrap; z-index: -999; position: fixed; opacity: 0; padding: 0; margin: 0;",
        );
        let span = new_element(&tree, "span");
        let txt = new_text(
            &tree,
            "very_long_nowrap_enterprise_identifier_that_overflows_the_entire_820px_table_scroll_container_by_a_very_wide_margin_abcdefghijklmnopqrstuvwxyz_0123456789_abcdefghijklmnopqrstuvwxyz_0123456789",
        );
        let copy = new_element(&tree, "span");
        set_attr(&tree, copy, "class", "arco-typography-operation-copy");
        let svg = new_element(&tree, "svg");
        set_attr(&tree, svg, "viewBox", "0 0 48 48");
        set_attr(&tree, svg, "width", "1em");
        set_attr(&tree, svg, "height", "1em");
        let path = new_element(&tree, "path");
        set_attr(&tree, path, "d", "M8 8h32v32H8z");
        tree.append_child(svg, path);
        tree.append_child(copy, svg);
        tree.append_child(span, txt);
        tree.append_child(span, copy);
        tree.append_child(mirror, span);
        tree.append_child(typo, mirror);

        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: mirror,
                old_parent: None,
                new_parent: typo,
            })],
        )
        .unwrap();
        expected_patches += 1;
        assert_eq!(pr.isolated_oof_patch_count(), expected_patches);
        if cycle == 0 || cycle == 19 {
            // Confirm scroller content_size and max_offset grew when nowrap mirror overflowed and match oracle.
            let s_state = pr.resolve_scroll_state(&tree, (0.0, 0.0), &HashMap::new());
            let metrics = pr.element_scroll_metrics(scroller, &s_state).unwrap();
            assert!(
                metrics.content_size.0 > baseline_metrics.content_size.0
                    && metrics.max_offset.0 > baseline_metrics.max_offset.0,
                "expected overflowing nowrap mirror to grow scroll metrics: baseline={baseline_metrics:?}, got={metrics:?}",
            );
            assert_prepared_parity(&tree, viewport, &mut pr, &format!("cycle {cycle} mount nowrap"));
        }

        // Switch style to constrained width: 228px.
        let old_style = get_attr(&tree, mirror, "style");
        let wrapped =
            "width: 228px; z-index: -999; position: fixed; opacity: 0; padding: 0; margin: 0;";
        set_attr(&tree, mirror, "style", wrapped);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Attribute(AttributeStyleMutation {
                node: mirror,
                name: "style".into(),
                old_value: old_style,
                new_value: Some(wrapped.into()),
            })],
        )
        .unwrap();
        expected_patches += 1;
        assert_eq!(pr.isolated_oof_patch_count(), expected_patches);

        // Text binary search step.
        tree.with_node_mut(txt, |n| {
            if let NodeData::Text { contents } = &mut n.data {
                *contents = format!("trimmed_slice_cycle_{cycle}...");
            }
        });
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Text {
                node: txt,
                parent: Some(span),
            })],
        )
        .unwrap();
        expected_patches += 1;
        assert_eq!(pr.isolated_oof_patch_count(), expected_patches);

        if cycle == 0 {
            first_cycle_peak_cap = pr.layout().text_engine.slot_capacity();
        }

        // Unmount mirror.
        tree.remove_child(mirror);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: mirror,
                old_parent: typo,
                had_next_element_sibling: false,
            })],
        )
        .unwrap();
        expected_patches += 1;
        assert_eq!(pr.isolated_oof_patch_count(), expected_patches);
        assert_eq!(
            pr.layout().text_engine.len(),
            baseline_active,
            "cycle {cycle}: TextEngine active items leaked after SVG OOF unmount"
        );
        if cycle == 0 || cycle == 19 {
            assert_prepared_parity(&tree, viewport, &mut pr, &format!("cycle {cycle} unmount"));
        }
    }

    assert!(
        pr.layout().text_engine.slot_capacity() <= first_cycle_peak_cap.max(baseline_cap + 8),
        "TextEngine slot capacity grew across 20 SVG OOF mount/unmount cycles: baseline={baseline_cap}, cycle0={first_cycle_peak_cap}, final={}",
        pr.layout().text_engine.slot_capacity()
    );

    // Verify table-cell row-height parity across `has_oof_descendant` flip for:
    // (a) mixed-block `<td>` (`build_mixed_block`) with padding + border, and
    // (b) `<td>` child with positive `margin-bottom` (e.g., Arco `.arco-typography` paragraph).
    for (label, html) in [
        (
            "mixed-block td with padding and border",
            "<!doctype html><style>body{margin:0}td{padding:10px;border:2px solid #000}</style>\
             <body><table><tr><td>hello<div id='p' style='position:relative;height:20px'></div></td></tr></table></body>",
        ),
        (
            "td child with positive margin-bottom",
            "<!doctype html><style>body{margin:0}td{padding:0}</style>\
             <body><table><tr><td><div id='p' style='position:relative;height:20px;margin-bottom:15px'>cell</div></td></tr></table></body>",
        ),
    ] {
        let tree = parse_html(html);
        let p = tree.get_element_by_id("p").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(
            &tree,
            "position: fixed; z-index: -999; opacity: 0; width: 120px; height: 40px;",
        );
        tree.append_child(p, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: p,
            })],
        )
        .unwrap();
        assert_prepared_parity(&tree, viewport, &mut pr, label);
    }
}

#[test]
fn isolated_oof_light_dom_patches_succeed_with_unrelated_shadow_roots_and_bail_out_at_boundaries() {
    let viewport = (900.0, 600.0);

    // 1. Positive: Unrelated open + closed watermark/SDK ShadowRoots on <body>
    //    (with shadow <style> and internal scroll container) do not block Light DOM
    //    Arco Table `.arco-typography` mirror mount/style-switch/text/unmount, nor
    //    a <body>-mounted mirror when the sibling shadow root has no sibling-sensitive :host rule.
    {
        let tree = parse_html(
            "<!doctype html><style>\
             body { margin: 0; font-family: sans-serif; font-size: 13px; line-height: 20px; }\
             .table-scroll { width: 520px; max-height: 300px; overflow: auto; }\
             table { width: 820px; border-collapse: collapse; }\
             td { padding: 8px 12px; border-bottom: 1px solid #f0f0f0; }\
             .arco-typography { margin: 0; word-break: break-word; }\
             .arco-typography-operation-copy { display: inline-flex; margin-left: 4px; }\
             </style><body>\
             <div id='wm-open'></div>\
             <div id='wm-closed'></div>\
             <div class='table-scroll'><table><tbody>\
             <tr><td><div id='typo' class='arco-typography'>\
             long_cell_identifier\
             <span class='arco-typography-operation-copy'>\
             <svg viewBox='0 0 48 48' width='1em' height='1em'><path d='M8 8h32v32H8z'/></svg>\
             </span></div></td><td>Action</td></tr>\
             </tbody></table></div></body>",
        );
        let wm_open = tree.get_element_by_id("wm-open").unwrap();
        let wm_closed = tree.get_element_by_id("wm-closed").unwrap();
        let body = tree.query_selector("body").unwrap().unwrap();
        let typo = tree.get_element_by_id("typo").unwrap();

        let sr_open = tree.attach_shadow_root(wm_open, ShadowRootMode::Open).unwrap();
        let style_el = new_element(&tree, "style");
        let style_txt = new_text(
            &tree,
            ":host { position: fixed; top: 0; left: 0; pointer-events: none; } .wm { width: 120px; height: 40px; overflow: auto; background: rgba(0,0,0,0.05); }",
        );
        tree.append_child(style_el, style_txt);
        tree.append_child(sr_open, style_el);
        let wm_box = new_element(&tree, "div");
        set_attr(&tree, wm_box, "class", "wm");
        let wm_label = new_text(&tree, "watermark");
        tree.append_child(wm_box, wm_label);
        tree.append_child(sr_open, wm_box);

        let sr_closed = tree
            .attach_shadow_root(wm_closed, ShadowRootMode::Closed)
            .unwrap();
        let closed_div = new_element(&tree, "div");
        set_attr(
            &tree,
            closed_div,
            "style",
            "position: fixed; right: 8px; bottom: 8px; width: 24px; height: 24px;",
        );
        tree.append_child(sr_closed, closed_div);

        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();

        // Arco mirror lifecycle under `.arco-typography`.
        let mirror = create_mirror(
            &tree,
            "white-space: nowrap; z-index: -999; position: fixed; opacity: 0; padding: 0; margin: 0;",
        );
        let txt = new_text(&tree, "very_long_enterprise_rule_identifier_overflowing_table");
        tree.append_child(mirror, txt);
        tree.append_child(typo, mirror);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: mirror,
                old_parent: None,
                new_parent: typo,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 1);
        assert_prepared_parity(&tree, viewport, &mut pr, "shadow-present arco mount");

        let old_s = get_attr(&tree, mirror, "style");
        let wrapped_s =
            "width: 228px; z-index: -999; position: fixed; opacity: 0; padding: 0; margin: 0;";
        set_attr(&tree, mirror, "style", wrapped_s);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Attribute(AttributeStyleMutation {
                node: mirror,
                name: "style".into(),
                old_value: old_s,
                new_value: Some(wrapped_s.into()),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 2);

        tree.with_node_mut(txt, |n| {
            if let NodeData::Text { contents } = &mut n.data {
                *contents = "trimmed_identifier...".to_string();
            }
        });
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Text {
                node: txt,
                parent: Some(mirror),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 3);
        assert_prepared_parity(&tree, viewport, &mut pr, "shadow-present arco text edit");

        tree.remove_child(mirror);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: mirror,
                old_parent: typo,
                had_next_element_sibling: false,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 4);
        assert_prepared_parity(&tree, viewport, &mut pr, "shadow-present arco unmount");

        // <body>-mounted OOF mirror next to benign watermark shadow roots also hits.
        let body_mirror = create_mirror(
            &tree,
            "position: fixed; top: 10px; left: 10px; width: 100px; height: 24px; background: #eee;",
        );
        tree.append_child(body, body_mirror);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: body_mirror,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 5);
        assert_prepared_parity(&tree, viewport, &mut pr, "shadow-present body mirror mount");
    }

    // 2. Bail-out: mutation inside a ShadowRoot.
    {
        let tree = parse_html("<!doctype html><style>body{margin:0}</style><body><div id='h'></div></body>");
        let h = tree.get_element_by_id("h").unwrap();
        let sr = tree.attach_shadow_root(h, ShadowRootMode::Open).unwrap();
        let inner = create_mirror(&tree, "position:fixed;top:0;left:0;width:60px;height:20px");
        let txt = new_text(&tree, "v1");
        tree.append_child(inner, txt);
        tree.append_child(sr, inner);
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        tree.with_node_mut(txt, |n| {
            if let NodeData::Text { contents } = &mut n.data {
                *contents = "v2".to_string();
            }
        });
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Text {
                node: txt,
                parent: Some(inner),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout mutation inside shadow root");
    }

    // 3. Bail-out: appending an OOF child directly to a ShadowHost (slotting boundary).
    {
        let tree = parse_html("<!doctype html><style>body{margin:0}</style><body><div id='h'></div></body>");
        let h = tree.get_element_by_id("h").unwrap();
        let sr = tree.attach_shadow_root(h, ShadowRootMode::Open).unwrap();
        let slot = new_element(&tree, "slot");
        tree.append_child(sr, slot);
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;top:0;left:0;width:40px;height:20px");
        tree.append_child(h, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: h,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout append oof to shadow host");
    }

    // 4. Bail-out: sibling ShadowHost with `:host(:last-child)` rule.
    {
        let tree = parse_html("<!doctype html><style>body{margin:0}</style><body><div id='h'></div></body>");
        let body = tree.query_selector("body").unwrap().unwrap();
        let h = tree.get_element_by_id("h").unwrap();
        let sr = tree.attach_shadow_root(h, ShadowRootMode::Open).unwrap();
        let st = new_element(&tree, "style");
        let st_txt = new_text(
            &tree,
            ":host { display: block; width: 40px; height: 20px; background: #0f0; } :host(:last-child) { background: #f00; }",
        );
        tree.append_child(st, st_txt);
        tree.append_child(sr, st);
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;top:40px;left:0;width:40px;height:20px");
        tree.append_child(body, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout sibling shadow host :host(:last-child)");
    }

    // 5. Bail-out: attaching a new ShadowRoot between renders + unrelated Light DOM OOF mutation.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='other'><span>light</span></div>\
             <div id='m' style='position:fixed;top:0;left:0;width:80px;height:20px'>a</div></body>",
        );
        let other = tree.get_element_by_id("other").unwrap();
        let m = tree.get_element_by_id("m").unwrap();
        let m_txt = tree.children(m)[0];
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        // Attach a shadow root to `#other` without queuing a mutation for it,
        // then mutate `#m`'s text. `shadow_root_count` must trigger full layout.
        let _sr = tree.attach_shadow_root(other, ShadowRootMode::Open).unwrap();
        tree.with_node_mut(m_txt, |n| {
            if let NodeData::Text { contents } = &mut n.data {
                *contents = "b".to_string();
            }
        });
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Text {
                node: m_txt,
                parent: Some(m),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout new shadow root attached between renders");
    }

    // 6. Bail-out: existing live_root attribute mutation next to sibling ShadowHost
    //    with `:host(:has(+ .active))` and `:host(:has(+ .active)) .inner`.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='h'></div>\
             <div id='m' style='position:fixed;top:40px;left:0;width:40px;height:20px'></div></body>",
        );
        let h = tree.get_element_by_id("h").unwrap();
        let m = tree.get_element_by_id("m").unwrap();
        let sr = tree.attach_shadow_root(h, ShadowRootMode::Open).unwrap();
        let st = new_element(&tree, "style");
        let st_txt = new_text(
            &tree,
            ":host { display: block; width: 40px; height: 20px; background: #0f0; } \
             :host(:has(+ .active)) { background: #f00; } \
             :host(:has(+ .active)) .inner { background: #00f; }",
        );
        tree.append_child(st, st_txt);
        tree.append_child(sr, st);
        let inner = new_element(&tree, "div");
        set_attr(&tree, inner, "class", "inner");
        set_attr(&tree, inner, "style", "width: 20px; height: 10px;");
        tree.append_child(sr, inner);
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        set_attr(&tree, m, "class", "active");
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Attribute(AttributeStyleMutation {
                node: m,
                name: "class".into(),
                old_value: None,
                new_value: Some("active".into()),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout existing live_root :host(:has(+ .active))");
    }

    // 7. Bail-out: existing live_root child removal changing `:empty` next to `:host(:has(+ :empty))`.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style>\
             <body><div id='h'></div>\
             <div id='m' style='position:fixed;top:40px;left:0;width:40px;height:20px'><span id='c'>x</span></div></body>",
        );
        let h = tree.get_element_by_id("h").unwrap();
        let m = tree.get_element_by_id("m").unwrap();
        let c = tree.get_element_by_id("c").unwrap();
        let sr = tree.attach_shadow_root(h, ShadowRootMode::Open).unwrap();
        let st = new_element(&tree, "style");
        let st_txt = new_text(
            &tree,
            ":host { display: block; width: 40px; height: 20px; background: #0f0; } \
             :host(:has(+ :empty)) { background: #f00; }",
        );
        tree.append_child(st, st_txt);
        tree.append_child(sr, st);
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        tree.remove_child(c);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: c,
                old_parent: m,
                had_next_element_sibling: false,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout existing live_root :host(:has(+ :empty))");
    }

    // 8. Bail-out: sibling ShadowHost with commented or CSS-escaped functional `:host(...)`.
    for (label, shadow_css) in [
        (
            "bailout sibling shadow host commented :/*c*/host(:last-of-type)",
            ":host { display: block; width: 40px; height: 20px; background: #0f0; } :/*c*/host(:last-of-type) { background: #f00; }",
        ),
        (
            "bailout sibling shadow host escaped :h\\6fst(:last-of-type)",
            ":host { display: block; width: 40px; height: 20px; background: #0f0; } :h\\6fst(:last-of-type) { background: #f00; }",
        ),
    ] {
        let tree = parse_html("<!doctype html><style>body{margin:0}</style><body><div id='h'></div></body>");
        let body = tree.query_selector("body").unwrap().unwrap();
        let h = tree.get_element_by_id("h").unwrap();
        let sr = tree.attach_shadow_root(h, ShadowRootMode::Open).unwrap();
        let st = new_element(&tree, "style");
        let st_txt = new_text(&tree, shadow_css);
        tree.append_child(st, st_txt);
        tree.append_child(sr, st);
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;top:40px;left:0;width:40px;height:20px");
        tree.append_child(body, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: body,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0, "{label}");
        assert_prepared_parity(&tree, viewport, &mut pr, label);
    }
}

#[test]
fn isolated_oof_inside_sticky_column_reparent_and_paint_only_animation_geometry_read() {
    let viewport = (900.0, 600.0);

    // 1. Viewport-fixed OOF mirror inside a `position: sticky; left: 0` table
    //    column (both unclipped and `overflow: hidden` `.arco-typography` variants),
    //    plus bail-out for non-viewport-fixed `position: absolute` inside sticky.
    for (label, typo_css) in [
        ("sticky-left td unclipped", "margin: 0; word-break: break-word;"),
        ("sticky-left td overflow-hidden", "margin: 0; overflow: hidden; word-break: break-word;"),
    ] {
        let html = format!(
            "<!doctype html><style>\
             body {{ margin: 0; font-family: sans-serif; font-size: 13px; line-height: 20px; }}\
             .table-scroll {{ width: 420px; max-height: 260px; overflow: auto; }}\
             table {{ width: 820px; border-collapse: collapse; }}\
             td {{ padding: 8px 12px; border-bottom: 1px solid #eee; }}\
             td.sticky-left {{ position: sticky; left: 0; background: #fff; width: 220px; }}\
             .arco-typography {{ {typo_css} }}\
             .arco-typography-operation-copy {{ display: inline-flex; margin-left: 4px; }}\
             </style><body><div class='table-scroll'><table><tbody>\
             <tr><td class='sticky-left'><div id='typo1' class='arco-typography'>\
             rule_identifier_row_1<span class='arco-typography-operation-copy'>\
             <svg viewBox='0 0 48 48' width='1em' height='1em'><path d='M8 8h32v32H8z'/></svg>\
             </span></div></td>\
             <td><div id='typo2' class='arco-typography'>\
             rule_identifier_row_2<span class='arco-typography-operation-copy'>\
             <svg viewBox='0 0 48 48' width='1em' height='1em'><path d='M8 8h32v32H8z'/></svg>\
             </span></div></td></tr>\
             </tbody></table></div></body>"
        );
        let tree = parse_html(&html);
        let typo1 = tree.get_element_by_id("typo1").unwrap();
        let typo2 = tree.get_element_by_id("typo2").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();

        // Mount mirror inside sticky-left column cell.
        let mirror = create_mirror(
            &tree,
            "white-space: nowrap; z-index: -999; position: fixed; opacity: 0; padding: 0; margin: 0;",
        );
        let txt = new_text(&tree, "very_long_sticky_column_identifier_for_ellipsis_measurement");
        tree.append_child(mirror, txt);
        tree.append_child(typo1, mirror);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: mirror,
                old_parent: None,
                new_parent: typo1,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 1, "{label}: mount");
        assert_prepared_parity(&tree, viewport, &mut pr, &format!("{label}: mount"));

        // Edit text inside mirror mounted under sticky-left column.
        tree.with_node_mut(txt, |n| {
            if let NodeData::Text { contents } = &mut n.data {
                *contents = "trimmed_sticky_identifier...".to_string();
            }
        });
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Text {
                node: txt,
                parent: Some(mirror),
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 2, "{label}: text edit");
        assert_prepared_parity(&tree, viewport, &mut pr, &format!("{label}: text edit"));

        // Reparent existing OOF mirror from typo1 (sticky-left) to typo2 (normal) in one batch.
        tree.remove_child(mirror);
        tree.append_child(typo2, mirror);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[
                RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                    node: mirror,
                    old_parent: typo1,
                    had_next_element_sibling: false,
                }),
                RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                    node: mirror,
                    old_parent: None,
                    new_parent: typo2,
                }),
            ],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 3, "{label}: reparent across cells");
        assert_prepared_parity(&tree, viewport, &mut pr, &format!("{label}: reparent across cells"));

        // Unmount mirror cleanly.
        tree.remove_child(mirror);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                node: mirror,
                old_parent: typo2,
                had_next_element_sibling: false,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 4, "{label}: unmount");
        assert_prepared_parity(&tree, viewport, &mut pr, &format!("{label}: unmount"));

        // Non-viewport-fixed `position: absolute` inside sticky-left column must bail out cleanly.
        let abs = create_mirror(&tree, "position: absolute; top: 0; left: 0; width: 40px; height: 20px;");
        tree.append_child(typo1, abs);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: abs,
                old_parent: None,
                new_parent: typo1,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0, "{label}: bailout abs in sticky");
        assert_prepared_parity(&tree, viewport, &mut pr, &format!("{label}: bailout abs in sticky"));
    }

    // 2. Active paint-only CSS animation (opacity) at forward DocumentTime:
    //    `try_patch_isolated_oof_for_geometry_read` patches the OOF mirror in-place
    //    while keeping `animation_sample` behind so a subsequent full prepare resamples opacity.
    {
        let tree = parse_html(
            "<!doctype html><style>\
             @keyframes pulse { from { opacity: 0.2; } to { opacity: 1.0; } }\
             body { margin: 0; }\
             #spinner { width: 20px; height: 20px; background: #165dff; animation: pulse 1s linear infinite; }\
             #host { width: 240px; }\
             </style><body><div id='spinner'></div><div id='host'><div>content</div></div></body>",
        );
        let host = tree.get_element_by_id("host").unwrap();
        let spinner = tree.get_element_by_id("spinner").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut timeline = obscura_render::AnimationTimelineState::default();
        let t0 = obscura_render::AnimationSample::document(0.0);
        let t1 = obscura_render::AnimationSample::document(500.0);
        let mut pr = obscura_render::prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
            &tree, viewport, None, &mut res, &[], &mut cache, t0, &mut timeline,
        )
        .unwrap();

        let mirror = create_mirror(
            &tree,
            "position: fixed; z-index: -999; opacity: 0; width: 120px;",
        );
        let txt = new_text(&tree, "measured line");
        tree.append_child(mirror, txt);
        tree.append_child(host, mirror);
        let patched = pr.try_patch_isolated_oof_for_geometry_read(
            &tree,
            viewport,
            None,
            &[],
            &mut cache,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: mirror,
                old_parent: None,
                new_parent: host,
            })],
            t1,
            &timeline,
        );
        assert!(patched, "paint-only active CSS animation should allow geometry OOF patch");
        assert_eq!(pr.isolated_oof_patch_count(), 1);
        assert_eq!(pr.animation_sample(), t0);

        // Mirror geometry matches a fresh oracle at t1.
        let mut oracle_res = RenderResourceCache::default();
        let mut oracle_cache = StylesheetCache::default();
        let mut oracle_timeline = obscura_render::AnimationTimelineState::default();
        let oracle = obscura_render::prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state(
            &tree, viewport, None, &mut oracle_res, &[], &mut oracle_cache, t1, &mut oracle_timeline,
        )
        .unwrap();
        assert_eq!(pr.layout().rects.get(&mirror), oracle.layout().rects.get(&mirror));

        // Subsequent paint/style consumer at t1 resamples the spinner opacity cleanly.
        let pr_t1 = obscura_render::prepare_dom_with_retained_styles_with_animation_state(
            &tree, viewport, None, &mut res, &[], &mut cache, pr, &[], t1, &mut timeline,
        )
        .unwrap();
        assert_eq!(pr_t1.animation_sample(), t1);
        assert_eq!(
            pr_t1.layout().styles[&spinner].opacity,
            oracle.layout().styles[&spinner].opacity
        );
    }

    // 3. Bail-out: reparenting an OOF root that owns a scroll container past
    //    another scroll container must not reuse stale ScrollIds.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style>\
             <body>\
               <div id='p1'><div id='m' style='position:absolute;top:0;left:0;overflow:auto;width:80px;height:60px'><div style='height:180px'>s</div></div></div>\
               <div id='scroller' style='overflow:auto;width:200px;height:120px'><div id='inner' style='position:relative;height:400px'></div></div>\
             </body>",
        );
        let p1 = tree.get_element_by_id("p1").unwrap();
        let m = tree.get_element_by_id("m").unwrap();
        let inner = tree.get_element_by_id("inner").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        tree.remove_child(m);
        tree.append_child(inner, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[
                RetainedStyleMutation::Tree(TreeStyleMutation::Remove {
                    node: m,
                    old_parent: p1,
                    had_next_element_sibling: false,
                }),
                RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                    node: m,
                    old_parent: None,
                    new_parent: inner,
                }),
            ],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout reparent scrolling OOF root past scroller");
    }

    // 4. Bail-out: `position: fixed` mounted under a `position: sticky` inside
    //    an already-`viewport_fixed` outer `position: fixed; overflow: auto` ancestor.
    {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}</style>\
             <body>\
               <div style='position:fixed;top:0;left:0;overflow:auto;width:200px;height:200px'>\
                 <div style='height:400px'><div id='inner_sticky' style='position:sticky;top:0;height:40px'>s</div></div>\
               </div>\
             </body>",
        );
        let inner_sticky = tree.get_element_by_id("inner_sticky").unwrap();
        let mut res = RenderResourceCache::default();
        let mut cache = StylesheetCache::default();
        let mut pr = prepare_dom_with_dynamic_fonts_and_stylesheet_cache(
            &tree, viewport, None, &mut res, &[], &mut cache,
        )
        .unwrap();
        let m = create_mirror(&tree, "position:fixed;top:0;left:0;width:50px;height:20px;background:#f00");
        tree.append_child(inner_sticky, m);
        pr = prepare_dom_with_retained_styles(
            &tree,
            viewport,
            None,
            &mut res,
            &[],
            &mut cache,
            pr,
            &[RetainedStyleMutation::Tree(TreeStyleMutation::Insert {
                node: m,
                old_parent: None,
                new_parent: inner_sticky,
            })],
        )
        .unwrap();
        assert_eq!(pr.isolated_oof_patch_count(), 0);
        assert_prepared_parity(&tree, viewport, &mut pr, "bailout fixed inside sticky inside fixed scroller");
    }
}
