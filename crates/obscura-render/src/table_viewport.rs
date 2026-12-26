//! Cold viewport captures and scrollable dimensions for long text tables.
//!
//! Keep the partial layout isolated from live geometry and retained caches.
//! Validate every row, including omitted rows. A plain single-column capture
//! needs only the visible prefix: if it fits, widening a start-aligned column
//! cannot move its text. Other captures and document measurements retain
//! representative cells from the suffix so every track's maximum is seen.
use crate::{
    paint_prepared_with_scroll_and_surface_color, prepare_dom, Pixmap, PreparedRender,
    RenderResourceCache,
};
use obscura_dom::{DomTree, NodeData, NodeId};
use std::collections::HashSet;

// Bound the extra layout work when a table has little repetition. The full
// table builder caps layout at 10,000 rows; never extrapolate past that cap.
const MAX_COLUMNS: usize = 16;
const MAX_EXTRA_ROWS: usize = 192;
const MAX_ROWS: usize = 10_000;

// Paint-only rules may depend on a row's original position from the start
// of its group. They cannot depend on later siblings, counts or descendants.
// The stylesheet is still parsed, cascaded and painted by the normal engine.
fn prefix_stable_selector(selector: &str) -> bool {
    let simple = |text: &str| {
        text.bytes().all(|c| {
            c.is_ascii_alphanumeric()
                || c.is_ascii_whitespace()
                || matches!(c, b'#' | b'.' | b'-' | b'_' | b'>')
        })
    };
    let mut parts = selector.split(':');
    if !simple(parts.next().unwrap_or_default()) {
        return false;
    }
    parts.all(|part| {
        if let Some(rest) = part.strip_prefix("first-child") {
            return simple(rest);
        }
        let Some((index, rest)) = part
            .strip_prefix("nth-child(")
            .and_then(|arg| arg.split_once(')'))
        else {
            return false;
        };
        let index = index.trim();
        (matches!(index, "odd" | "even") || index.parse::<u16>().is_ok()) && simple(rest)
    })
}

// Fractional spacing or padding could round differently in each row. Keep
// the row pitch integral, and small enough that the total grid height
// stays exactly representable in f32 even at the row limit.
fn pixel_lengths(value: &str, max_count: usize) -> bool {
    let mut count = 0;
    for token in value.split_ascii_whitespace() {
        count += 1;
        if count > max_count
            || !(token == "0"
                || token
                    .strip_suffix("px")
                    .and_then(|n| n.parse::<u16>().ok())
                    .is_some_and(|n| n <= 256))
        {
            return false;
        }
    }
    count != 0
}

// Every supported cell has the same ancestry of element types. Geometry
// cannot depend on an individual row or cell's index, ID or class.
fn uniform_cell_selector(selector: &str) -> bool {
    let mut parts = selector
        .split(|c: char| c == '>' || c.is_ascii_whitespace())
        .filter(|part| !part.is_empty());
    parts.next_back() == Some("td")
        && parts.all(|part| matches!(part, "html" | "body" | "table" | "tbody" | "tr"))
}

fn eligible_declaration(selector: &str, decl: &str) -> bool {
    let Some((name, value)) = decl.split_once(':') else {
        return false;
    };
    let value = value.trim();
    match name.trim() {
        "color" | "background" | "background-color" => {
            if let Some(hex) = value.strip_prefix('#') {
                matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
            } else {
                !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphabetic())
            }
        }
        // Width representatives use text alone. Only uniform
        // geometry is safe, never a class or stripe-dependent inset.
        "border-spacing" if selector == "table" => pixel_lengths(value, 2),
        "border-collapse" if selector == "table" => matches!(value, "collapse" | "separate"),
        "padding" if uniform_cell_selector(selector) => pixel_lengths(value, 4),
        "padding-top" | "padding-right" | "padding-bottom" | "padding-left"
            if uniform_cell_selector(selector) =>
        {
            pixel_lengths(value, 1)
        }
        _ => false,
    }
}

