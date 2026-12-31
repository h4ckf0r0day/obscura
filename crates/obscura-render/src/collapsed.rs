//! Collapsed cell edges are shared grid geometry. The original styles remain
//! available for CSSOM and for rebuilding a table after a cascade change.

use crate::{BackgroundClip, BorderStyle, Edges, LayoutStyle, Rect};
use obscura_dom::tree::{DomTree, NodeId};
use std::collections::HashMap;

type Placement = (NodeId, usize, usize, usize, usize);

#[derive(Default)]
pub(crate) struct Registry {
    pub cells: HashMap<NodeId, Edges>,
    #[cfg(feature = "paint")]
    pub rows: std::collections::HashSet<NodeId>,
    pub tables: HashMap<NodeId, Table>,
}

pub(crate) struct Table {
    pub outer: Edges,
    cells: Vec<Placement>,
    lines: Vec<Line>,
    full_height_lines: usize,
    x: Vec<f32>,
    y: Vec<f32>,
    // A span starting above the viewport can still intersect the capture.
    max_rows: usize,
    max_width: f32,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Stroke {
    width: f32,
    double: bool,
    color: [u8; 4],
}

impl Stroke {
    fn wins(self, other: Self) -> bool {
        self.width > other.width || (self.width == other.width && (self.double || !other.double))
    }
}

struct Line {
    vertical: bool,
    start: (usize, usize),
    end: (usize, usize),
    stroke: Stroke,
    extend: [f32; 2],
}

#[derive(Default)]
struct Junction {
    winner: Stroke,
    widths: [f32; 2],
}

pub(crate) fn plain(style: &LayoutStyle) -> bool {
    let no_transforms = style.transforms.as_deref().is_none_or(|t| {
        t.transform_ops.is_empty()
            && t.individual_translate.is_none()
            && t.individual_rotate.is_none()
            && t.individual_scale.is_none()
    });
    let no_extras = style.extras.as_deref().is_none_or(|e| {
        e.color_filters.is_none()
            && e.clip_path.is_none()
            && e.basic_clip_shape.is_none()
            && e.box_shadow.is_none()
    });
    let plain_border = style.border_model.as_deref().is_none_or(|bm| {
        bm.radii == Default::default()
            && !bm.styles.as_array().contains(&BorderStyle::Hidden)
    });
    let no_bg_layers = style.background_layers.as_deref().is_none_or(|bg| {
        bg.mask_image.is_none()
            && bg.gradient_mask.is_none()
            && bg.background_clip == BackgroundClip::BorderBox
            && bg.background_image.is_none()
            && bg.background_gradient.is_none()
            && bg.background_radial_gradient.is_none()
            && bg.background_conic_gradient.is_none()
            && bg.background_gradient_layers.is_empty()
    });
    style.direction != Some(taffy::Direction::Rtl)
        && !style.effectively_invisible
        && style.opacity.unwrap_or(1.0) == 1.0
        && !style.overflow_hidden
        && no_transforms
        && no_extras
        && plain_border
        && no_bg_layers
}

fn strokes(style: &LayoutStyle) -> Option<[Stroke; 4]> {
    if !style.is_table_cell_box {
        return None;
    }
    border_strokes(style)
}

fn border_strokes(style: &LayoutStyle) -> Option<[Stroke; 4]> {
    if !plain(style) || style.position.is_some() {
        return None;
    }
    let b = style.border;
    let widths = [b.top, b.right, b.bottom, b.left];
    let mut edges = [Stroke::default(); 4];
    let bm = style.border_model();
    for (side, edge) in edges.iter_mut().enumerate() {
        let line = bm.styles.as_array()[side];
        if !matches!(
            line,
            BorderStyle::None | BorderStyle::Solid | BorderStyle::Double
        ) {
            return None;
        }
        edge.width = widths[side];
        edge.double = line == BorderStyle::Double && edge.width >= 3.0;
        edge.color = bm.colors.as_array()[side]
            .or(style.border_color)
            .or(style.color)
            .unwrap_or([0, 0, 0, 255]);
        if !edge.width.is_finite() || (edge.width > 0.0 && edge.color[3] != 255) {
            return None;
        }
    }
    Some(edges)
}

impl Registry {
    pub fn prepare(
        &mut self,
        tree: &DomTree,
        id: NodeId,
        rows: &[(NodeId, usize)],
        columns: usize,
        placed: &[Placement],
        styles: &HashMap<NodeId, LayoutStyle>,
    ) -> Option<()> {
        let table = styles.get(&id)?;
        if table.border_collapse != Some(true)
            || table.border != Edges::default()
            || table.padding != Edges::default()
            || !plain(table)
        {
            return None;
        }
        let bordered = |node| styles.get(&node).is_some_and(|s| s.border != Edges::default());
        let row_rules = rows.iter().any(|&(row, _)| bordered(row));
        if !row_rules && !placed.iter().any(|p| bordered(p.0)) {
            return None;
        }
        // Other structural backgrounds and borders still require separate layers.
        let structural = |node| {
            styles.get(&node).is_none_or(|s| {
                s.border == Edges::default()
                    && s.background_color.is_none()
                    && s.position.is_none()
                    && plain(s)
            })
        };
        for child in tree.children(id) {
            if styles.get(&child).is_some_and(|s| s.table_row_display == Some(crate::TableRowDisplay::Row)) {
                continue;
            }
            if !structural(child) {
                return None;
            }
            if tree.borrow_node(child).is_some_and(|n| {
                n.as_element()
                    .is_some_and(|e| e.local.as_ref() == "colgroup")
            }) {
                if tree.children(child).into_iter().any(|col| !structural(col)) {
                    return None;
                }
            }
        }
        let regular = placed.len() == rows.len() * columns
            && placed.iter().all(|p| p.3 == 1 && p.4 == 1);
        let mut rules = Vec::new();
        if row_rules {
            // Each row boundary must be represented by cell edges all the
            // way across the table. Never draw a rule through a spanning cell.
            if !regular {
                return None;
            }
            rules.reserve(rows.len());
            for &(row, _) in rows {
                let style = styles.get(&row)?;
                if style.table_row_display != Some(crate::TableRowDisplay::Row)
                    || style.background_color.is_some()
                    || style.border.left != 0.0
                    || style.border.right != 0.0
                {
                    return None;
                }
                let [top, _, bottom, _] = border_strokes(style)?;
                rules.push([top, bottom]);
            }
        } else if rows.iter().any(|&(row, _)| !structural(row)) {
            return None;
        }

        // A complete, unspanned grid with one border needs just one stroke
        // per grid line. Check this before allocating per-cell edge events.
        if regular && !row_rules {
            let stroke = strokes(styles.get(&placed.first()?.0)?)?[0];
            if placed
                .iter()
                .all(|p| styles.get(&p.0).and_then(strokes) == Some([stroke; 4]))
            {
                let half = stroke.width * 0.5;
                let outer = Edges {
                    top: half,
                    right: half,
                    bottom: half,
                    left: half,
                };
                self.cells.extend(placed.iter().map(|p| (p.0, outer)));
                let mut lines = Vec::with_capacity(columns + rows.len() + 2);
                for c in 0..=columns {
                    lines.push(Line {
                        vertical: true,
                        start: (c, 0),
                        end: (c, rows.len()),
                        stroke,
                        extend: [half; 2],
                    });
                }
                for r in 0..=rows.len() {
                    lines.push(Line {
                        vertical: false,
                        start: (0, r),
                        end: (columns, r),
                        stroke,
                        extend: [half; 2],
                    });
                }
                self.tables.insert(
                    id,
                    Table {
                        outer,
                        cells: placed.to_vec(),
                        lines,
                        full_height_lines: columns + 1,
                        x: vec![0.0; columns + 1],
                        y: vec![f32::NEG_INFINITY; rows.len() + 1],
                        max_rows: 1,
                        max_width: stroke.width,
                    },
                );
                return Some(());
            }
        }

        let mut borders = Vec::with_capacity(placed.len());
        let mut max_rows = 1;
        for &(cell, _, c, rs, cs) in placed {
            if c + cs > columns {
                return None;
            }
            max_rows = max_rows.max(rs);
            borders.push(strokes(styles.get(&cell)?)?);
        }
        let mut used = vec![[0.0f32; 4]; placed.len()];
        let mut outer = [0.0f32; 4];
        let mut lines = Vec::with_capacity(2 * placed.len());
        let mut joints = HashMap::<_, Junction>::new();
        let mut max_width = 0.0f32;
        // Each physical cell contributes exactly two intervals per axis.
        // End events precede starts, including at a rowspan's T junction.
        for vertical in [false, true] {
            let mut events = Vec::with_capacity(4 * placed.len());
            for (i, &(_, r, c, rs, cs)) in placed.iter().enumerate() {
                let (line, count, start, len) = if vertical {
                    (c, cs, r, rs)
                } else {
                    (r, rs, c, cs)
                };
                for (axis, side) in [(line, 1usize), (line + count, 0)] {
                    events.push((axis, start, true, side, i));
                    events.push((axis, start + len, false, side, i));
                }
            }
            events.sort_unstable();
            let mut active: [Option<usize>; 2] = [None; 2];
            let mut previous = 0;
            let sides = if vertical { [1, 3] } else { [2, 0] };
            let limit = if vertical { columns } else { rows.len() };
            for (axis, at, entering, owner, index) in events {
                if previous < at && active != [None, None] {
                    // Slot zero is above or left and wins equal-strength ties.
                    let edge = |slot: usize| active[slot].map(|i| borders[i][sides[slot]]);
                    let mut winner = match (edge(0), edge(1)) {
                        (Some(a), Some(b)) => {
                            if a.wins(b) {
                                a
                            } else {
                                b
                            }
                        }
                        (Some(a), None) if axis == limit => a,
                        (None, Some(b)) if axis == 0 => b,
                        _ => return None,
                    };
                    if !vertical && row_rules {
                        // A cell wins an equal-width, equal-style tie over a
                        // row. Between rows the upper row wins the same tie.
                        if axis > 0 && !winner.wins(rules[axis - 1][1]) {
                            winner = rules[axis - 1][1];
                        }
                        if axis < rules.len() && !winner.wins(rules[axis][0]) {
                            winner = rules[axis][0];
                        }
                    }
                    for slot in 0..2 {
                        if let Some(i) = active[slot] {
                            let side = sides[slot];
                            used[i][side] = used[i][side].max(winner.width * 0.5);
                            if axis == 0 || axis == limit {
                                outer[side] = outer[side].max(winner.width * 0.5);
                            }
                        }
                    }
                    if winner.width > 0.0 {
                        max_width = max_width.max(winner.width);
                        let point = |offset| {
                            if vertical {
                                (axis, offset)
                            } else {
                                (offset, axis)
                            }
                        };
                        let start = point(previous);
                        let end = point(at);
                        for vertex in [start, end] {
                            let joint = joints.entry(vertex).or_default();
                            if winner.wins(joint.winner) {
                                joint.winner = winner;
                            }
                            let w = &mut joint.widths[vertical as usize];
                            *w = w.max(winner.width);
                        }
                        lines.push(Line {
                            vertical,
                            start,
                            end,
                            stroke: winner,
                            extend: [0.0; 2],
                        });
                    }
                }
                if entering {
                    if active[owner].replace(index).is_some() {
                        return None;
                    }
                } else if active[owner].take() != Some(index) {
                    return None;
                }
                previous = at;
            }
        }
        // Trim weaker strokes before crossing a double border, so its gap
        // reveals the backgrounds on each side of the grid line.
        for line in &mut lines {
            for (i, point) in [line.start, line.end].into_iter().enumerate() {
                let joint = &joints[&point];
                let half = joint.widths[(!line.vertical) as usize] * 0.5;
                line.extend[i] = if line.stroke.wins(joint.winner) {
                    half
                } else {
                    -half
                };
            }
        }
        lines.sort_unstable_by_key(|line| (line.start.1, line.start.0, line.vertical));
        let edges = |[top, right, bottom, left]: [f32; 4]| Edges {
            top,
            right,
            bottom,
            left,
        };
        #[cfg(feature = "paint")]
        if row_rules {
            self.rows.extend(rows.iter().map(|&(row, _)| row));
        }
        self.cells
            .extend(placed.iter().zip(used).map(|(p, w)| (p.0, edges(w))));
        self.tables.insert(
            id,
            Table {
                outer: edges(outer),
                cells: placed.to_vec(),
                lines,
                full_height_lines: 0,
                x: vec![0.0; columns + 1],
                y: vec![f32::NEG_INFINITY; rows.len() + 1],
                max_rows,
                max_width,
            },
        );
        Some(())
    }

