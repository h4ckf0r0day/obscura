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

#[inline]
fn is_html_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C')
}

#[inline]
fn is_html_ws_byte(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0C')
}

// Recognize only conventional, explicitly delimited document shells. The
// shell still goes through html5ever. Checking token boundaries here excludes
// body-like strings inside attributes, comments, title text, scripts or styles.
fn start_tag<'a>(input: &'a str, expected: &str, allow_void_slash: bool) -> Option<&'a str> {
    let after_name = input.strip_prefix('<')?.strip_prefix(expected)?;
    let next_byte = *after_name.as_bytes().first()?;
    if next_byte != b'>'
        && !is_html_ws_byte(next_byte)
        && !(allow_void_slash && next_byte == b'/')
    {
        return None;
    }
    let (mut attrs, rest) = after_name.split_once('>')?;
    if allow_void_slash {
        let trimmed = attrs.trim_end_matches(is_html_ws);
        if let Some(before_slash) = trimmed.strip_suffix('/') {
            attrs = before_slash.trim_end_matches(is_html_ws);
        } else {
            attrs = trimmed;
        }
    } else {
        attrs = attrs.trim_end_matches(is_html_ws);
    }
    while !attrs.is_empty() {
        let first = *attrs.as_bytes().first()?;
        if !is_html_ws_byte(first) {
            return None;
        }
        attrs = attrs.trim_start_matches(is_html_ws);
        if attrs.is_empty() {
            break;
        }
        let (key, value) = attrs.split_once('=')?;
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_lowercase() || c == b'-') {
            return None;
        }
        let (raw, next) = match value.as_bytes().first()? {
            b'"' => value[1..].split_once('"')?,
            b'\'' => value[1..].split_once('\'')?,
            _ => {
                let end = value
                    .bytes()
                    .position(is_html_ws_byte)
                    .unwrap_or(value.len());
                let (raw, next) = value.split_at(end);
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
    input.trim_start_matches(is_html_ws)
}

/// Strictly match `<style ...>...</style>` RAWTEXT inside `<head>` up to a
/// literal ASCII case-insensitive `</style>` with no `<!--` or malformed close
/// tags. Anything ambiguous returns `None` and falls back to `html5ever`.
fn skip_style_element(input: &str) -> Option<&str> {
    let content = start_tag(input, "style", false)?;
    let bytes = content.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'<' {
            if bytes.get(i..i + 4) == Some(b"<!--") {
                return None;
            }
            if bytes[i + 1] == b'/'
                && bytes
                    .get(i + 2..i + 7)
                    .is_some_and(|tag| tag.eq_ignore_ascii_case(b"style"))
            {
                if bytes.get(i + 7) == Some(&b'>') {
                    return Some(&content[i + 8..]);
                }
                return None;
            }
        }
        i += 1;
    }
    None
}

struct DocumentParts<'a> {
    prefix: &'a str,
    body: &'a str,
    trailing_ws_1: &'a str,
    trailing_ws_2: &'a str,
}

fn document_parts(html: &str) -> Option<DocumentParts<'_>> {
    let mut rest = skip_space(html);
    const DOCTYPE: &str = "<!doctype html>";
    if rest
        .get(..DOCTYPE.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(DOCTYPE))
    {
        rest = skip_space(&rest[DOCTYPE.len()..]);
    }
    if rest.starts_with("<html") {
        rest = skip_space(start_tag(rest, "html", false)?);
    }
    if rest.starts_with("<head") {
        rest = skip_space(start_tag(rest, "head", false)?);
        while !rest.starts_with("</head>") {
            let after = if rest.starts_with("<title") {
                let text = start_tag(rest, "title", false)?;
                text[text.find('<')?..].strip_prefix("</title>")?
            } else if rest.starts_with("<style") {
                skip_style_element(rest)?
            } else {
                ["meta", "link", "base"]
                    .into_iter()
                    .find_map(|tag| start_tag(rest, tag, true))?
            };
            rest = skip_space(after);
        }
        rest = skip_space(rest.strip_prefix("</head>")?);
    }
    let body = start_tag(rest, "body", false)?;
    let prefix = &html[..html.len() - body.len()];
    // Per HTML5 "after body" / "after after body" modes, ASCII whitespace
    // between `</body>` and `</html>` (or after `</html>`) is inserted into
    // `<body>` as text. Capture those slices so we reproduce exact DOM text.
    let trimmed_end = body.trim_end_matches(is_html_ws);
    let trailing_after_all = &body[trimmed_end.len()..];
    let (body, trailing_ws_1, trailing_ws_2) =
        if let Some(before_html) = trimmed_end.strip_suffix("</html>") {
            let before_html_trimmed = before_html.trim_end_matches(is_html_ws);
            let ws_between = &before_html[before_html_trimmed.len()..];
            let before_body = before_html_trimmed.strip_suffix("</body>")?;
            (before_body, ws_between, trailing_after_all)
        } else if let Some(before_body) = trimmed_end.strip_suffix("</body>") {
            (before_body, trailing_after_all, "")
        } else {
            (body, "", "")
        };
    if trailing_ws_1.as_bytes().contains(&b'\r') || trailing_ws_2.as_bytes().contains(&b'\r') {
        return None;
    }
    Some(DocumentParts {
        prefix,
        body,
        trailing_ws_1,
        trailing_ws_2,
    })
}

