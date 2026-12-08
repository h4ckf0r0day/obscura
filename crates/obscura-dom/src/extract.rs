//! Native Rust DOM extraction for readable plain text and Markdown.
//!
//! Runs directly against [`DomTree`] outside any untrusted page V8 realm so
//! page scripts cannot interfere with extracted content via prototype overrides
//! (e.g. `Node.prototype.childNodes`, `Element.prototype.getAttribute`, or
//! `String.prototype`), and uses iterative traversal with intrusive sibling
//! links so deeply nested documents never overflow the call stack.

use std::borrow::Cow;

use crate::tree::{Attribute, DomTree, NodeData, NodeId};

/// Defense-in-depth node visit cap mirroring `DomTree::descendants`.
const MAX_NODES: usize = 5_000_000;

/// Output representation for [`extract`] and [`extract_document`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Text,
    Markdown,
}

/// Controls which HTML landmarks are included during extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtractionPolicy {
    /// Omit site chrome (`nav`, `header`, `footer`, `aside`) in addition to
    /// non-content elements (`script`, `style`, `noscript`, `link`, `meta`,
    /// `template`).
    ReadableContent,
    /// Preserve semantic layout landmarks (`nav`, `header`, `footer`, `aside`)
    /// while still omitting non-content elements (`script`, `style`,
    /// `noscript`, `link`, `meta`, `template`).
    FullDocument,
}

/// Extract content from `root` in `dom` without executing page JavaScript.
pub fn extract(
    dom: &DomTree,
    root: NodeId,
    format: OutputFormat,
    policy: ExtractionPolicy,
) -> String {
    match format {
        OutputFormat::Text => extract_text(dom, root, policy),
        OutputFormat::Markdown => extract_markdown(dom, root, policy),
    }
}

/// Extract content from the document's `<body>` (falling back to `<html>`
/// or the document root) without executing page JavaScript.
pub fn extract_document(
    dom: &DomTree,
    format: OutputFormat,
    policy: ExtractionPolicy,
) -> String {
    let root = dom
        .query_selector("body")
        .ok()
        .flatten()
        .or_else(|| dom.query_selector("html").ok().flatten())
        .unwrap_or_else(|| dom.document());
    extract(dom, root, format, policy)
}

fn tag_lower(local: &str) -> Cow<'_, str> {
    if local.bytes().all(|b| !b.is_ascii_uppercase()) {
        Cow::Borrowed(local)
    } else {
        Cow::Owned(local.to_ascii_lowercase())
    }
}

fn is_non_content_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "noscript" | "link" | "meta" | "template"
    )
}

fn is_chrome_tag(tag: &str) -> bool {
    matches!(tag, "nav" | "header" | "footer" | "aside")
}

fn should_skip_element(tag: &str, policy: ExtractionPolicy) -> bool {
    is_non_content_tag(tag)
        || (matches!(policy, ExtractionPolicy::ReadableContent) && is_chrome_tag(tag))
}

fn is_text_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "div"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "li"
            | "tr"
            | "br"
            | "hr"
            | "blockquote"
            | "pre"
            | "section"
            | "article"
            | "main"
            | "figure"
            | "figcaption"
            | "table"
            | "thead"
            | "tbody"
            | "tfoot"
            | "dl"
            | "dt"
            | "dd"
            | "ul"
            | "ol"
    ) || is_chrome_tag(tag)
}

fn is_html_whitespace(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' ')
}

fn append_readable_text_segment(result: &mut String, pending_space: &mut bool, contents: &str) {
    let trimmed = contents.trim_matches(is_html_whitespace);
    if trimmed.is_empty() {
        if contents.chars().any(is_html_whitespace) {
            *pending_space = true;
        }
        return;
    }

    let begins_with_space = contents.chars().next().is_some_and(is_html_whitespace);
    let result_ends_with_space = result.chars().next_back().is_some_and(char::is_whitespace);
    if (*pending_space || begins_with_space) && !result.is_empty() && !result_ends_with_space {
        result.push(' ');
    }
    result.push_str(trimmed);
    *pending_space = contents.chars().next_back().is_some_and(is_html_whitespace);
}

fn push_children_reverse<T>(
    dom: &DomTree,
    parent_id: NodeId,
    stack: &mut Vec<T>,
    mut wrap: impl FnMut(NodeId) -> T,
) {
    let mut cursor = dom.get_node(parent_id).and_then(|node| node.last_child);
    while let Some(child_id) = cursor {
        stack.push(wrap(child_id));
        cursor = dom.get_node(child_id).and_then(|node| node.prev_sibling);
    }
}