    pub fn finish(&mut self, rects: &HashMap<NodeId, Rect>) {
        // Reuse the final rounded grid coordinates for every adjoining cell.
        for table in self.tables.values_mut() {
            for &(cell, r, c, rs, cs) in &table.cells {
                if let Some(rect) = rects.get(&cell) {
                    table.x[c] = rect.x;
                    table.x[c + cs] = rect.x + rect.width;
                    table.y[r] = rect.y;
                    table.y[r + rs] = rect.y + rect.height;
                }
            }
            // A whole row may be covered by spans with no track boundary.
            for i in 1..table.y.len() {
                table.y[i] = table.y[i].max(table.y[i - 1]);
            }
        }
    }
}

#[cfg(feature = "paint")]
impl Table {
    pub fn paint(
        &self,
        pixmap: &mut tiny_skia::Pixmap,
        layout: &crate::DomLayout,
        (dx, dy): (f32, f32),
        mask: Option<&tiny_skia::Mask>,
        scale: f32,
    ) {
        use tiny_skia::{Color, Paint, Transform};
        let top = -dy - self.max_width;
        let bottom = pixmap.height() as f32 / scale - dy + self.max_width;
        let first = self
            .y
            .partition_point(|&v| v < top)
            .saturating_sub(self.max_rows);
        let last = self.y.partition_point(|&v| v <= bottom);
        let mut fill = |x: f32, y: f32, w: f32, h: f32, color: [u8; 4]| {
            let Some(rect) = tiny_skia::Rect::from_xywh(x + dx, y + dy, w, h) else {
                return;
            };
            let mut paint = Paint::default();
            paint.anti_alias = false;
            paint.set_color(Color::from_rgba8(color[0], color[1], color[2], color[3]));
            pixmap.fill_rect(rect, &paint, Transform::from_scale(scale, scale), mask);
        };
        // First paint both backgrounds up to the shared center. Foreground
        // content stays in the normal per-element traversal.
        let start = self.cells.partition_point(|p| p.1 < first);
        for &(id, r, c, rs, cs) in &self.cells[start..] {
            if r >= last {
                break;
            }
            if let Some(bg) = layout.styles.get(&id).and_then(|s| s.background_color) {
                fill(
                    self.x[c],
                    self.y[r],
                    self.x[c + cs] - self.x[c],
                    self.y[r + rs] - self.y[r],
                    bg,
                );
            }
        }
        let (columns, rows) = self.lines.split_at(self.full_height_lines);
        let start = rows.partition_point(|l| l.start.1 < first);
        for line in columns.iter().chain(&rows[start..]) {
            if line.start.1 >= last {
                break;
            }
            let (x, y) = (self.x[line.start.0], self.y[line.start.1]);
            let s = line.stroke;
            let width = s.width;
            let stripe = if s.double {
                (width / 3.0).round()
            } else {
                width
            };
            let [before, after] = line.extend;
            let mut draw = |offset: f32| {
                if line.vertical {
                    let len = self.y[line.end.1] - y + before + after;
                    fill(x - width * 0.5 + offset, y - before, stripe, len, s.color);
                } else {
                    let len = self.x[line.end.0] - x + before + after;
                    fill(x - before, y - width * 0.5 + offset, len, stripe, s.color);
                }
            };
            draw(0.0);
            if s.double {
                draw(width - stripe);
            }
        }
    }
}

#[cfg(all(test, feature = "paint"))]
mod tests {
    use crate::{layout_dom, paint_dom, prepare_dom, RenderResourceCache};
    use obscura_dom::tree_sink::parse_html;

