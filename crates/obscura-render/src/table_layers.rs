//! Solid backgrounds in the separated-border table model. Each layer covers
//! cell boxes, leaving border-spacing and the caption outside its paint area.

use crate::{Display, Edges, LayoutStyle, TableRowDisplay};
use obscura_dom::tree::{DomTree, NodeId};
use std::collections::HashMap;

pub(crate) enum Layer {
    Distributed,
    Cell([Option<NodeId>; 4]),
}

fn supported(style: &LayoutStyle) -> bool {
    crate::collapsed::plain(style)
        && style.display != Display::None
        && !style.display_contents
        && style.visibility_hidden.is_none()
        && style.position.is_none()
        && !style.background_clip_text()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn collect(
    tree: &DomTree,
    table: NodeId,
    styles: &HashMap<NodeId, LayoutStyle>,
    layers: &mut HashMap<NodeId, Layer>,
    columns: &[(Option<NodeId>, Option<NodeId>)],
    span: impl Fn(NodeId) -> usize,
    rows: &[(NodeId, usize)],
    ncols: usize,
    cells: &[(NodeId, usize, usize, usize, usize)],
) -> Option<()> {
    let structural = |id: NodeId| {
        styles
            .get(&id)
            .filter(|s| supported(s) && s.border == Edges::default())
    };
    let mut tracks = Vec::new();
    let mut colored = false;
    for &(group, column) in columns {
        if tracks.len() == ncols {
            break;
        }
        for id in [group, column].into_iter().flatten() {
            colored |= structural(id)?
                .background_color
                .is_some_and(|bg| bg[3] != 0);
        }
        let count = span(column.or(group)?).min(ncols - tracks.len());
        tracks.resize(tracks.len() + count, [group, column]);
    }
    if !colored {
        return None;
    }

    // Validate before withholding any row backgrounds. A spanning cell needs
    // a different clipping rule and cannot reuse its entire border box.
    let mut sections = Vec::with_capacity(rows.len());
    for &(row, _) in rows {
        if structural(row)?.table_row_display != Some(TableRowDisplay::Row) {
            return None;
        }
        let parent = crate::dom::rendered_parent(tree, row)?;
        let section = (parent != table).then_some(parent);
        if let Some(id) = section {
            if !matches!(
                structural(id)?.table_row_display,
                Some(TableRowDisplay::Group | TableRowDisplay::Header | TableRowDisplay::Footer)
            ) {
                return None;
            }
        }
        sections.push(section);
    }
    for &(cell, _, _, rs, cs) in cells {
        let style = styles.get(&cell)?;
        if rs != 1 || cs != 1 || !style.is_table_cell_box || !supported(style) {
            return None;
        }
    }

    for (&(row, _), &section) in rows.iter().zip(&sections) {
        layers.insert(row, Layer::Distributed);
        if let Some(id) = section {
            layers.insert(id, Layer::Distributed);
        }
    }
    for &(cell, r, c, _, _) in cells {
        let [group, column] = tracks.get(c).copied().unwrap_or_default();
        layers.insert(
            cell,
            Layer::Cell([group, column, sections[r], Some(rows[r].0)]),
        );
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use crate::{layout_dom, paint_dom, Pixmap, Rect};
    use obscura_dom::tree_sink::parse_html;

    fn rgb(image: &Pixmap, x: f32, y: f32) -> [u8; 3] {
        let p = image.pixel(x as u32, y as u32).unwrap();
        [p.red(), p.green(), p.blue()]
    }

    #[test]
    fn column_color_follows_final_cell_edges_and_skips_spacing_and_caption() {
        for css in [
            "table{table-layout:fixed}col:nth-child(2){width:110px}",
            "col:first-child{width:50%}col:last-child{width:45px}",
        ] {
            let tree = parse_html(&format!(
                r#"
                <style>body{{margin:0;background:white}}table{{width:240px;background:navy;border-spacing:4px}}
                caption{{height:16px}}td,th{{height:22px;padding:0}}th{{background:lime}}
                td{{background:transparent}}col:nth-child(2){{background:#f7cf87}}{css}</style>
                <table><colgroup><col><col><col></colgroup><caption id=cap></caption>
                <thead><tr><th></th><th id=h></th><th></th></tr></thead>
                <tbody><tr><td id=a></td><td id=b></td><td id=c></td></tr></tbody></table>"#
            ));
            let view = (300.0, 180.0);
            let layout = layout_dom(&tree, view);
            let id = |s| tree.get_element_by_id(s).unwrap();
            let rect = |s| layout.rects[&id(s)];
            let image = paint_dom(&tree, view, None).unwrap();
            let b = rect("b");
            assert_ne!(b.width, rect("a").width);
            assert_eq!(
                layout.styles[&id("b")].background_color.unwrap_or_default()[3],
                0
            );
            for x in [b.x + 1.0, b.x + b.width - 2.0] {
                assert_eq!(rgb(&image, x, b.y + 3.0), [247, 207, 135]);
                assert_eq!(rgb(&image, x, rect("h").y + 3.0), [0, 255, 0]);
                assert_eq!(rgb(&image, x, rect("cap").y + 3.0), [255; 3]);
                assert_eq!(rgb(&image, x, b.y - 2.0), [0, 0, 128]);
            }
            for x in [rect("a").x + 1.0, b.x - 2.0, rect("c").x + 1.0] {
                assert_eq!(rgb(&image, x, b.y + 3.0), [0, 0, 128]);
            }
        }
    }

    #[test]
    fn table_layers_respect_column_span_and_row_precedence() {
        let tree = parse_html(
            r#"
            <style>body{margin:0}table{width:210px;border-spacing:4px;background:white}
            td{height:20px;padding:0}</style>
            <table><colgroup style="background:red"><col><col span=2 style="background:blue"></colgroup>
            <tbody><tr><td id=a></td><td id=b></td><td id=c style="background:rgba(255,0,0,.5)"></td></tr></tbody>
            <tbody style="background:lime"><tr><td></td><td id=d></td><td></td></tr>
            <tr style="background:purple"><td></td><td id=e></td><td id=f style="background:yellow"></td></tr></tbody></table>"#,
        );
        let view = (270.0, 180.0);
        let layout = layout_dom(&tree, view);
        let image = paint_dom(&tree, view, None).unwrap();
        let rect = |s| -> Rect { layout.rects[&tree.get_element_by_id(s).unwrap()] };
        let pixel = |s| rgb(&image, rect(s).x + 2.0, rect(s).y + 2.0);
        assert_eq!(pixel("a"), [255, 0, 0]);
        assert_eq!(pixel("b"), [0, 0, 255]);
        let [red, green, blue] = pixel("c");
        assert!((126..=129).contains(&red) && green == 0 && (126..=129).contains(&blue));
        assert_eq!(pixel("d"), [0, 255, 0]);
        assert_eq!(pixel("e"), [128, 0, 128]);
        assert_eq!(pixel("f"), [255, 255, 0]);
        assert_eq!(rgb(&image, rect("e").x - 2.0, rect("e").y + 2.0), [255; 3]);
    }

    #[test]
    fn horizontal_table_overrides_vertical_ancestor() {
        let tree = parse_html(
            "<style>body{writing-mode:vertical-rl}table{writing-mode:horizontal-tb}col{background:red}</style><table><col><tr><td>A</td></tr></table>",
        );
        assert!(!layout_dom(&tree, (180.0, 120.0)).table_underlays.is_empty());
    }

    #[test]
    fn unsupported_table_layers_leave_all_row_backgrounds_in_place() {
        for css in [
            "col{visibility:collapse}",
            "table{writing-mode:vertical-rl}",
            "body{writing-mode:vertical-lr}",
            "table{writing-mode:sideways-lr}",
            "table{border-collapse:collapse}",
            "tr:last-child{opacity:.5}",
        ] {
            let tree = parse_html(&format!(
                "<style>col{{background:red}}tr{{background:blue}}{css}</style><table><col><tr><td>A</td></tr><tr><td>B</td></tr></table>"
            ));
            assert!(layout_dom(&tree, (180.0, 120.0)).table_underlays.is_empty());
        }
    }
}