fn eligible_stylesheet(css: &str) -> bool {
    // No at-rules (including media/container conditions), escapes, strings
    // or nesting. Reject them before the unconditional rule parser can drop
    // context. Only solid colors are eligible, never URLs or gradients.
    if css.len() > 16_384 || !css.is_ascii() || css.contains(['@', '\\', '\'', '"']) {
        return false;
    }
    let mut in_rule = false;
    for c in css.bytes() {
        match c {
            b'{' if !in_rule => in_rule = true,
            b'}' if in_rule => in_rule = false,
            b'{' | b'}' => return false,
            _ => {}
        }
    }
    if in_rule {
        return false;
    }
    crate::css::parse_stylesheet(css)
        .iter()
        .all(|(selectors, declarations)| {
            selectors.split(',').map(str::trim).all(|selector| {
                prefix_stable_selector(selector)
                    && declarations
                        .split(';')
                        .map(str::trim)
                        .filter(|d| !d.is_empty())
                        .all(|decl| eligible_declaration(selector, decl))
            })
        })
}

struct Prefix {
    tree: DomTree,
    limit: usize,
    rows: usize,
    table: Option<NodeId>,
    tbody: Option<NodeId>,
    columns: usize,
    measure_columns: bool,
    first_cells: Vec<NodeId>,
    seen: Vec<HashSet<Vec<u8>>>,
    key: Vec<u8>,
}

impl Prefix {
    // Every cell in the supported grammar uses the same regular bundled
    // Liberation Sans face. Its decimal digits have equal advances and no
    // kerning with printable ASCII. Keep every other byte exact, including
    // spaces. The key selects rows; actual widths come from normal layout.
    fn needs_representative(&mut self, tree: &DomTree, row: NodeId) -> Option<bool> {
        if !self.measure_columns && self.columns == 1 {
            return Some(false);
        }
        if self.rows > MAX_ROWS {
            return None;
        }
        let mut next = tree.borrow_node(row)?.first_child;
        let mut column = 0;
        let mut keep = false;
        while let Some(id) = next {
            let cell = tree.borrow_node(id)?;
            next = cell.next_sibling;
            if !cell.is_element() {
                continue;
            }
            // Multiple text runs can have different shaping boundaries.
            let text = tree.borrow_node(cell.first_child?)?;
            let NodeData::Text { contents } = &text.data else { return None };
            if text.next_sibling.is_some() || contents.len() > 256 || contents.trim().is_empty() {
                return None;
            }
            self.key.clear();
            for byte in contents.bytes() {
                self.key.push(match byte {
                    b'0'..=b'9' => b'0',
                    b' '..=b'~' => byte,
                    _ => return None,
                });
            }
            let keys = self.seen.get_mut(column)?;
            if !keys.contains(self.key.as_slice()) {
                keys.insert(self.key.clone());
                keep = true;
            }
            column += 1;
        }
        if keep && self.first_cells.len() >= self.limit + MAX_EXTRA_ROWS {
            return None;
        }
        Some(keep)
    }