const MAX_FAST_ATTRS: usize = 16;

// Validate safe lowercase ASCII multi-attributes (quoted or boolean) for
// document parsing. Rejects character references (`&`), duplicates, event
// handlers (`on*`), `xmlns`, unquoted values, and non-void self-closing `/`.
fn validate_document_attrs(mut input: &str, allow_void_slash: bool) -> Option<()> {
    if input.as_bytes().contains(&b'&') {
        return None;
    }
    if allow_void_slash {
        let trimmed = input.trim_end_matches(is_html_ws);
        if let Some(before_slash) = trimmed.strip_suffix('/') {
            input = before_slash;
        }
    }
    let mut seen = [""; MAX_FAST_ATTRS];
    let mut count = 0usize;
    while !input.is_empty() {
        let first = *input.as_bytes().first()?;
        if !is_html_ws_byte(first) {
            return None;
        }
        input = input.trim_start_matches(is_html_ws);
        if input.is_empty() {
            break;
        }
        let name_end = input
            .bytes()
            .position(|b| b == b'=' || is_html_ws_byte(b))
            .unwrap_or(input.len());
        let (key, rest) = input.split_at(name_end);
        let key_first = *key.as_bytes().first()?;
        if !key_first.is_ascii_lowercase()
            || !key
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            || key == "xmlns"
            || key.starts_with("on")
        {
            return None;
        }
        if count >= MAX_FAST_ATTRS || seen[..count].contains(&key) {
            return None;
        }
        seen[count] = key;
        count += 1;

        match rest.as_bytes().first() {
            None => break,
            Some(&b) if is_html_ws_byte(b) => {
                input = rest;
            }
            Some(&b'=') => {
                let after_eq = &rest[1..];
                let delim = match after_eq.as_bytes().first()? {
                    b'"' => '"',
                    b'\'' => '\'',
                    _ => return None,
                };
                let (_val, after_quote) = after_eq[1..].split_once(delim)?;
                if let Some(&next_b) = after_quote.as_bytes().first() {
                    if !is_html_ws_byte(next_b) {
                        return None;
                    }
                }
                input = after_quote;
            }
            _ => return None,
        }
    }
    Some(())
}

/// Compile-time static atom lookup for our closed safe HTML tag allowlist,
/// avoiding dynamic `string_cache` hashing on every element.
#[inline]
fn fast_tag_local_name(tag: &str) -> LocalName {
    match tag {
        "div" => local_name!("div"),
        "span" => local_name!("span"),
        "p" => local_name!("p"),
        "a" => local_name!("a"),
        "li" => local_name!("li"),
        "ul" => local_name!("ul"),
        "ol" => local_name!("ol"),
        "button" => local_name!("button"),
        "input" => local_name!("input"),
        "header" => local_name!("header"),
        "footer" => local_name!("footer"),
        "section" => local_name!("section"),
        "article" => local_name!("article"),
        "main" => local_name!("main"),
        "nav" => local_name!("nav"),
        "aside" => local_name!("aside"),
        "h1" => local_name!("h1"),
        "h2" => local_name!("h2"),
        "h3" => local_name!("h3"),
        "h4" => local_name!("h4"),
        "h5" => local_name!("h5"),
        "h6" => local_name!("h6"),
        "form" => local_name!("form"),
        "label" => local_name!("label"),
        "select" => local_name!("select"),
        "option" => local_name!("option"),
        "optgroup" => local_name!("optgroup"),
        "fieldset" => local_name!("fieldset"),
        "legend" => local_name!("legend"),
        "img" => local_name!("img"),
        "br" => local_name!("br"),
        "hr" => local_name!("hr"),
        "b" => local_name!("b"),
        "i" => local_name!("i"),
        "em" => local_name!("em"),
        "strong" => local_name!("strong"),
        "u" => local_name!("u"),
        "s" => local_name!("s"),
        "small" => local_name!("small"),
        "code" => local_name!("code"),
        "mark" => local_name!("mark"),
        "sub" => local_name!("sub"),
        "sup" => local_name!("sup"),
        "time" => local_name!("time"),
        "abbr" => local_name!("abbr"),
        "kbd" => local_name!("kbd"),
        "samp" => local_name!("samp"),
        "var" => local_name!("var"),
        "output" => local_name!("output"),
        "blockquote" => local_name!("blockquote"),
        _ => LocalName::from(tag),
    }
}

