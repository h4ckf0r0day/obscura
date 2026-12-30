//! A conservative subset of the HTML "in body" insertion mode. Validate the
//! entire fragment before committing any nodes. Everything else goes through
//! html5ever, including all HTML error recovery.

use super::{Attribute, DomTree, LocalName, Namespace, Node, NodeData, NodeId, QualName};
use std::sync::atomic::Ordering;

const MAX_DEPTH: usize = 32;

// Span boundaries come from the UTF-8 split points below. Keep each entry
// at eight bytes. Each offset leaves six bits for depth or tag name length
// (zero means text). Larger inputs use html5ever.
struct Entry {
    start_depth: u32,
    end_tag_len: u32,
}

const OFFSET_BITS: u32 = 26;
const OFFSET_MASK: u32 = (1 << OFFSET_BITS) - 1;
const _: () = assert!(MAX_DEPTH < 1 << (32 - OFFSET_BITS));

impl Entry {
    fn new(start: usize, len: usize, depth: usize, tag_len: usize) -> Self {
        debug_assert!(start + len <= OFFSET_MASK as usize && depth <= MAX_DEPTH);
        debug_assert!(tag_len < 1 << (32 - OFFSET_BITS));
        Self {
            start_depth: start as u32 | ((depth as u32) << OFFSET_BITS),
            end_tag_len: (start + len) as u32 | ((tag_len as u32) << OFFSET_BITS),
        }
    }

    fn slice<'a>(&self, html: &'a str) -> &'a str {
        let start = (self.start_depth & OFFSET_MASK) as usize;
        let end = (self.end_tag_len & OFFSET_MASK) as usize;
        &html[start..end]
    }
}

struct Tape<'a> {
    html: &'a str,
    entries: Vec<Entry>,
}

// Recognize only conventional, explicitly delimited document shells. The
// shell still goes through html5ever. Checking token boundaries here excludes
// body-like strings inside attributes, comments, title text, scripts or styles.
fn start_tag<'a>(input: &'a str, expected: &str) -> Option<&'a str> {
    let (mut attrs, rest) = input
        .strip_prefix('<')?
        .strip_prefix(expected)?
        .split_once('>')?;
    while !attrs.is_empty() {
        let (key, value) = attrs.strip_prefix(' ')?.split_once('=')?;
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_lowercase() || c == b'-') {
            return None;
        }
        let (raw, next) = match value.as_bytes().first()? {
            b'"' => value[1..].split_once('"')?,
            b'\'' => value[1..].split_once('\'')?,
            _ => {
                let (raw, next) = value.split_at(value.find(' ').unwrap_or(value.len()));
                if raw.is_empty()
                    || !raw
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_'))
                {
                    return None;
                }
                (raw, next)
            }
        };
        if raw.contains(['<', '\0']) {
            return None;
        }
        attrs = next;
    }
    Some(rest)
}

fn skip_space(input: &str) -> &str {
    input.trim_start_matches([' ', '\t', '\n', '\r', '\x0C'])
}

fn document_parts(html: &str) -> Option<(&str, &str)> {
    let mut rest = skip_space(html);
    const DOCTYPE: &str = "<!doctype html>";
    if rest
        .get(..DOCTYPE.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(DOCTYPE))
    {
        rest = skip_space(&rest[DOCTYPE.len()..]);
    }
    if rest.starts_with("<html") {
        rest = skip_space(start_tag(rest, "html")?);
    }
    if rest.starts_with("<head") {
        rest = skip_space(start_tag(rest, "head")?);
        while !rest.starts_with("</head>") {
            let after = if rest.starts_with("<title") {
                let text = start_tag(rest, "title")?;
                text[text.find('<')?..].strip_prefix("</title>")?
            } else {
                ["meta", "link", "base"]
                    .into_iter()
                    .find_map(|tag| start_tag(rest, tag))?
            };
            rest = skip_space(after);
        }
        rest = skip_space(rest.strip_prefix("</head>")?);
    }
    let body = start_tag(rest, "body")?;
    let prefix = &html[..html.len() - body.len()];
    // Whitespace after closing tags can add text to the body. Keep that
    // case on the reference path, without trimming any body content.
    let body = body.strip_suffix("</html>").unwrap_or(body);
    let body = body.strip_suffix("</body>").unwrap_or(body);
    Some((prefix, body))
}