    // The whitelist bounds recursion to document/html/body/table/tbody/tr/td.
    fn visit(&mut self, src: &DomTree, parent: NodeId, target: Option<NodeId>) -> Option<()> {
        let node = src.borrow_node(parent)?;
        let tag = node.as_element().map_or("", |n| n.local.as_ref());
        let mut next = node.first_child;
        let mut cells = 0;
        while let Some(id) = next {
            let item = src.borrow_node(id)?;
            next = item.next_sibling;
            let (name, attrs) = match &item.data {
                NodeData::Doctype { .. } | NodeData::Comment { .. } => continue,
                NodeData::Text { contents } => {
                    match tag {
                        "script" | "title" => {}
                        "style" => {
                            let copy = target?;
                            self.tree.append_child(copy, self.tree.new_node(item.data.clone()));
                        }
                        "td" if contents.is_ascii() => {
                            if let Some(copy) = target {
                                self.tree
                                    .append_child(copy, self.tree.new_node(item.data.clone()));
                            }
                        }
                        _ if contents
                            .bytes()
                            .all(|b| matches!(b, b' ' | b'\n' | b'\r' | b'\t' | 12)) => {}
                        _ => return None,
                    }
                    continue;
                }
                NodeData::Element { name, attrs, .. } => (name, attrs),
                _ => return None,
            };
            let local = name.local.as_ref();
            if name.ns.as_ref() != "http://www.w3.org/1999/xhtml"
                || !attrs.iter().all(|attr| {
                    let key = attr.name.local.as_ref();
                    attr.name.ns.as_ref().is_empty()
                        && (matches!(key, "id" | "class")
                            || key.starts_with("data-")
                            || (local == "html" && key == "lang")
                            || (local == "meta" && key == "charset"))
                })
            {
                return None;
            }
            let mut copy_to = target.filter(|_| self.rows <= self.limit || tag == "tr");
            match (tag, local) {
                ("", "html")
                | ("html", "head" | "body")
                | ("head", "meta" | "title")
                | ("head" | "body", "script")
                | ("table", "tbody") => {}
                ("head" | "body", "style") => {
                    // CSSOM edits can replace the sheet without changing
                    // its text or the external sheet generation.
                    if src.has_cssom_stylesheet(id) {
                        return None;
                    }
                    // A body sheet can follow the omitted rows and still
                    // affect the first row. Keep it in document order.
                    copy_to = Some(target?);
                }
                ("body", "table") if self.table.is_none() => {}
                ("tbody", "tr") => {
                    self.rows += 1;
                    if self.rows > self.limit {
                        copy_to = if self.needs_representative(src, id)? {
                            // All groups have identical UA styles. Keep new
                            // samples after the prefix even across groups.
                            self.tbody
                        } else {
                            None
                        };
                    }
                }
                ("tr", "td") => {
                    cells += 1;
                    if cells > MAX_COLUMNS {
                        return None;
                    }
                }
                _ => return None,
            }
            let copy = copy_to.map(|parent| {
                let new_id = self.tree.new_node(item.data.clone());
                self.tree.append_child(parent, new_id);
                match local {
                    "table" => self.table = Some(new_id),
                    "tbody" => self.tbody = Some(new_id),
                    "td" if cells == 1 => self.first_cells.push(new_id),
                    _ => {}
                }
                new_id
            });
            self.visit(src, id, copy)?;
            if local == "style" && !eligible_stylesheet(&src.text_content(id)) {
                return None;
            }
        }
        if tag == "tr" {
            if self.rows == 1 {
                self.columns = cells;
                self.seen.resize_with(cells, HashSet::new);
            }
            if cells == 0 || cells != self.columns {
                return None;
            }
        }
        Some(())
    }
}

