#![cfg(feature = "paint")]

use obscura_dom::parse_html;
use obscura_render::{
    paint_dom_scrolled_at_animation_time_with_surface_color, try_paint_table_viewport,
    try_table_document_size, AnimationSampleTime,
};

fn table(row: &str, suffix: &str) -> String {
    format!(
        "<!doctype html><html lang=en><head><meta charset=utf-8><title>Data</title></head>\n\
         <body><table class=records><tbody>\n{}{suffix}</tbody></table>\n\
         <!-- no author CSS --><script>void 0</script></body></html>",
        row.repeat(160)
    )
}

#[test]
fn table_viewport_equals_full_paint_even_when_late_rows_widen_the_column() {
    let tree = parse_html(&table(
        "<tr><td data-index=1>ABC 1</td></tr>\n",
        &format!("<tr><td>{}</td></tr>", "W".repeat(180)),
    ));
    let generation = tree.mutation_generation();
    for (viewport, color) in [
        ((280.0, 154.0), [0, 0, 0, 0]),
        ((960.0, 720.0), [247, 249, 253, 255]),
    ] {
        let fast = try_paint_table_viewport(&tree, viewport, color).expect("plain table");
        let full = paint_dom_scrolled_at_animation_time_with_surface_color(
            &tree,
            viewport,
            None,
            (0.0, 0.0),
            AnimationSampleTime::default(),
            color,
        )
        .unwrap();
        assert!(fast.data() == full.data(), "mismatched {viewport:?}");
    }
    assert_eq!(generation, tree.mutation_generation());
}

#[test]
fn table_viewport_rejects_global_dependencies_even_in_unseen_rows() {
    let row = "<tr><td>record</td></tr>";
    for suffix in [
        "<tr><td style='width:70px'>styled</td></tr>",
        "<tr><td colspan=2>span</td></tr>",
        "<tr><td>left</td><td>right</td></tr>",
        "<tr><td><style>td{color:red}</style></td></tr>",
        "<tr><td>مرحبا</td></tr>",
        "<tr><td><img></td></tr>",
    ] {
        let tree = parse_html(&table(row, suffix));
        assert!(
            try_paint_table_viewport(&tree, (600.0, 300.0), [255; 4]).is_none(),
            "{suffix}"
        );
    }
    for html in [
        table(row, "").replace("<table ", "<table border=1 "),
        table(row, "").replace("<body>", "<body dir=rtl>"),
        table(row, "") + "<style>td {text-align: center}</style>",
        table("<tr><td></td></tr>", ""),
        table(
            "<tr><td>a long line of text that should wrap </td></tr>",
            "",
        ),
    ] {
        assert!(try_paint_table_viewport(&parse_html(&html), (96.0, 600.0), [255; 4]).is_none());
    }
}

#[test]
fn table_viewport_matches_large_auto_track_layout() {
    // Above the table layout threshold, the full tree takes the generic
    // auto-track path while the viewport still uses intrinsic table sizing.
    let rows = (0..4097)
        .map(|i| format!("<tr><td>Sample {i}</td></tr>"))
        .collect::<String>();
    let tree = parse_html(&format!(
        "<!doctype html><table><tbody>{rows}</tbody></table>"
    ));
    let viewport = (720.0, 480.0);
    let view = try_paint_table_viewport(&tree, viewport, [255; 4]).unwrap();
    let full = obscura_render::paint_dom(&tree, viewport, None).unwrap();
    assert!(view.data() == full.data());
    assert!(try_paint_table_viewport(&tree, (96.25, 480.0), [255; 4]).is_none());
}

#[test]
fn table_viewport_keeps_late_column_maxima_and_full_scroll_extent() {
    // The widest cells are in different groups, well below the viewport.
    // More than 4096 total cells also exercises the full grid's auto tracks.
    let mut html = String::from("<!doctype html><body><table><tbody>");
    for i in 0..1500 {
        if i == 1499 {
            html.push_str("</tbody><tbody>");
        }
        let first = if i == 1498 { "Wide late value" } else { "id" };
        let second = if i == 1499 { "WWWWWWW" } else { "ii" };
        html.push_str(&format!(
            "<tr><td>{first} {i}</td><td>{second}</td><td>{i}.5</td></tr>"
        ));
    }
    html.push_str("</tbody></table>");
    let tree = parse_html(&html);
    let viewport = (800.0, 360.0);
    let generation = tree.mutation_generation();
    let image = try_paint_table_viewport(&tree, viewport, [255; 4]).unwrap();
    let size = try_table_document_size(&tree, viewport).unwrap();
    assert_eq!(tree.mutation_generation(), generation);

    let mut resources = obscura_render::RenderResourceCache::default();
    let mut full = obscura_render::prepare_dom(&tree, viewport, None, &mut resources).unwrap();
    assert_eq!(size, full.content_size());
    assert_eq!(size, (800.0, 33018.0));
    let scroll = full.resolve_scroll_state(&tree, (0.0, 0.0), &Default::default());
    let reference = obscura_render::paint_prepared_with_scroll_and_surface_color(
        &tree, &mut full, &mut resources, &scroll, [255; 4],
    )
    .unwrap();
    assert!(image.data() == reference.data());
}