/// Tiny stack-local cache for non-static attribute `LocalName`s (such as
/// repeated `data-*` and `aria-*` attributes) so document parsing avoids
/// repeated global `string_cache` mutex locks on every card/row.
struct AttrAtomCache<'a> {
    keys: [&'a str; 8],
    atoms: [LocalName; 8],
    len: usize,
    next_evict: usize,
}

impl<'a> AttrAtomCache<'a> {
    fn new() -> Self {
        Self {
            keys: [""; 8],
            atoms: std::array::from_fn(|_| local_name!("")),
            len: 0,
            next_evict: 0,
        }
    }

    #[inline]
    fn intern(&mut self, key: &'a str) -> LocalName {
        match key {
            "class" => return local_name!("class"),
            "id" => return local_name!("id"),
            "href" => return local_name!("href"),
            "type" => return local_name!("type"),
            "name" => return local_name!("name"),
            "value" => return local_name!("value"),
            "for" => return local_name!("for"),
            "placeholder" => return local_name!("placeholder"),
            "disabled" => return local_name!("disabled"),
            "src" => return local_name!("src"),
            "alt" => return local_name!("alt"),
            "style" => return local_name!("style"),
            "title" => return local_name!("title"),
            "target" => return local_name!("target"),
            "rel" => return local_name!("rel"),
            "selected" => return local_name!("selected"),
            "checked" => return local_name!("checked"),
            "label" => return local_name!("label"),
            "action" => return local_name!("action"),
            "method" => return local_name!("method"),
            "hidden" => return local_name!("hidden"),
            "tabindex" => return local_name!("tabindex"),
            _ => {}
        }
        for i in 0..self.len {
            if self.keys[i] == key {
                return self.atoms[i].clone();
            }
        }
        let atom = LocalName::from(key);
        let slot = if self.len < 8 {
            let s = self.len;
            self.len += 1;
            s
        } else {
            let s = self.next_evict;
            self.next_evict = (s + 1) & 7;
            s
        };
        self.keys[slot] = key;
        self.atoms[slot] = atom.clone();
        atom
    }
}

// Parse already-validated document attributes into `Vec<Attribute>` and return
// the index of any `id` attribute so callers avoid rescanning `attrs`.
fn element_attributes<'a>(
    mut suffix: &'a str,
    cache: &mut AttrAtomCache<'a>,
) -> (Vec<Attribute>, Option<usize>) {
    if suffix.is_empty() {
        return (Vec::new(), None);
    }
    let trimmed = suffix.trim_end_matches(is_html_ws);
    if let Some(before_slash) = trimmed.strip_suffix('/') {
        suffix = before_slash;
    }
    if suffix.trim_start_matches(is_html_ws).is_empty() {
        return (Vec::new(), None);
    }
    let mut out = Vec::with_capacity(2);
    let mut id_idx = None;
    while !suffix.is_empty() {
        suffix = suffix.trim_start_matches(is_html_ws);
        if suffix.is_empty() {
            break;
        }
        let name_end = suffix
            .bytes()
            .position(|b| b == b'=' || is_html_ws_byte(b))
            .unwrap_or(suffix.len());
        let (key, rest) = suffix.split_at(name_end);
        let (value, next) = match rest.as_bytes().first() {
            Some(&b'=') => {
                let after_eq = &rest[1..];
                let Some(delim) = after_eq.as_bytes().first().copied() else {
                    break;
                };
                let Some((val, after_quote)) = after_eq[1..].split_once(delim as char) else {
                    break;
                };
                (val, after_quote)
            }
            _ => ("", rest),
        };
        if id_idx.is_none() && key == "id" {
            id_idx = Some(out.len());
        }
        out.push(Attribute {
            name: QualName::new(None, Namespace::default(), cache.intern(key)),
            value: value.to_owned(),
        });
        suffix = next;
    }
    (out, id_idx)
}

