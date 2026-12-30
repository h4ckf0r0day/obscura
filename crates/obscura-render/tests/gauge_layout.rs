use obscura_dom::parse_html;
use obscura_render::{layout_dom, BoxSizing, Display};

#[test]
fn native_gauges_share_a_line_and_resolve_their_own_em_sizes() {
    let tree = parse_html(
        r#"<!doctype html><style>body { margin:0; width:300px; font-size:16px }</style>
        <div><meter id=m></meter><progress id=p></progress></div>
        <div style="font-size:12px"><meter id=small></meter><progress id=large style="font-size:20px"></progress></div>"#,
    );
    let layout = layout_dom(&tree, (600.0, 300.0));
    let id = |name| tree.get_element_by_id(name).unwrap();
    for (name, width, height) in [
        ("m", 80.0, 16.0),
        ("p", 160.0, 16.0),
        ("small", 60.0, 12.0),
        ("large", 200.0, 20.0),
    ] {
        let style = &layout.styles[&id(name)];
        assert_eq!(style.display, Display::Inline);
        assert!(style.is_inline_block);
        assert_eq!(style.box_sizing, BoxSizing::BorderBox);
        let rect = layout.rects[&id(name)];
        assert_eq!((rect.width, rect.height), (width, height), "{name}");
    }
    let meter = layout.rects[&id("m")];
    let progress = layout.rects[&id("p")];
    assert_eq!(meter.y, progress.y);
    assert_eq!(meter.x + meter.width, progress.x);
}

#[test]
fn native_gauge_axis_overrides_do_not_transfer_an_image_ratio() {
    let tree = parse_html(
        r#"<!doctype html><style>body { margin:0; width:300px; font-size:16px }</style>
        <div><progress id=percent style="width:50%;padding:4px"></progress></div>
        <div><meter id=tall style="height:24px"></meter></div>
        <div><meter id=block style="display:block"></meter></div>
        <div><meter id=auto style="width:auto">fallback</meter></div>
        <div><progress id=flat style="height:auto">fallback</progress></div>"#,
    );
    let layout = layout_dom(&tree, (600.0, 300.0));
    let size = |name| {
        let rect = layout.rects[&tree.get_element_by_id(name).unwrap()];
        (rect.width, rect.height)
    };
    assert_eq!(size("percent"), (150.0, 16.0));
    assert_eq!(size("tall"), (80.0, 24.0));
    assert_eq!(size("block"), (80.0, 16.0));
    assert_eq!(size("auto"), (0.0, 16.0));
    assert_eq!(size("flat"), (160.0, 0.0));
}