fn extract_text(dom: &DomTree, root: NodeId, policy: ExtractionPolicy) -> String {
    enum Work {
        Visit(NodeId),
        Newline,
    }

    let mut result = String::new();
    let mut pending_space = false;
    let mut stack: Vec<Work> = vec![Work::Visit(root)];
    let mut visited = 0usize;

    while let Some(work) = stack.pop() {
        let id = match work {
            Work::Newline => {
                result.push('\n');
                pending_space = false;
                continue;
            }
            Work::Visit(id) => id,
        };

        visited += 1;
        if visited > MAX_NODES {
            break;
        }

        let Some(node) = dom.get_node(id) else {
            continue;
        };

        match &node.data {
            NodeData::Text { contents } => {
                append_readable_text_segment(&mut result, &mut pending_space, contents);
            }
            NodeData::Element { name, .. } => {
                let tag = tag_lower(name.local.as_ref());
                if should_skip_element(tag.as_ref(), policy) {
                    continue;
                }
                if is_text_block_tag(tag.as_ref()) {
                    result.push('\n');
                    pending_space = false;
                    stack.push(Work::Newline);
                }
                push_children_reverse(dom, id, &mut stack, Work::Visit);
            }
            NodeData::Document => {
                push_children_reverse(dom, id, &mut stack, Work::Visit);
            }
            NodeData::Doctype { .. }
            | NodeData::Comment { .. }
            | NodeData::ProcessingInstruction { .. } => {}
        }
    }

    result.trim().to_string()
}

fn get_attr<'a>(attrs: &'a [Attribute], name: &str) -> &'a str {
    attrs
        .iter()
        .find(|attr| attr.name.prefix.is_none() && attr.name.local.as_ref().eq_ignore_ascii_case(name))
        .map(|attr| attr.value.as_str())
        .unwrap_or("")
}

fn collapse_triple_newlines(input: &str) -> Cow<'_, str> {
    if !input.contains("\n\n\n") {
        return Cow::Borrowed(input);
    }
    let mut out = String::with_capacity(input.len());
    let mut run = 0usize;
    for ch in input.chars() {
        if ch == '\n' {
            run += 1;
            if run <= 2 {
                out.push('\n');
            }
        } else {
            run = 0;
            out.push(ch);
        }
    }
    Cow::Owned(out)
}

fn node_is_tag(dom: &DomTree, id: NodeId, expected: &str) -> bool {
    dom.get_node(id).is_some_and(|node| match &node.data {
        NodeData::Element { name, .. } => name.local.as_ref().eq_ignore_ascii_case(expected),
        _ => false,
    })
}

fn is_markdown_container_tag(tag: &str) -> bool {
    matches!(
        tag,
        "body"
            | "html"
            | "main"
            | "div"
            | "section"
            | "article"
            | "aside"
            | "nav"
            | "header"
            | "footer"
            | "ul"
            | "ol"
            | "table"
            | "thead"
            | "tbody"
            | "tfoot"
            | "dl"
            | "figure"
    )
}

struct MdFrame {
    node_id: NodeId,
    next_child: Option<NodeId>,
    children: String,
    cells: Option<Vec<String>>,
    is_element: bool,
    is_container: bool,
    parent_is_ol: bool,
}