    #[test]
    fn collapsed_double_edge_shares_geometry_and_backgrounds() {
        let tree = parse_html(
            r#"<style>
            body{margin:0}table{border-collapse:collapse}
            td{padding:0;width:24px;height:12px;border:4px solid blue;background:lime}
            #b{border:6px double red;background:yellow}
        </style><table id=t><tr><td id=a></td><td id=b></td></tr></table>"#,
        );
        let id = |s| tree.get_element_by_id(s).unwrap();
        let view = (120.0, 80.0);
        let mut resources = RenderResourceCache::default();
        let render = prepare_dom(&tree, view, None, &mut resources).unwrap();
        let rect = |s| render.layout().rects[&id(s)];
        assert_eq!((rect("t").width, rect("t").height), (64.0, 24.0));
        assert_eq!(rect("a").x + rect("a").width, rect("b").x);
        assert_eq!(rect("b").x, 31.0);
        assert_eq!(
            render.computed_style(id("a")).unwrap()["border-right-width"],
            "4px"
        );
        assert_eq!(
            render.computed_style(id("b")).unwrap()["border-left-width"],
            "6px"
        );
        assert_eq!(render.computed_style(id("a")).unwrap()["width"], "24px");

        let image = paint_dom(&tree, view, None).unwrap();
        let pixel = |x| {
            let p = image.pixel(x, 10).unwrap();
            [p.red(), p.green(), p.blue()]
        };
        for x in [28, 29, 32, 33] {
            assert_eq!(pixel(x), [255, 0, 0]);
        }
        assert_eq!(pixel(30), [0, 255, 0]);
        assert_eq!(pixel(31), [255, 255, 0]);
    }