// Document parsing can additionally accept one inert, strictly quoted
// class or data attribute. No escapes, references or case folding are needed.
fn validate_attribute(input: &str) -> Option<()> {
    let (key, quoted) = input.split_once('=')?;
    if key != "class" {
        let tail = key.strip_prefix("data-")?;
        if tail.is_empty()
            || !tail
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return None;
        }
    }
    let delimiter = match quoted.as_bytes().first()? {
        b'"' => '"',
        b'\'' => '\'',
        _ => return None,
    };
    let value = quoted.strip_prefix(delimiter)?.strip_suffix(delimiter)?;
    if value.contains(delimiter) {
        return None;
    }
    Some(())
}

// Exactly one space, name, '=' and two ASCII quotes, already validated.
// Delay interning and allocation until all markup has been accepted.
fn element_attributes(suffix: &str) -> Vec<Attribute> {
    if suffix.is_empty() {
        return Vec::new();
    }
    let (key, quoted) = suffix[1..].split_once('=').expect("validated attribute");
    vec![Attribute {
        name: QualName::new(None, Namespace::default(), LocalName::from(key)),
        value: quoted[1..quoted.len() - 1].to_owned(),
    }]
}

fn parse<const DOCUMENT: bool>(html: &str) -> Option<Tape<'_>> {
    // Leave BOM stripping, CR normalization, character references and
    // embedded null handling to the HTML tokenizer.
    if html.len() > OFFSET_MASK as usize
        || html.starts_with('\u{feff}')
        || html
            .as_bytes()
            .iter()
            .any(|&b| matches!(b, b'\r' | b'\0' | b'&'))
    {
        return None;
    }
    let mut entries = Vec::with_capacity((html.len() / 8).min(8192));
    let mut stack = [""; MAX_DEPTH];
    let mut depth: usize = 0;
    let mut parts = html.split('<');
    let leading = parts.next()?;
    if !leading.is_empty() {
        entries.push(Entry::new(0, leading.len(), depth, 0));
    }
    let mut offset = leading.len();
    for part in parts {
        let start = offset + 1; // skip '<'
        offset = start + part.len();
        let (token, tail) = part.split_once('>')?;
        if let Some(end) = token.strip_prefix('/') {
            depth = depth.checked_sub(1)?;
            if stack[depth] != end {
                return None;
            }
        } else {
            let token_len = token.len();
            let token = if DOCUMENT {
                match token.split_once(' ') {
                    Some((name, attr)) => {
                        validate_attribute(attr)?;
                        name
                    }
                    None => token,
                }
            } else {
                token
            };
            // No omitted end tags, RAWTEXT, table modes, scripts,
            // resources, custom elements or foreign content. A nested list item
            // or block in a paragraph may implicitly close another element.
            match token {
                "span" | "b" | "i" | "em" | "strong" | "u" | "s" | "small" | "code" | "mark"
                | "sub" | "sup" | "time" | "abbr" | "kbd" | "samp" | "var" | "output" => {}
                "li" | "p" | "div" | "article" | "section" | "main" | "aside" | "nav" | "ul"
                | "ol" | "header" | "footer" | "blockquote" => {
                    let open = &stack[..depth];
                    if open.contains(&"p") || (token == "li" && open.contains(&"li")) {
                        return None;
                    }
                }
                _ => return None,
            }
            *stack.get_mut(depth)? = token;
            entries.push(Entry::new(start, token_len, depth, token.len()));
            depth += 1;
        }
        if !tail.is_empty() {
            entries.push(Entry::new(offset - tail.len(), tail.len(), depth, 0));
        }
    }
    (depth == 0).then_some(Tape { html, entries })
}

impl DomTree {
    pub(crate) fn try_parse_simple_document(html: &str) -> Option<Self> {
        let (prefix, body) = document_parts(html)?;
        let entries = parse::<true>(body)?;
        let tree = crate::tree_sink::parse_html_standard(prefix);
        let target = tree.query_selector("body").ok()??;
        let connected = tree.with_node(target, |node| {
            node.connected && node.first_child.is_none() && node.last_child.is_none()
        })?;
        if !connected {
            return None;
        }
        tree.insert_simple_fragment::<true>(target, connected, entries);
        Some(tree)
    }

