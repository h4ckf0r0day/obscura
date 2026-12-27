//! Viewport-only layout for long runs of identical, fixed-height text blocks.
//!
//! Build a temporary DOM with a measured guard row below the fold. Never
//! retain this layout for scrolling, hit testing, geometry or full-page paint.
//! Removing the suffix must neither change earlier styles nor move earlier
//! boxes. Reject cases outside simple normal flow, including changes to the
//! structure or styling of even the very last omitted row.
use crate::{prepare_dom, Dimension, Display, Pixmap, PreparedRender, RenderResourceCache};
use obscura_dom::{DomTree, NodeData, NodeId};
use std::collections::HashSet;

// Only literal values. No functions, custom properties, escapes or comments.
// Nonnegative spacing keeps successive block origins moving down the page.
fn declarations(css: &str) -> bool {
    css.split(';')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .all(|d| {
            let Some((key, value)) = d.split_once(':') else {
                return false;
            };
            let value = value.trim();
            if value.is_empty()
                || !value.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || b.is_ascii_whitespace() || b"-,#.%".contains(&b)
                })
            {
                return false;
            }
            match key.trim() {
                "display" => matches!(value, "block" | "inline" | "inline-block"),
                "position" => matches!(value, "absolute" | "relative" | "static"),
                "background" | "background-color" | "color" => value
                    .trim_start_matches('#')
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric()),
                "margin" | "margin-left" | "margin-right" | "margin-top" | "margin-bottom"
                | "padding" | "padding-left" | "padding-right" | "padding-top"
                | "padding-bottom" | "height" | "font-size" => {
                    super::table_viewport::pixel_lengths(value, 4)
                }
                "font" => value
                    .split_ascii_whitespace()
                    .next()
                    .is_some_and(|size| super::table_viewport::pixel_lengths(size, 1)),
                "width" | "font-family" | "font-weight" | "letter-spacing" | "box-sizing"
                | "border" | "border-top" | "border-bottom" | "border-left" | "border-right"
                | "left" | "top" | "right" | "bottom" | "float" => true,
                _ => false,
            }
        })
}

fn stylesheet(css: &str) -> bool {
    // No pseudo classes (including :last-child or :has), at-rules or nesting.
    css.len() <= 32_768
        && css.trim().split_terminator('}').all(|rule| {
            let Some((selectors, body)) = rule.split_once('{') else {
                return false;
            };
            selectors.bytes().all(|b| {
                b.is_ascii_alphanumeric() || b.is_ascii_whitespace() || b"*-_.,#>".contains(&b)
            }) && declarations(body)
        })
}

// Compare all element names, namespaces and attributes. Text can vary since
// these rows can neither resize a block container nor escape above their row.
fn same_row(
    tree: &DomTree,
    left: NodeId,
    right: NodeId,
    depth: u8,
    key: &mut Vec<u8>,
) -> Option<()> {
    let a = tree.borrow_node(left)?;
    let b = tree.borrow_node(right)?;
    if let (NodeData::Text { contents: x }, NodeData::Text { contents: y }) = (&a.data, &b.data) {
        // The embedded sans faces have tabular digits. Keep every other
        // character and text boundary exact, including whitespace.
        if x.len() > 256 || y.len() > 256 || key.len() > 1024 {
            return None;
        }
        for b in y.bytes() {
            key.push(match b {
                b'0'..=b'9' => b'0',
                b' '..=b'~' => b,
                _ => return None,
            });
        }
        key.push(0);
        return Some(());
    }
    let name = a.as_element()?;
    if depth > 3
        || name != b.as_element()?
        || a.attrs()? != b.attrs()?
        || !matches!(
            name.local.as_ref(),
            "div" | "span" | "strong" | "b" | "i" | "em" | "small"
        )
    {
        return None;
    }
    let (mut x, mut y) = (a.first_child, b.first_child);
    while let (Some(l), Some(r)) = (x, y) {
        same_row(tree, l, r, depth + 1, key)?;
        x = tree.borrow_node(l)?.next_sibling;
        y = tree.borrow_node(r)?.next_sibling;
    }
    (x.is_none() && y.is_none()).then_some(())
}