fn prepare_table(
    tree: &DomTree,
    viewport: (f32, f32),
    metrics: bool,
) -> Option<(Prefix, PreparedRender, RenderResourceCache)> {
    // A row normally occupies more than a default 16px em. The estimate
    // only bounds work. Measured coverage below decides eligibility.
    if !viewport.0.is_finite()
        || viewport.0 <= 0.0
        || viewport.0.fract() != 0.0
        || !viewport.1.is_finite()
        || viewport.1 <= 0.0
        || viewport.1 > 16384.0
    {
        return None;
    }
    let limit = (viewport.1 / 16.0).ceil() as usize + 8;
    if tree.len() < 6 * limit
        || tree.has_shadow_roots()
        || tree.is_quirks()
        || tree.external_stylesheet_generation() != 0
        || tree.focused_node().is_some()
        || !tree.may_contain_element_named(&"table".into())
    {
        return None;
    }
    let mut prefix = Prefix {
        tree: DomTree::new(),
        limit,
        rows: 0,
        table: None,
        tbody: None,
        columns: 0,
        // A background can reveal a late increase in width even if the
        // table has only one column. Check for sheets before visiting rows.
        measure_columns: metrics || tree.may_contain_element_named(&"style".into()),
        first_cells: Vec::new(),
        seen: Vec::new(),
        key: Vec::new(),
    };
    prefix.visit(tree, tree.document(), Some(prefix.tree.document()))?;
    // Avoid a second full layout when nearly every suffix row is distinct.
    if prefix.rows < 2 * limit || prefix.first_cells.len() * 4 > prefix.rows * 3 {
        return None;
    }
    let mut resources = RenderResourceCache::default();
    resources.set_sync_loading_enabled(false);
    let prepared = prepare_dom(&prefix.tree, viewport, None, &mut resources)?;
    let bounds = prepared.document_rect(prefix.table?)?;
    // Reject constrained columns and leave four ems below the viewport for
    // overhang. Empty or unexpectedly short rows fail the coverage check.
    if bounds.width + 2.0 * bounds.x >= viewport.0
        || prepared.document_rect(*prefix.first_cells.get(limit - 1)?)?.y < viewport.1 + 64.0
    {
        return None;
    }
    if (prefix.columns > 1 || prefix.measure_columns) && crate::inline::uses_custom_font_directories() {
        return None;
    }
    Some((prefix, prepared, resources))
}

/// Return full scrollable document dimensions including viewport minima.
/// Callers must exclude author animation overrides, dynamic fonts and print.
pub fn try_table_document_size(tree: &DomTree, viewport: (f32, f32)) -> Option<(f32, f32)> {
    let (prefix, prepared, _) = prepare_table(tree, viewport, true)?;
    let mut cells = prefix.first_cells.iter().copied();
    let first = prepared.document_rect(cells.next()?)?;
    let step = prepared.document_rect(cells.next()?)?.y - first.y;
    // The measured content extent includes the body's margins and both outer
    // spacing bands. Only add the missing row pitches. Require a uniform
    // integral pitch to exclude rounding accumulation and variable rows.
    if step <= 0.0 || step.fract() != 0.0 {
        return None;
    }
    for (index, &id) in prefix.first_cells.iter().enumerate() {
        let rect = prepared.document_rect(id)?;
        if rect.height != first.height || rect.y != first.y + step * index as f32 {
            return None;
        }
    }
    let (width, height) = prepared.content_size();
    let omitted = prefix.rows.checked_sub(prefix.first_cells.len())?;
    Some((width, height + omitted as f32 * step))
}

/// Try a first-screen capture. The caller must exclude Web Animations,
/// dynamic fonts, non-screen media and scrolled or region captures.
pub fn try_paint_table_viewport(
    tree: &DomTree,
    viewport: (f32, f32),
    surface_color: [u8; 4],
) -> Option<Pixmap> {
    let (prefix, mut prepared, mut resources) = prepare_table(tree, viewport, false)?;
    let scroll = prepared.resolve_scroll_state(&prefix.tree, (0.0, 0.0), &Default::default());
    paint_prepared_with_scroll_and_surface_color(
        &prefix.tree,
        &mut prepared,
        &mut resources,
        &scroll,
        surface_color,
    )
}

#[cfg(test)]
mod tests {
    use crate::inline::TextEngine;

    #[test]
    fn table_viewport_digit_keys_preserve_unrounded_ascii_advances() {
        // A font or shaping change that introduces proportional figures or
        // kerning against digits invalidates the representative-row key.
        let mut engine = TextEngine::new();
        let style = crate::style::ua_style("td");
        let mut width = |text: &str| {
            let idx = engine.push_generated_text(text, &style).unwrap();
            engine.measure_word(idx)
        };
        for c in ' '..='~' {
            let before = width(&format!("0{c}"));
            let after = width(&format!("{c}0"));
            for digit in '1'..='9' {
                assert_eq!(width(&format!("{digit}{c}")), before, "{digit}{c}");
                assert_eq!(width(&format!("{c}{digit}")), after, "{c}{digit}");
            }
        }
    }
}