    /// Insert an attribute-free, resource-free fragment into an empty HTML
    /// container. Failure leaves the target and allocation state untouched.
    pub fn try_init_simple_fragment(&self, target: NodeId, html: &str) -> bool {
        let inner = self.inner.borrow();
        let Some(Some(node)) = inner.nodes.get(target.index()) else {
            return false;
        };
        if node.first_child.is_some() || node.last_child.is_some() {
            return false;
        }
        let Some(name) = node.as_element() else {
            return false;
        };
        if name.ns != ns!(html)
            || !matches!(
                name.local.as_ref(),
                "body"
                    | "div"
                    | "span"
                    | "ul"
                    | "ol"
                    | "li"
                    | "article"
                    | "main"
                    | "section"
                    | "aside"
                    | "nav"
                    | "header"
                    | "footer"
                    | "blockquote"
            )
        {
            return false;
        }
        let connected = node.connected;
        drop(inner);
        let Some(entries) = parse::<false>(html) else {
            return false;
        };
        self.insert_simple_fragment::<false>(target, connected, entries);
        true
    }

    fn insert_simple_fragment<const UNPUBLISHED: bool>(
        &self,
        target: NodeId,
        connected: bool,
        tape: Tape<'_>,
    ) {
        let Tape { html, entries } = tape;
        let count = entries.len();
        if count == 0 {
            return;
        }
        let mut inner = self.inner.borrow_mut();
        let additional = count.saturating_sub(inner.free_list.len());
        inner.nodes.reserve(additional);
        if UNPUBLISHED {
            debug_assert!(!self.form_cache_active());
            debug_assert!(inner.external_stylesheets.is_empty());
            self.parser_depth_cache.set(None);
        }

        // Every parent is the original element or a fresh node. No reparenting
        // or cycles are possible. Use the regular allocator for slot generation,
        // element name indexing and mutation stamps, and link in preorder.
        let mut parents = [target; MAX_DEPTH + 1];
        for entry in entries {
            let depth = (entry.start_depth >> OFFSET_BITS) as usize;
            let parent = parents[depth];
            let source = entry.slice(html);
            let tag_len = (entry.end_tag_len >> OFFSET_BITS) as usize;
            let id = if tag_len != 0 {
                let (name, suffix) = source.split_at(tag_len);
                let element = self.new_node_inner(
                    &mut inner,
                    NodeData::Element {
                        name: QualName::new(None, ns!(html), LocalName::from(name)),
                        attrs: element_attributes(suffix),
                        template_contents: None,
                        mathml_annotation_xml_integration_point: false,
                    },
                );
                parents[depth + 1] = element;
                element
            } else {
                self.new_node_inner(&mut inner, NodeData::Text { contents: source.to_owned() })
            };
            if UNPUBLISHED {
                Self::link_last_child(&mut inner, parent, id);
            } else {
                self.append_fresh_child(&mut inner, parent, id);
            }
            if let Some(Node {
                connected: flag, ..
            }) = &mut inner.nodes[id.index()]
            {
                *flag = connected;
            }
        }
        if UNPUBLISHED {
            // A newly parsed shell cannot have observers, form caches or
            // fetched sheets. Preserve one generation increment per link.
            self.mutation_generation.set(self.mutation_generation().wrapping_add(count as u64));
            self.form_cache_generation.fetch_add(count as u64, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_fragment_with_context, parse_html};

    #[test]
    fn compact_tape_preserves_utf8_attributes_and_maximum_depth() {
        assert_eq!(size_of::<Entry>(), 8);
        let markup = format!(
            "<body>α{}{}🍀{}<blockquote data-note=\"a=b'雪\">尾</blockquote></body>",
            "<span class=''></span><i data-k='💛'>Z</i>".repeat(3000),
            "<div>".repeat(MAX_DEPTH),
            "</div>".repeat(MAX_DEPTH),
        );
        let fast = DomTree::try_parse_simple_document(&markup).unwrap();
        let reference = crate::tree_sink::parse_html_standard(&markup);
        assert_eq!(
            fast.inner_html(fast.document()),
            reference.inner_html(reference.document())
        );
        assert_eq!(fast.len(), reference.len());
        let last = Entry::new(OFFSET_MASK as usize - 1, 1, MAX_DEPTH, 0);
        assert_eq!(last.start_depth >> OFFSET_BITS, MAX_DEPTH as u32);
        assert_eq!(last.end_tag_len, OFFSET_MASK);
    }

    #[test]
    fn unpublished_document_preserves_live_link_generations() {
        use std::sync::{Arc, Mutex};

        let body = "α<output>7</output><span></span><b>🦀</b>";
        let fast = DomTree::try_parse_simple_document(&format!("<body>{body}")).unwrap();
        let live = crate::tree_sink::parse_html_standard("<body>");
        let target = live.query_selector("body").unwrap().unwrap();
        let generation = live.form_cache_generation_handle();
        let before = generation.load(Ordering::Relaxed);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let events = calls.clone();
        let observer: Arc<dyn Fn(u64) + Send + Sync> =
            Arc::new(move |stamp| events.lock().unwrap().push(stamp));
        live.watch_form_cache_generation(Arc::downgrade(&observer));
        assert!(live.try_init_simple_fragment(target, body));
        let after = generation.load(Ordering::Relaxed);
        assert_eq!(after - before, 6);
        assert_eq!(*calls.lock().unwrap(), (before + 1..=after).collect::<Vec<_>>());
        assert_eq!(fast.form_cache_generation_handle().load(Ordering::Relaxed), after);
        assert_eq!(fast.mutation_generation(), live.mutation_generation());
        assert_eq!(fast.inner_html(fast.document()), live.inner_html(live.document()));
    }

    #[test]
    fn simple_fragment_matches_context_parser() {
        for markup in [
            "first <em>naïve 🦀</em>\nlast",
            "<div><p><strong>one</strong></p><p>two > 1</p></div>",
            "<output>7</output><li><b>one</b><i>é</i></li><li><b>two</b><i>2</i></li>",
            "<ul><li></li><li><span>nested</span> text</li></ul> tail",
            "<section>before<article><p>example</p></article>after</section>",
        ] {
            let dom = parse_html("<div id=target></div>");
            let target = dom.get_element_by_id("target").unwrap();
            let name = dom.get_node(target).unwrap().as_element().unwrap().clone();
            let parsed = parse_fragment_with_context(markup, name);
            let root = parsed.fragment_root();
            assert!(dom.try_init_simple_fragment(target, markup), "{markup}");
            assert_eq!(dom.inner_html(target), parsed.inner_html(root));
            assert_eq!(dom.text_content(target), parsed.text_content(root));
            assert_eq!(
                dom.descendants(target).len(),
                parsed.descendants(root).len()
            );
            for child in dom.descendants(target) {
                assert!(dom.is_connected(child));
                let node = dom.get_node(child).unwrap();
                if let Some(prev) = node.prev_sibling {
                    assert_eq!(dom.get_node(prev).unwrap().next_sibling, Some(child));
                }
                if let Some(name) = node.as_element() {
                    assert!(dom.may_contain_element_named(&name.local));
                }
            }
        }
    }

    #[test]
    fn simple_fragment_preserves_detached_state_and_slot_identity() {
        let dom = parse_html("<div id=target></div><span></span>");
        let target = dom.get_element_by_id("target").unwrap();
        dom.detach(target);
        let spare = dom.query_selector("span").unwrap().unwrap();
        let generation = dom.node_allocation_generation(spare);
        dom.remove(spare);
        assert!(dom.try_init_simple_fragment(target, "<ul><li>a</li><li>b</li></ul>"));
        assert_eq!(dom.children(target), vec![spare]);
        assert_ne!(dom.node_allocation_generation(spare), generation);
        assert!(
            dom.descendants(target)
                .iter()
                .all(|&node| !dom.is_connected(node))
        );
        let body = dom.query_selector("body").unwrap().unwrap();
        dom.append_child(body, target);
        assert!(
            dom.descendants(target)
                .iter()
                .all(|&node| dom.is_connected(node))
        );
        assert_eq!(dom.query_selector_all("ul > li").unwrap().len(), 2);
        assert!(!dom.try_init_simple_fragment(target, "<b>replace</b>"));
        assert_eq!(dom.text_content(target), "ab");
    }

    #[test]
    fn simple_fragment_invalidates_form_cache_and_preserves_output_owner() {
        let dom = parse_html("<form><div></div></form>");
        let form = dom.query_selector("form").unwrap().unwrap();
        let target = dom.query_selector("div").unwrap().unwrap();
        assert_eq!(dom.form_controls(form), Some(vec![]));
        assert!(dom.try_init_simple_fragment(target, "<output>Hello</output>"));
        let output = dom.query_selector("output").unwrap().unwrap();
        assert_eq!(dom.form_controls(form), Some(vec![output]));
        assert_eq!(dom.form_owner(output), Some(form));
        dom.detach(target);
        assert_eq!(dom.form_controls(form), Some(vec![]));
        assert_eq!(dom.form_owner(output), None);
    }

    #[test]
    fn simple_fragment_rejects_before_any_mutation() {
        let dom =
            parse_html("<div id=target></div><table></table><textarea></textarea><svg></svg>");
        let target = dom.get_element_by_id("target").unwrap();
        let deep = format!(
            "{}{}",
            "<span>".repeat(MAX_DEPTH + 1),
            "</span>".repeat(MAX_DEPTH + 1)
        );
        let before = (dom.len(), dom.mutation_generation());
        for markup in [
            "<p>ok</p><a href=x>link</a>",
            "<b>text</i>",
            "<i>",
            "</div>",
            "<li>one<li>two</li></li>",
            "<p><div></div></p>",
            "<p>a<p>b</p></p>",
            "<span id=test></span>",
            "&#60;",
            "\u{feff}start",
            "\r\n",
            "\0",
            "<!--comment-->",
            "<script></script>",
            "<svg></svg>",
            "<iframe></iframe>",
            "<custom-tag></custom-tag>",
            deep.as_str(),
        ] {
            assert!(!dom.try_init_simple_fragment(target, markup), "{markup}");
        }
        for selector in ["table", "textarea", "svg"] {
            let context = dom.query_selector(selector).unwrap().unwrap();
            assert!(!dom.try_init_simple_fragment(context, "<span>hello</span>"));
        }
        assert_eq!((dom.len(), dom.mutation_generation()), before);
        assert!(dom.children(target).is_empty());
    }

    #[test]
    fn simple_document_matches_reference_shell_and_body() {
        for (prefix, suffix) in [
            (
                "<!DOCTYPE html><html lang='en'><head>\n<meta charset=utf-8><title>One &amp; two</title>\n</head><body id='main'>",
                "</body></html>",
            ),
            (
                "<html><head><link rel='stylesheet' href='app.css'><base href='https://example.test/'></head><body>",
                "</body>",
            ),
            ("<body>", ""),
        ] {
            let body = " leading <div class=\"red ink\"><span data-x='42'>Ω</span><b>2</b></div> trailing\n".repeat(32);
            let html = format!("{prefix}{body}{suffix}");
            let fast = DomTree::try_parse_simple_document(&html).unwrap();
            let slow = crate::tree_sink::parse_html_standard(&html);
            assert_eq!(fast.is_quirks(), slow.is_quirks());
            assert_eq!(
                fast.inner_html(fast.document()),
                slow.inner_html(slow.document())
            );
            assert_eq!(fast.query_selector_all(".red [data-x]").unwrap().len(), 32);
            assert_eq!(fast.len(), slow.len());
        }
    }

    #[test]
    fn simple_document_rejects_ambiguous_boundaries_and_attributes() {
        for markup in [
            "<head><title><body></title></head><body>text",
            "<head><title>open</head><body>text",
            "<head><meta content=\"foo><body>text",
            "<head><script>let x = '<body>'</script></head><body>text",
            "<!-- <body> -->text",
            "<html><head><noscript><body>text",
            "<body><div id='named'></div>",
            "<body><p class='x' data-a='b'></p>",
            "<body><span class='two&amp;three'></span>",
            "<body><i data-x=\"v></i>",
            "<body><div data-x='val' onclick='f()'></div>",
            "<body><p>text</p></body>\n</html>",
        ] {
            assert!(
                DomTree::try_parse_simple_document(markup).is_none(),
                "{markup}"
            );
        }
    }
}