// Follow the last content child so no later boxes can shift when the tail
// disappears. Preserve any trailing script, sheet, whitespace and comments.
struct Tail {
    guard: NodeId,
    omit: HashSet<NodeId>,
}
fn guard_row(tree: &DomTree, keep: usize) -> Option<Tail> {
    let mut parent = tree.document();
    for _ in 0..12 {
        let mut children = tree.children(parent);
        while let Some(&id) = children.last() {
            let n = tree.borrow_node(id)?;
            match &n.data {
                NodeData::Comment { .. } => {}
                NodeData::Text { contents } if contents.trim().is_empty() => {}
                NodeData::Element { name, .. }
                    if matches!(name.local.as_ref(), "script" | "style") => {}
                _ => break,
            }
            children.pop();
        }
        let last = *children.last()?;
        let node = tree.borrow_node(last)?;
        let tag = node.as_element()?.local.as_ref();
        if !matches!(
            tag,
            "html" | "body" | "section" | "article" | "main" | "div"
        ) {
            return None;
        }
        if tag == "div" && children.len() >= 2 * keep {
            let count = children
                .iter()
                .rev()
                .take_while(|&&id| {
                    tree.borrow_node(id).is_some_and(|other| {
                        other.as_element() == node.as_element() && other.attrs() == node.attrs()
                    })
                })
                .count();
            if count >= 2 * keep {
                let end = children.len() - count + keep;
                let guard = children[end - 1];
                if count > 10_000 {
                    return None;
                }
                let mut omit = HashSet::new();
                let mut samples = HashSet::new();
                let mut key = Vec::new();
                for &id in &children[end - 1..] {
                    key.clear();
                    same_row(tree, guard, id, 0, &mut key)?;
                    if !samples.contains(&key) {
                        if samples.len() >= 64 {
                            return None;
                        }
                        samples.insert(key.clone());
                    } else if id != last {
                        omit.insert(id);
                    }
                }
                return (!omit.is_empty()).then_some(Tail { guard, omit });
            }
        }
        parent = last;
    }
    None
}

struct Prefix<'a> {
    src: &'a DomTree,
    dst: DomTree,
    tail: Tail,
    copied_guard: Option<NodeId>,
}

impl Prefix<'_> {
    fn copy_children(&mut self, parent: NodeId, target: NodeId, depth: u8) -> Option<()> {
        if depth > 24 {
            return None;
        }
        let mut next = self.src.borrow_node(parent)?.first_child;
        while let Some(id) = next {
            if self.dst.len() > 2048 {
                return None;
            }
            let node = self.src.borrow_node(id)?;
            next = node.next_sibling;
            if self.tail.omit.contains(&id) {
                continue;
            }
            match &node.data {
                NodeData::Doctype { .. } | NodeData::Comment { .. } | NodeData::Text { .. } => {}
                NodeData::Element { name, attrs, .. } => {
                    let tag = name.local.as_ref();
                    if name.ns.as_ref() != "http://www.w3.org/1999/xhtml"
                        || !matches!(
                            tag,
                            "html"
                                | "head"
                                | "meta"
                                | "title"
                                | "body"
                                | "script"
                                | "style"
                                | "header"
                                | "section"
                                | "article"
                                | "main"
                                | "div"
                                | "span"
                                | "strong"
                                | "b"
                                | "i"
                                | "em"
                                | "small"
                                | "p"
                                | "h1"
                                | "h2"
                                | "h3"
                        )
                        || !attrs.iter().all(|a| {
                            a.name.ns.as_ref().is_empty()
                                && match a.name.local.as_ref() {
                                    "id" | "class" => true,
                                    "style" => declarations(&a.value),
                                    "charset" => tag == "meta",
                                    "lang" => tag == "html",
                                    attr => attr.starts_with("data-"),
                                }
                        })
                    {
                        return None;
                    }
                    if tag == "style"
                        && (self.src.has_cssom_stylesheet(id)
                            || !stylesheet(&self.src.text_content(id)))
                    {
                        return None;
                    }
                }
                _ => return None,
            }
            let copy = self.dst.new_node(node.data.clone());
            self.dst.append_child(target, copy);
            if id == self.tail.guard {
                self.copied_guard = Some(copy);
            }
            if node.first_child.is_some() {
                self.copy_children(id, copy, depth + 1)?;
            }
        }
        Some(())
    }
}