fn format_markdown_frame(dom: &DomTree, frame: MdFrame) -> String {
    let Some(node) = dom.get_node(frame.node_id) else {
        return String::new();
    };
    let NodeData::Element { name, attrs, .. } = &node.data else {
        return frame.children;
    };

    let tag = tag_lower(name.local.as_ref());
    let children = collapse_triple_newlines(&frame.children);

    match tag.as_ref() {
        "h1" => format!("\n# {}\n\n", children.trim()),
        "h2" => format!("\n## {}\n\n", children.trim()),
        "h3" => format!("\n### {}\n\n", children.trim()),
        "h4" => format!("\n#### {}\n\n", children.trim()),
        "h5" => format!("\n##### {}\n\n", children.trim()),
        "h6" => format!("\n###### {}\n\n", children.trim()),
        "p" => format!("\n{}\n\n", children.trim()),
        "br" => "\n".to_string(),
        "hr" => "\n---\n\n".to_string(),
        "strong" | "b" => format!("**{}**", children),
        "em" | "i" => format!("*{}*", children),
        "code" => format!("`{}`", children),
        "pre" => format!("\n```\n{}\n```\n\n", children),
        "blockquote" => {
            let quoted = children.trim().replace('\n', "\n> ");
            format!("\n> {}\n\n", quoted)
        }
        "a" => {
            let href = get_attr(attrs, "href");
            let text = children.trim();
            if !href.is_empty() && !text.is_empty() {
                format!("[{}]({})", text, href)
            } else {
                children.into_owned()
            }
        }
        "img" => {
            let src = get_attr(attrs, "src");
            let alt = get_attr(attrs, "alt");
            format!("![{}]({})", alt, src)
        }
        "ul" | "ol" | "table" => format!("\n{}\n", children),
        "li" => {
            let bullet = if frame.parent_is_ol { "1. " } else { "- " };
            format!("{}{}\n", bullet, children.trim())
        }
        "tr" => {
            let mut row = String::from("| ");
            if let Some(cells) = frame.cells {
                for (idx, cell) in cells.iter().enumerate() {
                    if idx > 0 {
                        row.push_str(" | ");
                    }
                    row.push_str(cell.trim());
                }
            }
            row.push_str(" |\n");
            row
        }
        "div" | "section" | "article" | "main" | "aside" | "nav" | "header" | "footer" => {
            let mut out = String::with_capacity(children.len() + 1);
            out.push('\n');
            out.push_str(&children);
            out
        }
        _ => children.into_owned(),
    }
}

fn attach_frame_output(parent: &mut MdFrame, child_is_element: bool, out: String) {
    if let Some(ref mut cells) = parent.cells {
        if child_is_element {
            cells.push(out);
        }
    } else {
        parent.children.push_str(&out);
    }
}

fn extract_markdown(dom: &DomTree, root: NodeId, policy: ExtractionPolicy) -> String {
    let Some(root_node) = dom.get_node(root) else {
        return String::new();
    };

    let initial_frame = match &root_node.data {
        NodeData::Text { contents } => {
            return collapse_triple_newlines(contents).trim().to_string();
        }
        NodeData::Element { name, .. } => {
            let tag = tag_lower(name.local.as_ref());
            if should_skip_element(tag.as_ref(), policy) {
                return String::new();
            }
            let parent_is_ol = tag.as_ref() == "li"
                && root_node
                    .parent
                    .is_some_and(|parent_id| node_is_tag(dom, parent_id, "ol"));
            MdFrame {
                node_id: root,
                next_child: root_node.first_child,
                children: String::new(),
                cells: (tag.as_ref() == "tr").then(Vec::new),
                is_element: true,
                is_container: is_markdown_container_tag(tag.as_ref()),
                parent_is_ol,
            }
        }
        NodeData::Document => MdFrame {
            node_id: root,
            next_child: root_node.first_child,
            children: String::new(),
            cells: None,
            is_element: false,
            is_container: true,
            parent_is_ol: false,
        },
        NodeData::Doctype { .. }
        | NodeData::Comment { .. }
        | NodeData::ProcessingInstruction { .. } => return String::new(),
    };

    let mut stack = vec![initial_frame];
    let mut visited = 1usize;

    while let Some(frame) = stack.last_mut() {
        if let Some(child_id) = frame.next_child {
            let Some(child_node) = dom.get_node(child_id) else {
                frame.next_child = None;
                continue;
            };
            frame.next_child = child_node.next_sibling;

            visited += 1;
            if visited > MAX_NODES {
                break;
            }

            match &child_node.data {
                NodeData::Text { contents } => {
                    if frame.cells.is_none() {
                        if frame.is_container
                            && contents.contains('\n')
                            && contents.chars().all(is_html_whitespace)
                        {
                            frame.children.push('\n');
                        } else {
                            frame.children.push_str(contents);
                        }
                    }
                }
                NodeData::Element { name, .. } => {
                    let tag = tag_lower(name.local.as_ref());
                    if should_skip_element(tag.as_ref(), policy) {
                        continue;
                    }
                    let parent_is_ol =
                        tag.as_ref() == "li" && node_is_tag(dom, frame.node_id, "ol");
                    let cells = (tag.as_ref() == "tr").then(Vec::new);
                    let is_container = is_markdown_container_tag(tag.as_ref());
                    let first_child = child_node.first_child;
                    stack.push(MdFrame {
                        node_id: child_id,
                        next_child: first_child,
                        children: String::new(),
                        cells,
                        is_element: true,
                        is_container,
                        parent_is_ol,
                    });
                }
                NodeData::Document => {
                    let first_child = child_node.first_child;
                    stack.push(MdFrame {
                        node_id: child_id,
                        next_child: first_child,
                        children: String::new(),
                        cells: None,
                        is_element: false,
                        is_container: true,
                        parent_is_ol: false,
                    });
                }
                NodeData::Doctype { .. }
                | NodeData::Comment { .. }
                | NodeData::ProcessingInstruction { .. } => {}
            }
            continue;
        }

        let Some(finished) = stack.pop() else {
            break;
        };
        let child_is_element = finished.is_element;
        let out = format_markdown_frame(dom, finished);
        if let Some(parent) = stack.last_mut() {
            attach_frame_output(parent, child_is_element, out);
        } else {
            return collapse_triple_newlines(&out).trim().to_string();
        }
    }

    // Only reached if MAX_NODES tripped mid-walk: unwind remaining frames cleanly.
    let mut final_out = String::new();
    while let Some(finished) = stack.pop() {
        let child_is_element = finished.is_element;
        let out = format_markdown_frame(dom, finished);
        if let Some(parent) = stack.last_mut() {
            attach_frame_output(parent, child_is_element, out);
        } else {
            final_out = out;
        }
    }
    collapse_triple_newlines(&final_out).trim().to_string()
}