    #[test]
    fn collapsed_spans_split_at_junctions_and_preserve_ties() {
        let tree = parse_html(
            r#"<style>
            body{margin:0}table{border-collapse:collapse}
            td{padding:0;width:18px;height:16px;border:4px solid blue;background:lime}
            #top{border-left-color:red}#lower{border-left:8px solid red}
        </style><table><tr><td id=span rowspan=2></td><td id=top></td></tr>
            <tr><td id=lower></td></tr><tr><td colspan=2 id=last></td></tr></table>"#,
        );
        let view = (120.0, 100.0);
        let layout = layout_dom(&tree, view);
        let id = |s| tree.get_element_by_id(s).unwrap();
        assert_eq!(layout.collapsed.cells[&id("span")].right, 4.0);
        assert_eq!(layout.collapsed.cells[&id("top")].left, 2.0);
        let image = paint_dom(&tree, view, None).unwrap();
        let x = layout.rects[&id("top")].x as u32;
        let y = layout.rects[&id("lower")].y as u32;
        assert_eq!(image.pixel(x, y - 8).unwrap().blue(), 255);
        assert_eq!(image.pixel(x, y + 8).unwrap().red(), 255);
        assert_eq!(image.pixel(10, y).unwrap().green(), 255);
        let last = layout.rects[&id("last")];
        assert_eq!(image.pixel(x, last.y as u32 + 8).unwrap().green(), 255);
    }