fn measured_step(
    tree: &DomTree,
    prepared: &PreparedRender,
    guard: NodeId,
    height: f32,
) -> Option<f32> {
    let styles = &prepared.layout().styles;
    let rect = prepared.document_rect(guard)?;
    if rect.y < height + 512.0
        || rect.height < 1.0
        || rect.height.fract() != 0.0
        || rect.height > 1024.0
        || !matches!(styles.get(&guard)?.height, Dimension::Px(h) if h > 0.0)
    {
        return None;
    }
    // No shrink-to-fit ancestors whose intrinsic width can depend on text.
    let mut current = guard;
    let mut ancestors = HashSet::new();
    while current != tree.document() {
        let s = styles.get(&current)?;
        if (current != guard && s.height != Dimension::Auto)
            || s.display != Display::Block
            || s.is_inline_block
            || s.position.is_some()
            || s.float.is_some()
        {
            return None;
        }
        current = tree.borrow_node(current)?.parent?;
        ancestors.insert(current);
    }
    // Absolutely positioned decoration must have its own, definite
    // containing block. Its insets cannot refer to a changing ancestor.
    for (&id, s) in styles {
        if s.position == Some(taffy::Position::Absolute) {
            let p = styles.get(&tree.borrow_node(id)?.parent?)?;
            if p.position != Some(taffy::Position::Relative)
                || !matches!(p.height, Dimension::Px(_))
            {
                return None;
            }
        }
    }
    for id in std::iter::once(guard).chain(tree.descendants_iter(guard)) {
        if tree.borrow_node(id)?.is_element() {
            let s = styles.get(&id)?;
            if s.position.is_some()
                || s.float.is_some()
                || s.font_size.is_some_and(|v| v > 128.0)
                || s.letter_spacing.is_some_and(|v| v != 0.0)
                || s.font_family.as_deref().is_some_and(|f| {
                    !f.split(',').all(|part| {
                        matches!(
                            part.trim().to_ascii_lowercase().as_str(),
                            "sans-serif" | "arial" | "liberation sans"
                        )
                    })
                })
            {
                return None;
            }
        }
    }
    // Every suffix text pattern has a laid-out representative. The final
    // row is retained verbatim, so the end margin is included exactly once.
    let mut expected_y = rect.y;
    let mut row = Some(guard);
    while let Some(id) = row {
        let n = tree.borrow_node(id)?;
        row = n.next_sibling;
        if !n.is_element() {
            continue;
        }
        if n.as_element()?.local.as_ref() != "div" {
            return None;
        }
        let r = prepared.document_rect(id)?;
        if r.y != expected_y || r.height != rect.height {
            return None;
        }
        expected_y += rect.height;
        for child in tree.descendants_iter(id) {
            if let Some(b) = prepared.layout().rects.get(&child) {
                if b.y + b.height > expected_y {
                    return None;
                }
            }
        }
    }
    // Prior out-of-flow content must not be setting the page height.
    for id in tree
        .descendants_iter(tree.document())
        .take_while(|&id| id != guard)
    {
        if !ancestors.contains(&id)
            && prepared
                .layout()
                .rects
                .get(&id)
                .is_some_and(|b| b.y + b.height > rect.y)
        {
            return None;
        }
    }
    Some(rect.height)
}

