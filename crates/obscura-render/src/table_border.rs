//! Shared cell and table borders for the collapsed grid.
use std::collections::{BTreeMap, HashMap};

use obscura_dom::tree::NodeId;

use crate::{BorderStyle, Edges, LayoutStyle, Rect};

#[derive(Clone, Copy)]
struct Border {
    width: f32,
    style: BorderStyle,
    color: [u8; 4],
}

impl Border {
    fn new(style: &LayoutStyle, side: usize) -> Self {
        Self {
            width: style.border_model.used_widths().as_array()[side],
            style: style.border_model.styles.as_array()[side],
            color: style.border_model.colors.as_array()[side]
                .unwrap_or(style.color.unwrap_or([0, 0, 0, 255])),
        }
    }

    fn rank(self) -> (bool, u32, u8) {
        let rank = match self.style {
            BorderStyle::Double => 8,
            BorderStyle::Solid => 7,
            BorderStyle::Dashed => 6,
            BorderStyle::Dotted => 5,
            BorderStyle::Ridge => 4,
            BorderStyle::Outset => 3,
            BorderStyle::Groove => 2,
            BorderStyle::Inset => 1,
            _ => 0,
        };
        (
            self.style == BorderStyle::Hidden,
            self.width.to_bits(),
            rank,
        )
    }
}

struct Side {
    cell: Option<NodeId>,
    side: usize,
    start: usize,
    end: usize,
    border: Border,
}

struct Segment {
    horizontal: bool,
    line: usize,
    start: usize,
    end: usize,
    border: Border,
}

pub(crate) struct CollapsedTableBorders {
    pub widths: HashMap<NodeId, Edges>,
    segments: Vec<Segment>,
    rtl: bool,
}

pub(crate) struct PaintedTableBorder {
    pub rect: Rect,
    pub horizontal: bool,
    pub width: f32,
    pub style: BorderStyle,
    pub color: [u8; 4],
}

pub(crate) fn resolve(
    table: NodeId,
    styles: &HashMap<NodeId, LayoutStyle>,
    cells: &[(NodeId, usize, usize, usize, usize)],
    rows: usize,
    columns: usize,
) -> Option<CollapsedTableBorders> {
    let table_style = styles.get(&table)?;
    let has_border = |style: &LayoutStyle| {
        style
            .border_model
            .used_widths()
            .as_array()
            .iter()
            .any(|&width| width > 0.0)
    };
    if !has_border(table_style)
        && !cells
            .iter()
            .any(|(node, ..)| styles.get(node).is_some_and(has_border))
    {
        return None;
    }
    let rtl = table_style.direction == Some(taffy::Direction::Rtl);
    let inline_start = if rtl { 1 } else { 3 };
    let inline_end = if rtl { 3 } else { 1 };
    let mut lines: BTreeMap<(bool, usize), Vec<Side>> = BTreeMap::new();
    for &(cell, row, column, row_span, column_span) in cells {
        let style = styles.get(&cell)?;
        let bottom = row + row_span;
        let end = (column + column_span).min(columns);
        for (horizontal, line, side, start, end) in [
            (true, row, 0, column, end),
            (true, bottom, 2, column, end),
            (false, column, inline_start, row, bottom),
            (false, end, inline_end, row, bottom),
        ] {
            lines.entry((horizontal, line)).or_default().push(Side {
                cell: Some(cell),
                side,
                start,
                end,
                border: Border::new(style, side),
            });
        }
    }
    for (horizontal, line, side, end) in [
        (true, 0, 0, columns),
        (true, rows, 2, columns),
        (false, 0, inline_start, rows),
        (false, columns, inline_end, rows),
    ] {
        lines.entry((horizontal, line)).or_default().push(Side {
            cell: None,
            side,
            start: 0,
            end,
            border: Border::new(table_style, side),
        });
    }

    let mut widths: HashMap<NodeId, [f32; 4]> =
        cells.iter().map(|(node, ..)| (*node, [0.0; 4])).collect();
    widths.insert(table, [0.0; 4]);
    let mut segments: Vec<Segment> = Vec::new();
    for ((horizontal, line), sides) in lines {
        let mut events = Vec::with_capacity(sides.len() * 2);
        for (index, side) in sides.iter().enumerate() {
            if side.start < side.end {
                events.push((side.start, true, index));
                events.push((side.end, false, index));
            }
        }
        // End events precede starts at the same track. At most two cells and
        // the perimeter table edge can meet along a nonempty interval.
        events.sort_unstable();
        let mut active = Vec::with_capacity(3);
        let mut start = 0;
        for (end, begins, index) in events {
            if start < end && !active.is_empty() {
                let winner = active.iter().copied().max_by_key(|&index: &usize| {
                    let side = &sides[index];
                    (
                        side.border.rank(),
                        side.cell.is_some(),
                        std::cmp::Reverse(index),
                    )
                })?;
                let border = sides[winner].border;
                if border.width > 0.0 {
                    for &index in &active {
                        let side = &sides[index];
                        let width = &mut widths.get_mut(&side.cell.unwrap_or(table))?[side.side];
                        *width = width.max(border.width / 2.0);
                    }
                    if let Some(previous) = segments.last_mut().filter(|previous| {
                        previous.horizontal == horizontal
                            && previous.line == line
                            && previous.end == start
                            && previous.border.rank() == border.rank()
                            && previous.border.color == border.color
                    }) {
                        previous.end = end;
                    } else {
                        segments.push(Segment {
                            horizontal,
                            line,
                            start,
                            end,
                            border,
                        });
                    }
                }
            }
            if begins {
                active.push(index);
                if active.len() > 3 {
                    return None;
                }
            } else {
                active.retain(|&active_index| active_index != index);
            }
            start = end;
        }
    }
    // At an intersection, a wider stroke can cover a thinner one.
    segments.sort_by_key(|segment| segment.border.rank());
    let widths = widths
        .into_iter()
        .map(|(node, [top, right, bottom, left])| {
            (
                node,
                Edges {
                    top,
                    right,
                    bottom,
                    left,
                },
            )
        })
        .collect();
    Some(CollapsedTableBorders {
        widths,
        segments,
        rtl,
    })
}