    #[test]
    fn uniform_grid_keeps_full_height_strokes_when_scrolled() {
        let rows = "<tr><td></td><td></td><td></td></tr>".repeat(30);
        let tree = parse_html(&format!(
            "<style>
            body{{margin:0}} table{{border-collapse:collapse}}
            td{{border:3px solid red; padding:0; width:20px; height:10px; background:lime}}
        </style><table id=t>{rows}</table>"
        ));
        let view = (100.0, 60.0);
        let layout = layout_dom(&tree, view);
        let table = &layout.collapsed.tables[&tree.get_element_by_id("t").unwrap()];
        assert_eq!(table.full_height_lines, 4);
        assert_eq!(table.lines.len(), 4 + 31);
        let full = paint_dom(&tree, (view.0, 420.0), None).unwrap();
        let crop = crate::paint_dom_scrolled(&tree, view, None, (0.0, 157.0)).unwrap();
        assert_eq!(crop.pixel(table.x[1] as u32, 7).unwrap().red(), 255);
        assert_eq!(crop.pixel(10, 7).unwrap().green(), 255);
        for y in 0..60 {
            for x in 0..100 {
                assert_eq!(crop.pixel(x, y), full.pixel(x, y + 157), "pixel {x}, {y}");
            }
        }
    }

    #[test]
    fn measured_text_cells_count_borders_at_the_used_width() {
        for (model, row_height, table_height) in [
            ("separate", 30.0, 60.0),
            ("collapse", 27.0, 57.0),
        ] {
            let tree = parse_html(&format!(
                "<!doctype html><style>body{{margin:0}}table{{border-collapse:{model};border-spacing:0}}
                 td{{font:16px/20px Arial;padding:2px;border:3px solid blue}}</style>
                 <table id=t><tr><td id=a>A</td></tr><tr><td id=b>B</td></tr></table>"
            ));
            let layout = layout_dom(&tree, (160.0, 120.0));
            let rect = |id: &str| layout.rects[&tree.get_element_by_id(id).unwrap()];
            assert_eq!(rect("a").height, row_height, "{model}");
            assert_eq!(rect("b").y - rect("a").y, row_height, "{model}");
            assert_eq!(rect("t").height, table_height, "{model}");
        }
    }

