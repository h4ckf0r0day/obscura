#![cfg(feature = "paint")]

use std::collections::HashMap;

use obscura_dom::parse_html;
use obscura_render::{
    layout_dom, paint_dom, paint_dom_scrolled, prepare_dom, RenderResourceCache,
};

#[test]
fn scrolled_normal_flow_ifc_text_paints_behind_fixed_and_sticky_overlays() {
    let mut paragraphs = String::new();
    for i in 0..30 {
        paragraphs.push_str(&format!(
            "<p style=\"margin:0;height:40px;font-size:24px;line-height:40px;color:#000000\">MMMMMM SCROLLED ROW {i} MMMMMM</p>"
        ));
    }
    let html = format!(
        r#"<!doctype html><html><head><style>
            html, body {{ margin: 0; padding: 0; background: #ffffff; }}
            #sticky-nav {{
                position: sticky; top: 0; left: 0; width: 320px; height: 60px;
                z-index: 500; background: #ffffff;
            }}
            #fixed-cookie {{
                position: fixed; left: 0; bottom: 0; width: 320px; height: 100px;
                z-index: 40; background: #ffffff;
            }}
        </style></head><body>
            <div id="sticky-nav"></div>
            <main>{paragraphs}</main>
            <div id="fixed-cookie"></div>
        </body></html>"#
    );
    let tree = parse_html(&html);
    let pixmap = paint_dom_scrolled(&tree, (320.0, 400.0), None, (0.0, 200.0)).expect("pixmap");

    let count_dark = |y0: u32, y1: u32| -> usize {
        (y0..y1)
            .flat_map(|y| (8..312).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let p = pixmap.pixel(x, y).unwrap();
                p.red() < 120 && p.green() < 120 && p.blue() < 120
            })
            .count()
    };
    assert_eq!(
        count_dark(4, 56),
        0,
        "scrolled normal-flow IFC text must not bleed on top of position:sticky z-index:500 header"
    );
    assert_eq!(
        count_dark(304, 396),
        0,
        "scrolled normal-flow IFC text must not bleed on top of position:fixed z-index:40 overlay"
    );
    assert!(
        count_dark(80, 280) > 100,
        "scrolled normal-flow IFC text must still render in the unobstructed middle viewport"
    );
}

#[test]
fn opacity_transform_and_isolation_establish_step7_stacking_contexts_and_hit_test_parity() {
    let html = r#"<!doctype html><html><body style="margin:0;background:#ffffff">
        <div id="op-host" style="position:relative;opacity:0.99;width:40px;height:40px">
            <div id="op-child" style="position:absolute;z-index:999;left:0;top:0;width:40px;height:40px;background:#ff0000"></div>
        </div>
        <div id="op-cover" style="position:absolute;z-index:1;left:0;top:0;width:40px;height:40px;background:#0000ff"></div>

        <div id="tf-host" style="position:absolute;left:50px;top:0;transform:translateX(0px);width:40px;height:40px">
            <div id="tf-child" style="position:absolute;z-index:999;left:0;top:0;width:40px;height:40px;background:#ff0000"></div>
        </div>
        <div id="tf-cover" style="position:absolute;z-index:1;left:50px;top:0;width:40px;height:40px;background:#0000ff"></div>

        <div id="iso-host" style="position:absolute;left:100px;top:0;isolation:isolate;width:40px;height:40px">
            <div id="iso-child" style="position:absolute;z-index:999;left:0;top:0;width:40px;height:40px;background:#ff0000"></div>
            <div id="iso-fixed" style="position:fixed;left:0;top:80px;width:20px;height:20px;background:#00ff00"></div>
        </div>
        <div id="iso-cover" style="position:absolute;z-index:1;left:100px;top:0;width:40px;height:40px;background:#0000ff"></div>
    </body></html>"#;
    let tree = parse_html(html);
    let laid = layout_dom(&tree, (160.0, 120.0));
    let pixmap = paint_dom(&tree, (160.0, 120.0), None).expect("pixmap");
    let mut resources = RenderResourceCache::default();
    let prepared = prepare_dom(&tree, (160.0, 120.0), None, &mut resources).expect("prepared");
    let scroll = prepared.resolve_scroll_state(&tree, (0.0, 0.0), &HashMap::new());

    for (label, x, cover_id) in [
        ("opacity", 20, "op-cover"),
        ("transform", 70, "tf-cover"),
        ("isolation", 120, "iso-cover"),
    ] {
        let p = pixmap.pixel(x, 20).unwrap();
        assert!(
            p.blue() > 235 && p.red() < 20 && p.green() < 20,
            "{label} high-z descendant escaped its stacking context: {p:?}"
        );
        let expected = tree.get_element_by_id(cover_id).unwrap();
        assert_eq!(
            prepared.hit_test(&tree, &scroll, x as f32, 20.0),
            Some(expected),
            "{label} PreparedRender::hit_test must match paint stacking order"
        );
    }

    // `isolation: isolate` establishes a stacking context without capturing
    // `position: fixed` as a containing block.
    let iso_fixed = tree.get_element_by_id("iso-fixed").unwrap();
    assert!(
        laid.viewport_fixed_nodes(&tree).contains(&iso_fixed),
        "isolation: isolate must not capture position: fixed as a containing block"
    );
}

#[test]
fn positioned_auto_paints_above_floats_and_ifc_text_while_hoisting_high_z_descendants() {
    let html = r#"<!doctype html><html><body style="margin:0;background:#ffffff">
        <div style="float:left;width:60px;height:60px;background:#000000"></div>
        <p style="margin:0;height:60px;font-size:24px;line-height:30px;color:#000000">MMMMMM MMMMMM</p>
        <div id="pos-auto" style="position:absolute;left:0;top:0;width:120px;height:60px;background:#00ff00"></div>

        <div id="rel-wrap" style="position:relative;clear:both;width:40px;height:40px">
            <div id="hoisted" style="position:absolute;z-index:5;left:0;top:0;width:40px;height:40px;background:#0000ff"></div>
        </div>
        <div id="lower-z" style="position:absolute;z-index:2;left:0;top:60px;width:40px;height:40px;background:#ff0000"></div>
    </body></html>"#;
    let tree = parse_html(html);
    let pixmap = paint_dom(&tree, (140.0, 140.0), None).expect("pixmap");

    // Positioned `z-index: auto` green overlay covers both the black float and black IFC text.
    for y in 4..56 {
        for x in 4..116 {
            let p = pixmap.pixel(x, y).unwrap();
            assert!(
                p.green() > 240 && p.red() < 20 && p.blue() < 20,
                "float or IFC text bled over position:absolute z-index:auto at ({x},{y}): {p:?}"
            );
        }
    }

    // `z-index: 5` descendant inside `position: relative; z-index: auto` escapes and covers `z-index: 2`.
    let p = pixmap.pixel(20, 80).unwrap();
    assert!(
        p.blue() > 240 && p.red() < 20 && p.green() < 20,
        "z-index:5 descendant inside position:relative z-index:auto must paint over z-index:2 sibling: {p:?}"
    );
}