impl CollapsedTableBorders {
    pub fn paint_rects(
        &self,
        table: Rect,
        rows: &[f32],
        columns: &[f32],
        grid_end: (f32, f32),
    ) -> Vec<PaintedTableBorder> {
        let boundaries = |sizes: &[f32], end: f32| {
            let start = end - sizes.iter().sum::<f32>();
            std::iter::once(start)
                .chain(sizes.iter().scan(start, |offset, size| {
                    *offset += *size;
                    Some(*offset)
                }))
                .collect::<Vec<_>>()
        };
        let mut xs = boundaries(columns, table.x + grid_end.0);
        if self.rtl {
            // Taffy reports the sizes in physical left-to-right order.
            xs.reverse();
        }
        let ys = boundaries(rows, table.y + grid_end.1);
        self.segments
            .iter()
            .filter_map(|edge| {
                let half = edge.border.width / 2.0;
                let rect = if edge.horizontal {
                    let a = *xs.get(edge.start)?;
                    let b = *xs.get(edge.end)?;
                    let y = *ys.get(edge.line)?;
                    let (mut left, mut right) = (a.min(b), a.max(b));
                    if edge.line == 0 || edge.line == rows.len() {
                        // Cover the outer corner up to the table's border box.
                        if left == xs[0].min(xs[columns.len()]) {
                            left = table.x;
                        }
                        if right == xs[0].max(xs[columns.len()]) {
                            right = table.x + table.width;
                        }
                    }
                    Rect {
                        x: left,
                        y: y - half,
                        width: right - left,
                        height: edge.border.width,
                    }
                } else {
                    let x = *xs.get(edge.line)?;
                    let y = *ys.get(edge.start)?;
                    let bottom = *ys.get(edge.end)?;
                    Rect {
                        x: x - half,
                        y,
                        width: edge.border.width,
                        height: bottom - y,
                    }
                };
                Some(PaintedTableBorder {
                    rect,
                    horizontal: edge.horizontal,
                    width: edge.border.width,
                    style: edge.border.style,
                    color: edge.border.color,
                })
            })
            .collect()
    }
}