#[cfg(test)]
mod tests {
    use html5ever::{LocalName, QualName, ns};

    use super::*;
    use crate::parse_html;

    fn body_id(dom: &DomTree) -> NodeId {
        dom.query_selector("body")
            .ok()
            .flatten()
            .expect("body must exist")
    }

    fn make_text(dom: &DomTree, text: &str) -> NodeId {
        dom.new_node(NodeData::Text {
            contents: text.to_string(),
        })
    }

    fn make_comment(dom: &DomTree, text: &str) -> NodeId {
        dom.new_node(NodeData::Comment {
            contents: text.to_string(),
        })
    }

    fn make_element(dom: &DomTree, tag: &str) -> NodeId {
        dom.new_node(NodeData::Element {
            name: QualName::new(None, ns!(html), LocalName::from(tag)),
            attrs: vec![],
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        })
    }

    #[test]
    fn text_readable_policy_strips_chrome_and_non_content() {
        let dom = parse_html(
            r#"<html><body>
                <header>SITE HEADER</header>
                <nav>NAV LINKS</nav>
                <aside>SIDEBAR</aside>
                <main><p>Article body.</p></main>
                <script>alert(1)</script>
                <style>body{color:red}</style>
                <noscript>Enable JS</noscript>
                <template><p>Hidden template</p></template>
                <footer>FOOTER</footer>
            </body></html>"#,
        );
        let text = extract_document(&dom, OutputFormat::Text, ExtractionPolicy::ReadableContent);
        assert_eq!(text, "Article body.");

        let full = extract_document(&dom, OutputFormat::Text, ExtractionPolicy::FullDocument);
        for landmark in ["SITE HEADER", "NAV LINKS", "SIDEBAR", "Article body.", "FOOTER"] {
            assert!(full.contains(landmark), "missing landmark '{landmark}': {full}");
        }
        for omitted in ["alert(1)", "color:red", "Enable JS", "Hidden template"] {
            assert!(!full.contains(omitted), "non-content '{omitted}' leaked: {full}");
        }
    }

    #[test]
    fn text_preserves_whitespace_between_inline_spans() {
        let dom = parse_html(
            "<html><body>\
             <h1><span>H</span><span>e</span><span>l</span><span>l</span><span>o</span> \
             <span>w</span><span>o</span><span>r</span><span>l</span><span>d</span><span>.</span></h1>\
             <p><span>Hello</span><span>,</span> <span>world</span><span>!</span></p>\
             </body></html>",
        );
        assert_eq!(
            extract_document(&dom, OutputFormat::Text, ExtractionPolicy::ReadableContent),
            "Hello world.\n\nHello, world!"
        );
    }