#[test]
fn table_viewport_measures_single_column_and_rejects_uncertain_extents() {
    let viewport = (320.0, 180.0);
    let one = parse_html(&table("<tr><td>row 42</td></tr>", ""));
    assert_eq!(
        try_table_document_size(&one, viewport),
        Some((320.0, 3538.0))
    );

    let row = "<tr><td>A</td><td>B</td></tr>";
    for suffix in [
        "<tr><td style='height:99px'>X</td><td>B</td></tr>",
        "<tr><td>one</td></tr>",
        "<tr><td></td><td></td></tr>",
        "<tr><td>OK</td><td>A<!-- split -->B</td></tr>",
        "<tr><td>Пример</td><td>B</td></tr>",
        "<tr><td>wide final text that will wrap in a narrow column</td><td>B</td></tr>",
    ] {
        let tree = parse_html(&table(row, suffix));
        assert!(try_table_document_size(&tree, viewport).is_none(), "{suffix}");
        assert!(try_paint_table_viewport(&tree, viewport, [255; 4]).is_none(), "{suffix}");
    }
    let overflow = parse_html(&table(
        "<tr><td>row 42</td></tr>",
        &format!("<tr><td>{}</td></tr>", "W".repeat(100)),
    ));
    // A wider final row is safe for a left-aligned one-column capture only.
    assert!(try_table_document_size(&overflow, viewport).is_none());
    assert!(try_paint_table_viewport(&overflow, viewport, [255; 4]).is_some());
}

#[test]
fn styled_table_viewport_keeps_late_widths_stripes_and_scroll_geometry() {
    let viewport = (800.0, 320.0);
    for (row, late, css) in [
        (
            "<tr><td>row 1</td></tr>",
            "<tr><td>WWWWWWWWWWWWWWWWWW</td></tr>",
            "table { border-spacing:0 } td { padding:4px 8px } tr:nth-child(even) { background:#def }",
        ),
        (
            "<tr><td>row 1</td><td>25</td></tr>",
            "<tr><td>late and wide</td><td>2</td></tr><tr><td>A</td><td>more text</td></tr>",
            "table { border-spacing:5px 3px } tbody > tr > td { padding:1px 4px 2px 3px }
             table.records tr:nth-child(odd) td { background-color:#fed }
             tr:first-child td, td:nth-child(2) { color:navy }",
        ),
    ] {
        let html = table(row, &format!("</tbody><tbody>{late}"))
            .replace("</head>", &format!("<style>{css}</style></head>"))
            .replace("</body>", "<style>td:first-child{color:#063}</style></body>");
        let tree = parse_html(&html);
        let generation = tree.mutation_generation();
        let fast = try_paint_table_viewport(&tree, viewport, [255; 4]).unwrap();
        let size = try_table_document_size(&tree, viewport).unwrap();
        assert_eq!(tree.mutation_generation(), generation);
        let mut resources = obscura_render::RenderResourceCache::default();
        let mut full = obscura_render::prepare_dom(&tree, viewport, None, &mut resources).unwrap();
        assert_eq!(size, full.content_size(), "{css}");
        let scroll = full.resolve_scroll_state(&tree, (0.0, 0.0), &Default::default());
        let reference = obscura_render::paint_prepared_with_scroll_and_surface_color(
            &tree, &mut full, &mut resources, &scroll, [255; 4],
        )
        .unwrap();
        assert!(fast.data() == reference.data(), "{css}");
    }
}

#[test]
fn styled_table_viewport_rejects_unsupported_dependencies() {
    let viewport = (600.0, 300.0);
    let source = table("<tr><td>A</td><td>123</td></tr>", "");
    for css in [
        "tr:last-child{color:blue}",
        "tr:nth-last-child(150){background:red}",
        "tbody:has(.late) td{color:red}",
        "tr:nth-child(even) td{padding:8px}",
        "td.marked{padding-top:4px}",
        "td{padding:1.5px}",
        "td{padding:10%}",
        "td{font-family:serif}",
        "td{text-align:center}",
        "td{background:url(image.png)}",
        "table{width:90%}",
        "@media(min-width:10px){td{padding:4px}}",
        "tr{td{color:red}}",
    ] {
        let html = source.replace("</body>", &format!("<style>{css}</style></body>"));
        let tree = parse_html(&html);
        assert!(try_paint_table_viewport(&tree, viewport, [255; 4]).is_none(), "{css}");
        assert!(try_table_document_size(&tree, viewport).is_none(), "{css}");
    }
}

#[test]
fn styled_table_viewport_rejects_cssom_edits_without_text_mutations() {
    let html = table("<tr><td>row 1</td></tr>", "")
        .replace("</head>", "<style id=rules>td{padding:3px}</style></head>");
    let tree = parse_html(&html);
    let viewport = (600.0, 300.0);
    assert!(try_table_document_size(&tree, viewport).is_some());
    let owner = tree.get_element_by_id("rules").unwrap();
    assert!(tree.update_cssom_stylesheet(owner, 0, 0, vec!["td{padding:15px}".into()], true));
    assert!(try_table_document_size(&tree, viewport).is_none());
    assert!(try_paint_table_viewport(&tree, viewport, [255; 4]).is_none());
}