pub(super) fn geometry(tree: &DomTree, viewport: (f32, f32)) -> Option<crate::TableGeometry> {
    if tree.len() < 512
        || tree.is_quirks()
        || tree.has_shadow_roots()
        || tree.external_stylesheet_generation() != 0
        || tree.focused_node().is_some()
        || !viewport.0.is_finite()
        || viewport.0 <= 0.0
        || !viewport.1.is_finite()
        || viewport.1 <= 0.0
        || viewport.1 > 16384.0
        || !tree.may_contain_element_named(&"div".into())
        || crate::inline::uses_custom_font_directories()
    {
        return None;
    }
    let tail = guard_row(tree, (viewport.1 / 32.0).ceil() as usize + 12)?;
    let mut prefix = Prefix {
        src: tree,
        dst: DomTree::new(),
        tail,
        copied_guard: None,
    };
    prefix.copy_children(tree.document(), prefix.dst.document(), 0)?;
    let mut resources = RenderResourceCache::default();
    resources.set_sync_loading_enabled(false);
    let prepared = prepare_dom(&prefix.dst, viewport, None, &mut resources)?;
    let step = measured_step(&prefix.dst, &prepared, prefix.copied_guard?, viewport.1)?;
    Some(crate::TableGeometry::blocks(
        prefix.dst,
        prepared,
        resources,
        step,
        prefix.tail.omit.len(),
    ))
}

pub(super) fn paint(tree: &DomTree, viewport: (f32, f32), color: [u8; 4]) -> Option<Pixmap> {
    geometry(tree, viewport)?.paint(color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table_viewport::paint_viewport;

    fn list(css: &str, last: &str) -> DomTree {
        let mut html = format!(
            "<!doctype html><meta charset=utf-8><title>Catalog</title>
             <style>*{{box-sizing:border-box}}
             body{{background:#eee;font:16px Arial,sans-serif;margin:0}}
             header{{height:56px;background:#ca3;padding:12px}}
             header span{{float:right}}main{{margin:20px 12px}}
             .frame{{position:relative;height:45px;background:#aec}}
             .marker{{position:absolute;bottom:0;width:8px;background:#000}}
             .entry{{height:48px;padding:8px;background:white;border-bottom:1px solid #346}}
             .entry b,.entry span{{display:inline-block;width:50%}}
             {css}</style><header>Products<span>Sales</span></header>
             <main><h2>Current offers</h2><div class=frame><div class=marker style='left:8px;height:32px'></div></div>"
        );
        for i in 0..240 {
            html.push_str(&format!(
                "<div class=entry><b>Item {i}</b><span>{} left</span></div>",
                i * 3
            ));
        }
        html.push_str(last);
        html.push_str("</main>\n<script>void 0</script>");
        obscura_dom::parse_html(&html)
    }

    #[test]
    fn viewport_matches_uncropped_render() {
        let tree = list("", "");
        let generation = tree.mutation_generation();
        for viewport in [(600.0, 360.0), (900.0, 720.0)] {
            let color = [230, 220, 190, 255];
            let mut resources = RenderResourceCache::default();
            let mut prepared = prepare_dom(&tree, viewport, None, &mut resources).unwrap();
            let reference = paint_viewport(&tree, &mut prepared, &mut resources, color).unwrap();
            let mut small = geometry(&tree, viewport).expect("eligible text blocks");
            assert_eq!(small.document_size(), prepared.content_size());
            let actual = small.paint(color).unwrap();
            assert!(actual.data() == reference.data());
        }
        assert_eq!(generation, tree.mutation_generation());
    }

    #[test]
    fn reject_styles_that_can_move_or_restyle_earlier_content() {
        for css in [
            ".entry:last-child{color:red}",
            ".entry span{position:absolute;top:0}",
            ".entry{height:1px}",
            ".entry{margin-top:-5px}",
            "main{display:inline-block}",
            "main{position:relative}",
            "main{height:100px}",
            ".frame{position:static}",
            ".marker{top:9000px;bottom:auto}",
            "main{display:flex}",
            ".entry{transform:translateY(-800px)}",
            "@media screen{.entry{color:green}}",
        ] {
            assert!(
                paint(&list(css, ""), (600.0, 360.0), [255; 4]).is_none(),
                "{css}"
            );
        }
        let tree = list(
            "",
            "<div class=entry><b>Late</b><span style='position:absolute;top:0'>Alert</span></div>",
        );
        assert!(paint(&tree, (600.0, 360.0), [255; 4]).is_none());
    }
}