    #[test]
    fn markdown_readable_policy_strips_chrome_and_non_content() {
        let dom = parse_html(
            r#"<html><body>
                <header><a href="/">Brand</a></header>
                <nav><a href="/menu">Menu</a></nav>
                <aside><p>Related</p></aside>
                <main><h1>Entrees</h1><p>Grilled salmon with <strong>herbs</strong>.</p></main>
                <script>window.evil = true</script>
                <style>.x { display: none; }</style>
                <noscript>No JS</noscript>
                <footer>Copyright 2026</footer>
            </body></html>"#,
        );
        let readable =
            extract_document(&dom, OutputFormat::Markdown, ExtractionPolicy::ReadableContent);
        assert_eq!(readable, "# Entrees\n\nGrilled salmon with **herbs**.");

        let full = extract_document(&dom, OutputFormat::Markdown, ExtractionPolicy::FullDocument);
        assert!(full.contains("[Brand](/)"), "full document keeps header: {full}");
        assert!(full.contains("[Menu](/menu)"), "full document keeps nav: {full}");
        assert!(full.contains("Related"), "full document keeps aside: {full}");
        assert!(full.contains("Copyright 2026"), "full document keeps footer: {full}");
        assert!(!full.contains("window.evil"));
        assert!(!full.contains("display: none"));
        assert!(!full.contains("No JS"));
    }

    #[test]
    fn markdown_formats_headings_inline_links_lists_quotes_code_and_tables() {
        let dom = parse_html(
            r#"<html><body>
                <h1>Title</h1>
                <h2>Sub</h2>
                <p>Hello <strong>world</strong> <a href="https://x.test/">link</a> <em>em</em> <code>x()</code></p>
                <blockquote>Line 1
Line 2</blockquote>
                <pre>fn main() {}</pre>
                <ul><li>A</li><li>B</li></ul>
                <ol><li>X</li><li>Y</li></ol>
                <table><tr><th>A</th><th>B</th></tr><tr><td>one <strong>bold</strong></td><td><a href="/two">two</a></td></tr></table>
                <p>tail</p>
            </body></html>"#,
        );
        let md = extract_document(&dom, OutputFormat::Markdown, ExtractionPolicy::ReadableContent);
        assert!(md.contains("# Title\n\n## Sub"), "{md}");
        assert!(md.contains("Hello **world** [link](https://x.test/) *em* `x()`"), "{md}");
        assert!(md.contains("> Line 1\n> Line 2"), "{md}");
        assert!(md.contains("```\nfn main() {}\n```"), "{md}");
        assert!(md.contains("- A\n- B"), "{md}");
        assert!(md.contains("1. X\n1. Y"), "{md}");
        assert!(
            md.contains("| A | B |\n| one **bold** | [two](/two) |\n\ntail"),
            "{md}"
        );
    }

    #[test]
    fn markdown_row_ignores_non_element_children() {
        let dom = parse_html("<html><body><table><tr></tr></table></body></html>");
        let row = dom.query_selector("tr").unwrap().unwrap();
        let text = make_text(&dom, "ignored");
        let comment = make_comment(&dom, "ignored");
        let td = make_element(&dom, "td");
        let td_text = make_text(&dom, "A");
        dom.append_child(td, td_text);
        let span = make_element(&dom, "span");
        let span_text = make_text(&dom, "B");
        dom.append_child(span, span_text);
        dom.append_child(row, text);
        dom.append_child(row, comment);
        dom.append_child(row, td);
        dom.append_child(row, span);

        assert_eq!(
            extract(&dom, body_id(&dom), OutputFormat::Markdown, ExtractionPolicy::FullDocument),
            "| A | B |"
        );
    }

    #[test]
    fn markdown_handles_deep_dom_and_deep_tables_iteratively() {
        let dom = parse_html("<html><body></body></html>");
        let body = body_id(&dom);
        let mut current = make_text(&dom, "deep leaf");
        for _ in 0..12_000 {
            let span = make_element(&dom, "span");
            dom.append_child(span, current);
            current = span;
        }
        dom.append_child(body, current);
        assert_eq!(
            extract(&dom, body, OutputFormat::Markdown, ExtractionPolicy::FullDocument),
            "deep leaf"
        );

        let dom = parse_html("<html><body></body></html>");
        let body = body_id(&dom);
        let mut current = make_text(&dom, "leaf");
        for _ in 0..180 {
            let table = make_element(&dom, "table");
            let tr = make_element(&dom, "tr");
            let td = make_element(&dom, "td");
            dom.append_child(td, current);
            dom.append_child(tr, td);
            dom.append_child(table, tr);
            current = table;
        }
        dom.append_child(body, current);
        let expected = format!("{}leaf{}", "| ".repeat(180), " |".repeat(180));
        assert_eq!(
            extract(&dom, body, OutputFormat::Markdown, ExtractionPolicy::FullDocument),
            expected
        );
    }
}
