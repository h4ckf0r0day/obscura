#![cfg(feature = "paint")]

use std::collections::HashMap;

use obscura_dom::parse_html;
use obscura_render::{layout_dom, prepare_dom, RenderResourceCache};

#[test]
fn hit_test_skips_inherited_visibility_hidden_modal_descendants() {
    let html = r##"<!doctype html><html><head><style>
        html, body { margin: 0; }
        #target { position: absolute; left: 20px; top: 20px; width: 120px; height: 40px; }
        #closed-modal {
            position: fixed; inset: 0; z-index: 2000;
            visibility: hidden;
        }
        #modal-holder { width: 200px; height: 200px; }
    </style></head><body>
        <a id="target" href="#ok">Contact</a>
        <div id="closed-modal"><div id="modal-holder"><span>Closed Modal</span></div></div>
    </body></html>"##;
    let tree = parse_html(html);
    let target = tree.get_element_by_id("target").unwrap();
    let holder = tree.get_element_by_id("modal-holder").unwrap();
    let mut resources = RenderResourceCache::default();
    let prepared = prepare_dom(&tree, (400.0, 300.0), None, &mut resources).expect("prepared");
    assert_eq!(
        prepared.computed_display_and_visibility(holder).map(|(_, vis)| vis),
        Some("hidden"),
        "descendant of visibility:hidden container must inherit hidden visibility"
    );
    let scroll = prepared.resolve_scroll_state(&tree, (0.0, 0.0), &HashMap::new());
    assert_eq!(
        prepared.hit_test(&tree, &scroll, 50.0, 35.0),
        Some(target),
        "PreparedRender::hit_test must skip descendants inheriting visibility:hidden"
    );
}

#[test]
fn visibility_inherit_and_pointer_events_inherit_preserve_parent_hidden_state() {
    let html = r##"<!doctype html><html><head><style>
        html, body { margin: 0; }
        #nav-link { position: absolute; left: 10px; top: 10px; width: 140px; height: 40px; }
        #submenu {
            position: absolute; left: 0; top: 0; width: 200px; height: 100px; z-index: 999;
            visibility: hidden;
            visibility: invalid-token;
        }
        #submenu li, #submenu a {
            display: block; width: 200px; height: 40px;
            visibility: inherit;
        }
        #pe-parent {
            position: absolute; left: 10px; top: 120px; width: 140px; height: 40px; z-index: 999;
            pointer-events: none;
            pointer-events: invalid-token;
        }
        #pe-child {
            width: 140px; height: 40px;
            pointer-events: inherit;
        }
        #under-pe {
            position: absolute; left: 10px; top: 120px; width: 140px; height: 40px;
        }
    </style></head><body>
        <a id="nav-link" href="#services">Services</a>
        <ul id="submenu"><li><a id="hidden-item" href="#jobs">Jobs</a></li></ul>
        <a id="under-pe" href="#under">Under PE</a>
        <div id="pe-parent"><div id="pe-child"></div></div>
    </body></html>"##;
    let tree = parse_html(html);
    let nav_link = tree.get_element_by_id("nav-link").unwrap();
    let hidden_item = tree.get_element_by_id("hidden-item").unwrap();
    let under_pe = tree.get_element_by_id("under-pe").unwrap();
    let pe_child = tree.get_element_by_id("pe-child").unwrap();

    let mut resources = RenderResourceCache::default();
    let prepared = prepare_dom(&tree, (400.0, 300.0), None, &mut resources).expect("prepared");
    assert_eq!(
        prepared
            .computed_display_and_visibility(hidden_item)
            .map(|(_, vis)| vis),
        Some("hidden"),
        "visibility:inherit inside visibility:hidden must stay hidden"
    );
    assert!(
        prepared.pointer_events_none(pe_child),
        "pointer-events:inherit inside pointer-events:none must stay none"
    );
    let scroll = prepared.resolve_scroll_state(&tree, (0.0, 0.0), &HashMap::new());
    assert_eq!(prepared.hit_test(&tree, &scroll, 50.0, 25.0), Some(nav_link));
    assert_eq!(prepared.hit_test(&tree, &scroll, 50.0, 140.0), Some(under_pe));
}

#[test]
fn position_unset_and_initial_reset_absolute_to_static() {
    let html = r##"<!doctype html><html><head><style>
        html, body { margin: 0; }
        #header { position: relative; }
        #nav { position: absolute; top: 80px; left: 0; width: 200px; height: 40px; }
        #fixed-reset { position: fixed; top: 0; left: 0; width: 100px; height: 20px; }
        @media (min-width: 300px) {
            #header { position: unset; }
            #nav { position: unset; }
            #fixed-reset { position: initial; }
        }
        #main { position: relative; width: 200px; height: 200px; }
    </style></head><body>
        <header id="header"><nav id="nav"><a id="svc" href="#svc" style="display:block;width:120px;height:40px">Services</a></nav></header>
        <div id="fixed-reset"></div>
        <main id="main">Body</main>
    </body></html>"##;
    let tree = parse_html(html);
    let nav = tree.get_element_by_id("nav").unwrap();
    let svc = tree.get_element_by_id("svc").unwrap();
    let fixed_reset = tree.get_element_by_id("fixed-reset").unwrap();
    let main = tree.get_element_by_id("main").unwrap();

    let laid = layout_dom(&tree, (400.0, 300.0));
    assert_eq!(
        laid.styles[&nav].position, None,
        "position:unset must reset absolute to static"
    );
    assert!(
        !laid.styles[&fixed_reset].position_fixed,
        "position:initial must clear position_fixed"
    );
    assert_eq!(laid.styles[&fixed_reset].position, None);
    let nav_rect = laid.rects[&nav];
    let main_rect = laid.rects[&main];
    assert!(
        main_rect.y >= nav_rect.y + nav_rect.height - 0.5,
        "main ({main_rect:?}) must lay out below static nav ({nav_rect:?})"
    );
    let mut resources = RenderResourceCache::default();
    let prepared = prepare_dom(&tree, (400.0, 300.0), None, &mut resources).expect("prepared");
    let scroll = prepared.resolve_scroll_state(&tree, (0.0, 0.0), &HashMap::new());
    assert_eq!(prepared.hit_test(&tree, &scroll, 40.0, 20.0), Some(svc));
}