fn validate_text_entities(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let rest = &bytes[i..];
            if rest.starts_with(b"&amp;") {
                i += 5;
            } else if rest.starts_with(b"&lt;") || rest.starts_with(b"&gt;") {
                i += 4;
            } else if rest.starts_with(b"&quot;") {
                i += 6;
            } else {
                return false;
            }
        } else {
            i += 1;
        }
    }
    true
}

fn decode_simple_text(source: &str) -> String {
    if !source.as_bytes().contains(&b'&') {
        return source.to_owned();
    }
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        if let Some(after) = tail.strip_prefix("&amp;") {
            out.push('&');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&lt;") {
            out.push('<');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&gt;") {
            out.push('>');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&quot;") {
            out.push('"');
            rest = after;
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

#[inline]
fn is_heading_tag(tag: &str) -> bool {
    matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

fn parse<const DOCUMENT: bool>(html: &str) -> Option<Tape<'_>> {
    // Leave BOM stripping, CR normalization, embedded null handling, and
    // fragment character references to the HTML tokenizer.
    if html.len() > OFFSET_MASK as usize
        || html.starts_with('\u{feff}')
        || html
            .as_bytes()
            .iter()
            .any(|&b| matches!(b, b'\r' | b'\0') || (!DOCUMENT && b == b'&'))
    {
        return None;
    }
    let mut entries = Vec::with_capacity((html.len() / 8).min(8192));
    let mut stack = [""; MAX_DEPTH];
    let mut depth: usize = 0;
    let mut parts = html.split('<');
    let leading = parts.next()?;
    if !leading.is_empty() {
        if DOCUMENT && leading.as_bytes().contains(&b'&') && !validate_text_entities(leading) {
            return None;
        }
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
        } else if DOCUMENT {
            let token_len = token.len();
            let split_at = token
                .bytes()
                .position(|b| is_html_ws_byte(b) || b == b'/')
                .unwrap_or(token_len);
            let (tag, suffix) = token.split_at(split_at);
            let open = &stack[..depth];
            if let Some(&top) = open.last() {
                if top == "option" {
                    return None;
                }
                if top == "optgroup" && tag != "option" {
                    return None;
                }
                if top == "select" && !matches!(tag, "option" | "optgroup") {
                    return None;
                }
            }
            let is_void = matches!(tag, "input" | "br" | "hr" | "img");
            if !suffix.is_empty() {
                if is_void && suffix == "/" {
                    // Self-closing void tag without whitespace (e.g. `<br/>`).
                } else {
                    validate_document_attrs(suffix, is_void)?;
                }
            }
            if is_void {
                if depth >= MAX_DEPTH {
                    return None;
                }
                entries.push(Entry::new(start, token_len, depth, tag.len()));
            } else {
                // Exact HTML5 open-element guards: bail to html5ever on any
                // implicit-close, active-formatting self-nesting, or foreign mode.
                match tag {
                    "span" | "b" | "i" | "em" | "strong" | "u" | "s" | "small" | "code"
                    | "mark" | "sub" | "sup" | "time" | "abbr" | "kbd" | "samp" | "var"
                    | "output" | "label" | "legend" => {}
                    "a" => {
                        if open.contains(&"a") {
                            return None;
                        }
                    }
                    "button" => {
                        if open.contains(&"button") {
                            return None;
                        }
                    }
                    "form" => {
                        if open.contains(&"p") || open.contains(&"form") {
                            return None;
                        }
                    }
                    "select" => {
                        if open.contains(&"select") {
                            return None;
                        }
                    }
                    "optgroup" => {
                        if open.last() != Some(&"select") {
                            return None;
                        }
                    }
                    "option" => {
                        if !matches!(open.last(), Some(&"select" | &"optgroup")) {
                            return None;
                        }
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        if open.contains(&"p") || open.iter().any(|&t| is_heading_tag(t)) {
                            return None;
                        }
                    }
                    "li" | "p" | "div" | "article" | "section" | "main" | "aside" | "nav"
                    | "ul" | "ol" | "header" | "footer" | "blockquote" | "fieldset" => {
                        if open.contains(&"p") || (tag == "li" && open.contains(&"li")) {
                            return None;
                        }
                    }
                    _ => return None,
                }
                *stack.get_mut(depth)? = tag;
                entries.push(Entry::new(start, token_len, depth, tag.len()));
                depth += 1;
            }
        } else {
            let token_len = token.len();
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
            if DOCUMENT && tail.as_bytes().contains(&b'&') && !validate_text_entities(tail) {
                return None;
            }
            entries.push(Entry::new(offset - tail.len(), tail.len(), depth, 0));
        }
    }
    (depth == 0).then_some(Tape { html, entries })
}

impl DomTree {
    pub(crate) fn try_parse_simple_document(html: &str) -> Option<Self> {
        let parts = document_parts(html)?;
        let entries = parse::<true>(parts.body)?;
        let tree = crate::tree_sink::parse_html_standard(parts.prefix);
        let target = tree.query_selector("body").ok()??;
        let connected = tree.with_node(target, |node| {
            node.connected && node.first_child.is_none() && node.last_child.is_none()
        })?;
        if !connected {
            return None;
        }
        tree.insert_simple_fragment::<true>(
            target,
            connected,
            entries,
            parts.trailing_ws_1,
            parts.trailing_ws_2,
        );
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
        self.insert_simple_fragment::<false>(target, connected, entries, "", "");
        true
    }

    fn insert_simple_fragment<const UNPUBLISHED: bool>(
        &self,
        target: NodeId,
        connected: bool,
        tape: Tape<'_>,
        trailing_ws_1: &str,
        trailing_ws_2: &str,
    ) {
        let Tape { html, entries } = tape;
        let has_trailing = !trailing_ws_1.is_empty() || !trailing_ws_2.is_empty();
        let count = entries.len();
        if count == 0 && !has_trailing {
            return;
        }
        let mut inner = self.inner.borrow_mut();
        let additional = (count + usize::from(has_trailing)).saturating_sub(inner.free_list.len());
        inner.nodes.reserve(additional);
        if UNPUBLISHED {
            debug_assert!(!self.form_cache_active());
            debug_assert!(inner.external_stylesheets.is_empty());
            self.parser_depth_cache.set(None);
        }

        // Every parent is the original element or a fresh node. No reparenting
        // or cycles are possible. Use the regular allocator for live fragments;
        // for unpublished freshly parsed shells (free_list empty, no observers,
        // no external sheets), construct and link directly into the reserved
        // arena in a single pass.
        let mut attr_cache = AttrAtomCache::new();
        let mut parents = [target; MAX_DEPTH + 1];
        if UNPUBLISHED && inner.free_list.is_empty() {
            for entry in entries {
                let depth = (entry.start_depth >> OFFSET_BITS) as usize;
                let parent = parents[depth];
                let parent_idx = parent.index();
                let source = entry.slice(html);
                let tag_len = (entry.end_tag_len >> OFFSET_BITS) as usize;
                let id = NodeId::new(inner.nodes.len() as u32);
                let old_last = inner
                    .nodes
                    .get(parent_idx)
                    .and_then(Option::as_ref)
                    .and_then(|p| p.last_child);
                let data = if tag_len != 0 {
                    let (name, suffix) = source.split_at(tag_len);
                    let local = fast_tag_local_name(name);
                    if !inner.element_names.contains(&local) {
                        inner.element_names.insert(local.clone());
                    }
                    let (attrs, id_idx) = element_attributes(suffix, &mut attr_cache);
                    if let Some(attr_idx) = id_idx {
                        if let Some(id_attr) = attrs.get(attr_idx) {
                            if inner.id_index.contains_key(&id_attr.value) {
                                inner.ambiguous_ids.insert(id_attr.value.clone());
                            } else {
                                inner.id_index.insert(id_attr.value.clone(), id);
                            }
                        }
                    }
                    parents[depth + 1] = id;
                    NodeData::Element {
                        name: QualName::new(None, ns!(html), local),
                        attrs,
                        template_contents: None,
                        mathml_annotation_xml_integration_point: false,
                    }
                } else {
                    NodeData::Text {
                        contents: decode_simple_text(source),
                    }
                };
                inner.nodes.push(Some(Node {
                    id,
                    connected,
                    parent: Some(parent),
                    first_child: None,
                    last_child: None,
                    prev_sibling: old_last,
                    next_sibling: None,
                    data,
                }));
                if let Some(old_last_id) = old_last {
                    let old_idx = old_last_id.index();
                    if let Some(Some(old_last_node)) = inner.nodes.get_mut(old_idx) {
                        old_last_node.next_sibling = Some(id);
                    }
                }
                if let Some(Some(parent_node)) = inner.nodes.get_mut(parent_idx) {
                    if parent_node.first_child.is_none() {
                        parent_node.first_child = Some(id);
                    }
                    parent_node.last_child = Some(id);
                }
            }
            // Match `new_node_inner` + `link_last_child` mutation_generation
            // (1 for allocation + 1 for link per node).
            self.mutation_generation
                .set(self.mutation_generation().wrapping_add(count as u64));
        } else {
            for entry in entries {
                let depth = (entry.start_depth >> OFFSET_BITS) as usize;
                let parent = parents[depth];
                let source = entry.slice(html);
                let tag_len = (entry.end_tag_len >> OFFSET_BITS) as usize;
                let id = if tag_len != 0 {
                    let (name, suffix) = source.split_at(tag_len);
                    let (attrs, _) = element_attributes(suffix, &mut attr_cache);
                    let element = self.new_node_inner(
                        &mut inner,
                        NodeData::Element {
                            name: QualName::new(None, ns!(html), fast_tag_local_name(name)),
                            attrs,
                            template_contents: None,
                            mathml_annotation_xml_integration_point: false,
                        },
                    );
                    parents[depth + 1] = element;
                    element
                } else {
                    let contents = if UNPUBLISHED {
                        decode_simple_text(source)
                    } else {
                        source.to_owned()
                    };
                    self.new_node_inner(&mut inner, NodeData::Text { contents })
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
        }
        let mut extra_links = 0u64;
        if has_trailing {
            let coalesced = inner
                .nodes
                .get(target.index())
                .and_then(Option::as_ref)
                .and_then(|node| node.last_child)
                .and_then(|last_id| inner.nodes.get_mut(last_id.index()))
                .and_then(Option::as_mut)
                .is_some_and(|last_node| {
                    if let NodeData::Text { contents } = &mut last_node.data {
                        contents.push_str(trailing_ws_1);
                        contents.push_str(trailing_ws_2);
                        true
                    } else {
                        false
                    }
                });
            if !coalesced {
                let mut contents = String::with_capacity(trailing_ws_1.len() + trailing_ws_2.len());
                contents.push_str(trailing_ws_1);
                contents.push_str(trailing_ws_2);
                let id = self.new_node_inner(&mut inner, NodeData::Text { contents });
                if UNPUBLISHED {
                    Self::link_last_child(&mut inner, target, id);
                } else {
                    self.append_fresh_child(&mut inner, target, id);
                }
                if let Some(Node {
                    connected: flag, ..
                }) = &mut inner.nodes[id.index()]
                {
                    *flag = connected;
                }
                extra_links = 1;
            }
        }
        if UNPUBLISHED {
            // A newly parsed shell cannot have observers, form caches or
            // fetched sheets. Preserve one generation increment per link.
            let total_links = (count as u64).wrapping_add(extra_links);
            self.mutation_generation.set(self.mutation_generation().wrapping_add(total_links));
            self.form_cache_generation.fetch_add(total_links, Ordering::Relaxed);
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
            "<head><style>/* <!-- */ body { color: red; }</style></head><body>text</body>",
            "<head><style>body { color: red; }</style > </head><body>text</body>",
            "<!-- <body> -->text",
            "<html><head><noscript><body>text",
            "<body><span class='two&amp;three'></span>",
            "<body><i data-x=\"v></i>",
            "<body><div data-x='val' onclick='f()'></div>",
            "<body><div class='a' class='b'></div></body>",
            "<body><div a='1'b='2'></div></body>",
            "<body><div class=unquoted></div></body>",
            "<body><div/></body>",
            "<body><a href='/1'><a href='/2'>nested</a></a></body>",
            "<body><button><button>nested</button></button></body>",
            "<body><form><form></form></form></body>",
            "<body><select><div>bad</div></select></body>",
            "<body><select><option><span>bad</span></option></select></body>",
            "<body><option>orphan</option></body>",
            "<body><h1><h2>nested</h2></h1></body>",
            "<body><p><h1>closes-p</h1></p></body>",
            "<body><p>ok &nbsp; entity</p></body>",
            "<body><p>numeric &#60; entity</p></body>",
            "<body><table><tr><td>x</td></tr></table></body>",
            "<body><svg></svg></body>",
            "<body><script>1</script></body>",
            "<body><template><div></div></template></body>",
            "<body><textarea>hello</textarea></body>",
        ] {
            assert!(
                DomTree::try_parse_simple_document(markup).is_none(),
                "{markup}"
            );
        }
    }

    #[test]
    fn simple_document_differential_parity_with_html5ever() {
        let cases = [
            "<body><div id='named'></div></body>",
            "<body><p class='x' data-a='b'></p></body>",
            "<body><p>text</p></body>\n</html>",
            "<body>\n<p>text</p>\n</body>\n</html>\n",
            concat!(
                "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n",
                "  <meta charset=\"utf-8\" />\n",
                "  <title>Catalog &amp; Portal</title>\n",
                "  <style>.top-nav > a { color: #fff; } .card[data-tier=\"premium\"] { border: 1px solid #000; }</style>\n",
                "</head>\n<body>\n",
                "  <header class=\"site-header\"><nav class=\"top-nav\"><a href=\"/home\" class=\"nav-link active\">Home</a></nav></header>\n",
                "  <main id=\"app\" class=\"container\">\n",
                "    <h1>Service Catalog &amp; Availability &lt;2026&gt; &quot;Live&quot;</h1>\n",
                "    <form id=\"filter-form\" class=\"filter-bar\">\n",
                "      <fieldset><legend>Filters</legend>\n",
                "        <label for=\"q\">Search</label>\n",
                "        <input id=\"q\" type=\"text\" name=\"q\" placeholder=\"Filter\" value=\"\" />\n",
                "        <select id=\"tier\" name=\"tier\">\n",
                "          <optgroup label=\"Plans\"><option value=\"std\">Standard</option><option value=\"pro\" selected>Pro</option></optgroup>\n",
                "        </select>\n",
                "        <br/>\n",
                "        <hr />\n",
                "        <img src=\"/icon.png\" alt=\"Icon\" />\n",
                "        <button type=\"submit\" class=\"btn\" data-testid=\"go\" aria-label=\"Go\" disabled>Apply</button>\n",
                "      </fieldset>\n",
                "    </form>\n",
                "    <section id=\"catalog\"><ul><li class=\"card\" data-index=\"0\"><h2>Item</h2><p>Desc</p></li></ul></section>\n",
                "  </main>\n",
                "  <footer><p>End</p></footer>\n",
                "</body>\n</html>",
            ),
        ];

        for html in cases {
            let fast = DomTree::try_parse_simple_document(html)
                .unwrap_or_else(|| panic!("expected fast path for: {html}"));
            let slow = crate::tree_sink::parse_html_standard(html);
            assert_eq!(fast.is_quirks(), slow.is_quirks(), "quirks mismatch: {html}");
            assert_eq!(
                fast.inner_html(fast.document()),
                slow.inner_html(slow.document()),
                "inner_html mismatch: {html}"
            );
            assert_eq!(
                fast.text_content(fast.document()),
                slow.text_content(slow.document()),
                "text_content mismatch: {html}"
            );
            assert_eq!(fast.len(), slow.len(), "len mismatch: {html}");

            // Verify every element's tag, attributes, and id_index match 1:1.
            let fast_nodes = fast.descendants(fast.document());
            let slow_nodes = slow.descendants(slow.document());
            assert_eq!(fast_nodes.len(), slow_nodes.len(), "descendant count mismatch");
            for (fid, sid) in fast_nodes.into_iter().zip(slow_nodes.into_iter()) {
                let fn_ = fast.get_node(fid).unwrap();
                let sn_ = slow.get_node(sid).unwrap();
                assert_eq!(fn_.as_element(), sn_.as_element());
                assert_eq!(fn_.attrs(), sn_.attrs());
                assert_eq!(fn_.text_content_of_text_node(), sn_.text_content_of_text_node());
                assert_eq!(fn_.connected, sn_.connected);
                if let Some(id_val) = fn_.get_attribute("id") {
                    assert_eq!(
                        fast.get_element_by_id(id_val).map(|n| fast.inner_html(n)),
                        slow.get_element_by_id(id_val).map(|n| slow.inner_html(n)),
                        "id_index mismatch for #{id_val}"
                    );
                }
            }
        }
    }
}