    #[test]
    fn horizontal_row_rule_contributes_to_both_cells_and_paints_once() {
        let tree = parse_html(
            r#"<!doctype html><style>
            body{margin:0}table{width:100px;border-collapse:collapse}
            caption{height:10px}tr{border-bottom:6px double red}
            th,td{font:16px/20px Arial;padding:2px;background:lime}
            td{border:4px solid blue}
            </style><table id=t><caption></caption>
            <thead><tr><th id=a>A</th></tr></thead>
            <tbody><tr><td id=b>B</td></tr></tbody></table>"#,
        );
        let view = (160.0, 100.0);
        let layout = layout_dom(&tree, view);
        let id = |s| tree.get_element_by_id(s).unwrap();
        let a = layout.rects[&id("a")];
        let b = layout.rects[&id("b")];
        assert_eq!((a.y, a.height, b.y, b.height), (10.0, 27.0, 37.0, 30.0));
        assert_eq!(layout.rects[&id("t")].height, 70.0);
        assert_eq!(layout.collapsed.cells[&id("a")].bottom, 3.0);
        assert_eq!(layout.collapsed.cells[&id("b")].top, 3.0);
        let image = paint_dom(&tree, view, None).unwrap();
        let pixel = |y| {
            let p = image.pixel(75, y).unwrap();
            [p.red(), p.green(), p.blue()]
        };
        for y in [34, 35, 38, 39] {
            assert_eq!(pixel(y), [255, 0, 0]);
        }
        for y in [33, 36, 37, 40] {
            assert_eq!(pixel(y), [0, 255, 0]);
        }
    }

    #[test]
    fn cell_wins_equal_row_rule_and_spans_keep_the_fallback() {
        let tree = parse_html(
            "<!doctype html><style>body{margin:0}table{border-collapse:collapse}
             tr{border-bottom:4px solid red}td{width:30px;height:16px;padding:0}
             #a{border-bottom:4px solid blue}</style>
             <table><tr><td id=a></td></tr><tr><td id=b></td></tr></table>
             <table id=span><tr><td rowspan=2></td><td></td></tr><tr><td></td></tr></table>",
        );
        let view = (160.0, 120.0);
        let layout = layout_dom(&tree, view);
        let id = |s| tree.get_element_by_id(s).unwrap();
        let y = layout.rects[&id("b")].y as u32;
        let image = paint_dom(&tree, view, None).unwrap();
        assert_eq!(image.pixel(10, y).unwrap().blue(), 255);
        assert_eq!(image.pixel(10, y).unwrap().red(), 0);
        assert!(!layout.collapsed.tables.contains_key(&id("span")));
    }

    #[test]
    fn unsupported_border_contenders_fall_back_as_a_table() {
        for extra in [
            "table{border-collapse:separate}",
            "td+td{border-left:hidden}",
            "td+td{border-style:dashed}",
            "td+td{transform:translateX(1px)}",
            "tr{border:4px solid}",
            "table{direction:rtl}",
            "td+td{background:linear-gradient(red,blue)}",
        ] {
            let tree = parse_html(&format!("<style>table{{border-collapse:collapse}}td{{border:2px solid}}{extra}</style><table><tr><td></td><td></td></tr></table>"));
            let layout = layout_dom(&tree, (160.0, 80.0));
            assert!(layout.collapsed.cells.is_empty(), "{extra}");
            assert!(layout.collapsed.tables.is_empty(), "{extra}");
        }
    }
}
