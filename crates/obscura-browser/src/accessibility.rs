//! Shared accessibility names, visibility and control state for CDP and automation tools.

use std::collections::{HashMap, HashSet};

use obscura_dom::{DomTree, NodeData, NodeId};
use obscura_js::runtime::AccessibilityStyle;
use serde_json::{json, Value};

/// Build a CDP AXValue for a role type.
fn ax_value_role(role: &str) -> Value {
    json!({"type": "role", "value": role})
}

/// Build a CDP AXValue for a string type.
fn ax_value_string(s: &str) -> Value {
    json!({"type": "string", "value": s})
}

/// Build a CDP AXValue for a boolean type.
fn ax_value_boolean(b: bool) -> Value {
    json!({"type": "boolean", "value": b})
}

/// Build a CDP AXValue for an integer type.
fn ax_value_integer(i: u32) -> Value {
    json!({"type": "integer", "value": i})
}

/// Walk the full DOM tree and produce CDP Accessibility AXNode array.
#[cfg(test)]
fn build_ax_nodes(dom: &DomTree) -> Vec<Value> {
    build_ax_nodes_with_styles(dom, &HashMap::new())
}

/// Build the visible AX tree using optional computed styles from the renderer.
pub fn build_ax_nodes_with_styles(
    dom: &DomTree,
    styles: &HashMap<NodeId, AccessibilityStyle>,
) -> Vec<Value> {
    let mut nodes: Vec<Value> = Vec::new();
    let mut id_counter: u32 = 0;
    // Map DOM NodeId → AX string id, populated only for nodes actually in the AX tree
    let mut dom_to_ax: std::collections::HashMap<u32, String> = std::collections::HashMap::new();

    let document = dom.document();

    // Collect all DOM nodes in tree order (root + descendants)
    let mut all_dom_ids: Vec<NodeId> = vec![document];
    all_dom_ids.extend(dom.descendants(document));
    let context = AccessibilityContext::new(dom, &all_dom_ids, styles);

    // First pass: assign AX IDs only to nodes that will produce an AX node
    let mut eligible: Vec<NodeId> = Vec::new();
    for dom_id in &all_dom_ids {
        // Quick check without full build_ax_node (just role check to avoid borrow issues)
        if let Some(node) = dom.get_node(*dom_id) {
            let role = map_role(&node.data);
            if !role.is_empty() && !context.is_hidden(*dom_id) {
                id_counter += 1;
                dom_to_ax.insert(dom_id.raw(), id_counter.to_string());
                eligible.push(*dom_id);
            }
        }
    }

    // Second pass: build AXNode for eligible nodes
    for dom_id in &eligible {
        if let Some(ax) = build_ax_node(dom, *dom_id, &dom_to_ax, &context) {
            nodes.push(ax);
        }
    }

    let mut children: HashMap<String, Vec<Value>> = HashMap::new();
    for node in &nodes {
        if let Some(parent) = node["parentId"].as_str() {
            children
                .entry(parent.to_string())
                .or_default()
                .push(node["nodeId"].clone());
        }
    }
    for node in &mut nodes {
        if let Some(ids) = children.remove(node["nodeId"].as_str().unwrap()) {
            node["childIds"] = json!(ids);
        }
    }
    nodes
}

fn build_ax_node(
    dom: &DomTree,
    node_id: NodeId,
    dom_to_ax: &std::collections::HashMap<u32, String>,
    context: &AccessibilityContext,
) -> Option<Value> {
    let ax_id = dom_to_ax.get(&node_id.raw())?.clone();
    let mut ax_node = context.describe_node(dom, node_id)?;

    // Resolve parentId — walk DOM ancestors until we find one in the AX tree
    let parent_id: Option<String> = {
        let mut current = node_id;
        let mut result = None;
        loop {
            let next_parent = dom.with_node(current, |n| n.parent).flatten();
            match next_parent {
                Some(pid) => {
                    if let Some(ax_pid) = dom_to_ax.get(&pid.raw()) {
                        result = Some(ax_pid.clone());
                        break;
                    }
                    current = pid;
                }
                None => break,
            }
        }
        result
    };

    ax_node["nodeId"] = json!(ax_id);
    ax_node["ignored"] = json!(false);
    if let Some(ref pid) = parent_id {
        ax_node.as_object_mut().unwrap().insert("parentId".into(), json!(pid));
    }
    Some(ax_node)
}

/// Map HTML element tag to ARIA role value.
fn map_role(data: &NodeData) -> &'static str {
    match data {
        NodeData::Document => "RootWebArea",
        NodeData::Element { name, attrs, .. } => {
            let tag = name.local.as_ref();

            // Check explicit role attribute first
            if let Some(role_attr) = attrs.iter().find(|a| a.name.local.as_ref() == "role") {
                return match role_attr.value.as_str() {
                    "button" => "button",
                    "link" => "link",
                    "heading" => "heading",
                    "textbox" | "searchbox" => "textbox",
                    "checkbox" => "checkbox",
                    "radio" => "radio",
                    "listbox" => "listbox",
                    "combobox" => "combobox",
                    "list" => "list",
                    "listitem" => "listitem",
                    "navigation" => "navigation",
                    "banner" => "banner",
                    "main" => "main",
                    "complementary" => "complementary",
                    "contentinfo" => "contentinfo",
                    "form" => "form",
                    "table" => "table",
                    "row" => "row",
                    "cell" | "gridcell" => "cell",
                    "columnheader" => "columnheader",
                    "rowheader" => "rowheader",
                    "rowgroup" => "rowgroup",
                    "option" => "option",
                    "group" => "group",
                    "img" => "image",
                    "dialog" => "dialog",
                    "alert" => "alert",
                    "tab" => "tab",
                    "tablist" => "tablist",
                    "tabpanel" => "tabpanel",
                    "menu" => "menu",
                    "menuitem" => "menuitem",
                    "toolbar" => "toolbar",
                    "separator" => "separator",
                    "presentation" | "none" => {
                        // presentation/none roles get the role but content is still in tree
                        "presentation"
                    }
                    _ => "generic",
                };
            }

            match tag {
                "a" => {
                    if attrs.iter().any(|a| a.name.local.as_ref() == "href") {
                        "link"
                    } else {
                        "generic"
                    }
                }
                "button" | "summary" => "button",
                "input" => {
                    let type_attr = attrs
                        .iter()
                        .find(|a| a.name.local.as_ref() == "type")
                        .map(|a| a.value.as_str())
                        .unwrap_or("text");
                    match type_attr {
                        "submit" | "reset" | "button" | "image" => "button",
                        "checkbox" => "checkbox",
                        "radio" => "radio",
                        "range" => "slider",
                        "number" => "spinbutton",
                        "search" => "searchbox",
                        _ => "textbox",
                    }
                }
                "textarea" => "textbox",
                "select" => {
                    // A list box only when it shows more than one row; a
                    // size of 1, 0 or anything that is not a number is the
                    // collapsed control.
                    if attrs.iter().any(|a| {
                        a.name.local.as_ref() == "multiple"
                            || (a.name.local.as_ref() == "size"
                                && a.value.trim().parse::<u32>().is_ok_and(|size| size > 1))
                    }) {
                        "listbox"
                    } else {
                        "combobox"
                    }
                }
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading",
                "img" | "svg" => "image",
                "ul" | "ol" | "menu" => "list",
                "li" => "listitem",
                "table" => "table",
                "tr" => "row",
                // Chrome exposes a header and a footer group. A body group
                // adds nothing to the rows it holds and is left out.
                "thead" | "tfoot" => "rowgroup",
                // A header cell's role depends on its row; see `role_of`.
                "td" | "th" => "cell",
                "option" => "option",
                "optgroup" => "group",
                "nav" => "navigation",
                "header" => "banner",
                "main" => "main",
                "footer" => "contentinfo",
                "form" => "form",
                "dialog" => "dialog",
                "hr" => "separator",
                "label" => "LabelText",
                "article" => "article",
                "aside" => "complementary",
                "section" => "region",
                "figure" => "figure",
                "figcaption" => "StaticText",
                "p" | "div" | "span" | "pre" | "blockquote" | "code"
                | "em" | "strong" | "b" | "i" | "u" | "s" | "small"
                | "sub" | "sup" | "mark" | "del" | "ins" => "generic",
                "iframe" => "Iframe",
                _ => "generic",
            }
        }
        NodeData::Text { .. } => "StaticText",
        NodeData::Doctype { .. } | NodeData::Comment { .. } | NodeData::ProcessingInstruction { .. } => {
            ""
        }
    }
}

/// The role of a node in its place in the tree. Only a `<th>` needs more than
/// `map_role`: it is a row header when its `scope` says so, or when it shares
/// its row with a data cell, and a column header otherwise.
fn role_of(dom: &DomTree, node: &obscura_dom::Node) -> &'static str {
    let role = map_role(&node.data);
    if role != "cell" || tag(node) != "th" || node.get_attribute("role").is_some() {
        return role;
    }
    match node.get_attribute("scope").map(str::to_ascii_lowercase).as_deref() {
        Some("row" | "rowgroup") => return "rowheader",
        Some("col" | "colgroup") => return "columnheader",
        _ => {}
    }
    // A data cell with nothing in it, such as the corner cell above a
    // column of row headers, does not make its row a row of data.
    let beside_data_cell = node.parent.is_some_and(|row| {
        dom.children(row).into_iter().any(|id| {
            dom.with_node(id, |sibling| tag(sibling) == "td").unwrap_or(false) && !dom.children(id).is_empty()
        })
    });
    if beside_data_cell { "rowheader" } else { "columnheader" }
}

/// The `<select>` that owns an `<option>`, if any.
fn owning_select(dom: &DomTree, option: NodeId) -> Option<NodeId> {
    let mut current = dom.with_node(option, |node| node.parent).flatten();
    while let Some(id) = current {
        let node = dom.get_node(id)?;
        match tag(&node) {
            "select" => return Some(id),
            "optgroup" => current = node.parent,
            _ => return None,
        }
    }
    None
}

/// Whether a select shows a list instead of a single collapsed row.
fn is_list_select(select: &obscura_dom::Node) -> bool {
    select.get_attribute("multiple").is_some()
        || select.get_attribute("size").and_then(|size| size.trim().parse::<u32>().ok()).is_some_and(|size| size > 1)
}

/// Whether an option cannot be chosen: disabled itself, or through its
/// group or its select.
fn option_disabled(dom: &DomTree, option: &obscura_dom::Node) -> bool {
    if option.get_attribute("disabled").is_some() {
        return true;
    }
    let mut current = option.parent;
    while let Some(id) = current {
        let Some(node) = dom.get_node(id) else { return false };
        match tag(&node) {
            "optgroup" | "select" if node.get_attribute("disabled").is_some() => return true,
            "optgroup" => current = node.parent,
            _ => return false,
        }
    }
    false
}

/// Whether an option or option group belongs to a select that shows a single
/// collapsed row. Such a select renders none of its options, and offers all
/// of them.
fn in_collapsed_select(dom: &DomTree, node: &obscura_dom::Node) -> bool {
    let select = match tag(node) {
        "option" => owning_select(dom, node.id),
        "optgroup" => node.parent.filter(|parent| dom.with_node(*parent, |parent| tag(parent) == "select").unwrap_or(false)),
        _ => None,
    };
    select.and_then(|id| dom.get_node(id)).is_some_and(|select| !is_list_select(&select))
}

/// The options of a select that are selected. Script keeps the `selected`
/// attribute in step with `option.selected`. A select that takes one value
/// keeps the last option marked; with none marked, a collapsed select shows
/// the option its value names, or else its first option that can be chosen.
fn selected_options(dom: &DomTree, select: &obscura_dom::Node) -> Vec<NodeId> {
    let options: Vec<_> = dom
        .select_options(select.id)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| dom.get_node(id))
        .collect();
    let marked: Vec<NodeId> = options
        .iter()
        .filter(|option| option.get_attribute("selected").is_some())
        .map(|option| option.id)
        .collect();
    if select.get_attribute("multiple").is_some() {
        return marked;
    }
    if let Some(last) = marked.last() {
        return vec![*last];
    }
    if is_list_select(select) {
        return Vec::new();
    }
    if let Some(value) = dom.form_control_state(select.id).and_then(|state| state.value) {
        let option_value = |node: &obscura_dom::Node| {
            node.get_attribute("value").map(str::to_string).unwrap_or_else(|| flat_string(&dom.text_content(node.id)))
        };
        if let Some(named) = options.iter().find(|option| option_value(option) == value) {
            return vec![named.id];
        }
    }
    options
        .iter()
        .find(|option| !option_disabled(dom, option))
        .map(|first| vec![first.id])
        .unwrap_or_default()
}

#[derive(Clone, Copy, Default)]
struct Visibility {
    subtree_hidden: bool,
    visibility_hidden: bool,
}

/// Names and visibility for one unchanged document, without AX node serialization.
pub struct AccessibilityContext {
    visibility: HashMap<NodeId, Visibility>,
    elements_by_id: HashMap<String, NodeId>,
    labels: HashMap<NodeId, Vec<NodeId>>,
    /// The selected options of each select asked about, worked out once per
    /// select instead of once per option.
    selected_by_select: std::cell::RefCell<HashMap<NodeId, std::collections::HashSet<NodeId>>>,
}

impl AccessibilityContext {
    fn option_is_selected(&self, dom: &DomTree, select: NodeId, option: NodeId) -> bool {
        if let Some(known) = self.selected_by_select.borrow().get(&select) {
            return known.contains(&option);
        }
        let selected: std::collections::HashSet<NodeId> = dom.get_node(select)
            .map(|select| selected_options(dom, &select).into_iter().collect())
            .unwrap_or_default();
        let is_selected = selected.contains(&option);
        self.selected_by_select.borrow_mut().insert(select, selected);
        is_selected
    }

    pub fn for_document(dom: &DomTree, styles: &HashMap<NodeId, AccessibilityStyle>) -> Self {
        let mut ids = vec![dom.document()];
        ids.extend(dom.descendants(dom.document()));
        Self::new(dom, &ids, styles)
    }

    /// Describe only the requested visible node; CDP adds tree links separately.
    pub fn describe_node(&self, dom: &DomTree, id: NodeId) -> Option<Value> {
        if self.is_hidden(id) { return None; }
        let node = dom.get_node(id)?;
        let role = role_of(dom, &node);
        if role.is_empty() { return None; }
        let mut result = json!({"backendDOMNodeId":id.raw(),"role":ax_value_role(role)});
        if let Some(name) = compute_name(dom, &node, self) { result["name"] = ax_value_string(&name); }
        if let Some(value) = compute_value(dom, &node) { result["value"] = ax_value_string(&value); }
        let properties = compute_properties(dom, &node, self);
        if !properties.is_empty() { result["properties"] = json!(properties); }
        Some(result)
    }

    fn new(dom: &DomTree, ids: &[NodeId], styles: &HashMap<NodeId, AccessibilityStyle>) -> Self {
        let mut context = Self {
            visibility: HashMap::new(),
            elements_by_id: HashMap::new(),
            labels: HashMap::new(),
            selected_by_select: Default::default(),
        };
        for id in ids {
            let Some(node) = dom.get_node(*id) else {
                continue;
            };
            let parent = node
                .parent
                .and_then(|id| context.visibility.get(&id))
                .copied()
                .unwrap_or_default();
            let style = styles.get(id).copied().unwrap_or_default();
            // A collapsed select does not render its options, yet they are
            // what the control offers, and assistive technology lists them.
            // Its options are still offered, hidden ones included, as Chrome
            // lists them. The options of a list box have no boxes here
            // either, so only the hidden attribute can take one out of it.
            let offered_unrendered = in_collapsed_select(dom, &node);
            let unrendered = style.display_none && !matches!(tag(&node), "option" | "optgroup");
            let hidden = (node.get_attribute("hidden").is_some() && !offered_unrendered)
                || node
                    .get_attribute("aria-hidden")
                    .is_some_and(|value| value.eq_ignore_ascii_case("true"))
                || matches!(
                    tag(&node),
                    "head" | "script" | "style" | "template" | "noscript"
                )
                || (tag(&node) == "input" && input_type(&node) == "hidden");
            context.visibility.insert(
                *id,
                Visibility {
                    subtree_hidden: parent.subtree_hidden || hidden || unrendered,
                    visibility_hidden: style.visibility_hidden.unwrap_or(parent.visibility_hidden),
                },
            );
            if let Some(value) = node.get_attribute("id").filter(|value| !value.is_empty()) {
                context
                    .elements_by_id
                    .entry(value.to_string())
                    .or_insert(*id);
            }
        }
        for id in ids {
            let Some(node) = dom.get_node(*id) else {
                continue;
            };
            if tag(&node) != "label" {
                continue;
            }
            let control = if let Some(target) = node.get_attribute("for") {
                context
                    .elements_by_id
                    .get(target)
                    .copied()
                    .filter(|id| dom.get_node(*id).is_some_and(|node| is_labelable(&node)))
            } else {
                dom.descendants(*id)
                    .into_iter()
                    .find(|id| dom.get_node(*id).is_some_and(|node| is_labelable(&node)))
            };
            if let Some(control) = control {
                context.labels.entry(control).or_default().push(*id);
            }
        }
        context
    }

    pub fn is_hidden(&self, id: NodeId) -> bool {
        self.visibility
            .get(&id)
            .is_some_and(|state| state.subtree_hidden || state.visibility_hidden)
    }
}

fn tag(node: &obscura_dom::Node) -> &str {
    node.as_element()
        .map(|name| name.local.as_ref())
        .unwrap_or("")
}

fn input_type(node: &obscura_dom::Node) -> String {
    node.get_attribute("type")
        .unwrap_or("text")
        .to_ascii_lowercase()
}

fn is_labelable(node: &obscura_dom::Node) -> bool {
    matches!(
        tag(node),
        "button" | "meter" | "output" | "progress" | "select" | "textarea"
    ) || (tag(node) == "input" && input_type(node) != "hidden")
}

fn is_nested_control(node: &obscura_dom::Node) -> bool {
    matches!(
        tag(node),
        "input" | "textarea" | "select" | "button" | "summary" | "iframe"
    ) || contenteditable_keyword(node) == Some(true)
        || matches!(
            map_role(&node.data),
            "button"
                | "textbox"
                | "searchbox"
                | "checkbox"
                | "radio"
                | "listbox"
                | "combobox"
                | "slider"
                | "spinbutton"
                | "menuitem"
                | "tab"
        )
}

fn flat_string(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn nonempty(value: &str) -> Option<String> {
    let value = flat_string(value);
    (!value.is_empty()).then_some(value)
}

fn text_alternative(node: &obscura_dom::Node) -> Option<String> {
    if let Some(label) = node.get_attribute("aria-label").and_then(nonempty) {
        return Some(label);
    }
    if tag(node) == "img" || (tag(node) == "input" && input_type(node) == "image") {
        return node.get_attribute("alt").map(flat_string);
    }
    if tag(node) == "input" {
        match input_type(node).as_str() {
            "button" => return node.get_attribute("value").and_then(nonempty),
            "submit" => {
                return Some(
                    node.get_attribute("value")
                        .map(flat_string)
                        .unwrap_or_else(|| "Submit".into()),
                )
            }
            "reset" => {
                return Some(
                    node.get_attribute("value")
                        .map(flat_string)
                        .unwrap_or_else(|| "Reset".into()),
                )
            }
            _ => {}
        }
    }
    None
}

fn content_name(
    dom: &DomTree,
    root: NodeId,
    context: &AccessibilityContext,
    include_hidden: bool,
) -> String {
    let mut text = String::new();
    let mut pending = vec![(root, false)];
    while let Some((id, end_block)) = pending.pop() {
        if end_block {
            text.push(' ');
            continue;
        }
        let Some(node) = dom.get_node(id) else {
            continue;
        };
        if !include_hidden
            && context
                .visibility
                .get(&id)
                .is_some_and(|state| state.subtree_hidden)
        {
            continue;
        }
        if matches!(tag(&node), "script" | "style" | "template" | "noscript") {
            continue;
        }
        if id != root && is_nested_control(&node) {
            continue;
        }
        let hidden = !include_hidden && context.is_hidden(id);
        if let NodeData::Text { contents } = &node.data {
            if !hidden {
                text.push_str(contents);
            }
            continue;
        }
        if !hidden {
            if let Some(alternative) = text_alternative(&node) {
                text.push(' ');
                text.push_str(&alternative);
                text.push(' ');
                continue;
            }
        }
        let block = matches!(
            tag(&node),
            "br" | "p" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
        );
        if block {
            text.push(' ');
            pending.push((id, true));
        }
        pending.extend(dom.children(id).into_iter().rev().map(|id| (id, false)));
    }
    flat_string(&text)
}

/// Compute the accessible name for a node.
fn compute_name(dom: &DomTree, node: &obscura_dom::Node, context: &AccessibilityContext) -> Option<String> {
    if let NodeData::Text { contents } = &node.data {
        return nonempty(contents);
    }
    if let Some(labelledby) = node.get_attribute("aria-labelledby") {
        let mut seen = HashSet::new();
        let references: Vec<_> = labelledby
            .split_whitespace()
            .filter_map(|id| context.elements_by_id.get(id).copied())
            .filter(|id| seen.insert(*id))
            .collect();
        if !references.is_empty() {
            let parts: Vec<_> = references
                .into_iter()
                .map(|id| {
                    if let Some(alternative) =
                        dom.get_node(id).and_then(|node| text_alternative(&node))
                    {
                        return alternative;
                    }
                    let text = content_name(dom, id, context, context.is_hidden(id));
                    if !text.is_empty() {
                        return text;
                    }
                    dom.get_node(id)
                        .and_then(|node| node.get_attribute("title").and_then(nonempty))
                        .unwrap_or_default()
                })
                .collect();
            return Some(flat_string(&parts.join(" ")));
        }
    }
    if let Some(label) = node.get_attribute("aria-label").and_then(nonempty) {
        return Some(label);
    }
    if let Some(labels) = context.labels.get(&node.id) {
        let parts: Vec<_> = labels
            .iter()
            .map(|id| content_name(dom, *id, context, context.is_hidden(*id)))
            .collect();
        if let Some(name) = nonempty(&parts.join(" ")) {
            return Some(name);
        }
    }
    if let Some(alternative) = text_alternative(node) {
        return Some(alternative);
    }
    if matches!(tag(node), "optgroup" | "option") {
        // An option's label attribute replaces its text.
        if let Some(label) = node.get_attribute("label").and_then(nonempty) {
            return Some(label);
        }
        if tag(node) == "optgroup" { return None; }
    }
    if matches!(
        role_of(dom, node),
        "button"
            | "link"
            | "heading"
            | "checkbox"
            | "radio"
            | "menuitem"
            | "tab"
            | "cell"
            | "columnheader"
            | "rowheader"
            | "option"
            | "row"
            | "LabelText"
            | "StaticText"
    ) {
        if let Some(name) = nonempty(&content_name(dom, node.id, context, false)) {
            return Some(name);
        }
    }
    if let Some(title) = node.get_attribute("title").and_then(nonempty) {
        return Some(title);
    }
    if matches!(tag(node), "input" | "textarea") {
        return node.get_attribute("placeholder").and_then(nonempty);
    }
    None
}

/// Compute the accessible value for a node (e.g., current input value).
fn compute_value(dom: &DomTree, node: &obscura_dom::Node) -> Option<String> {
    if let NodeData::Element { name, attrs, .. } = &node.data {
        let tag = name.local.as_ref();
        if tag == "input" || tag == "textarea" || tag == "select" {
            if tag == "input" && input_type(node) == "password" {
                return None;
            }
            if let Some(value) = dom.form_control_state(node.id).and_then(|state| state.value) {
                return Some(value);
            }
            return attrs
                .iter()
                .find(|a| a.name.local.as_ref() == "value")
                .map(|a| a.value.clone());
        }

        if is_content_editing_host(dom, node) {
            return Some(dom.text_content(node.id));
        }
    }
    None
}

fn contenteditable_keyword(node: &obscura_dom::Node) -> Option<bool> {
    let NodeData::Element { attrs, .. } = &node.data else {
        return None;
    };
    let value = &attrs
        .iter()
        .find(|attr| attr.name.local.as_ref() == "contenteditable")?
        .value;

    if value.is_empty()
        || value.eq_ignore_ascii_case("true")
        || value.eq_ignore_ascii_case("plaintext-only")
    {
        Some(true)
    } else if value.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

fn is_effectively_contenteditable(dom: &DomTree, node_id: NodeId) -> bool {
    let mut current = Some(node_id);
    while let Some(id) = current {
        let Some(node) = dom.get_node(id) else {
            return false;
        };
        if let Some(editable) = contenteditable_keyword(&node) {
            return editable;
        }
        current = node.parent;
    }
    false
}

fn is_content_editing_host(dom: &DomTree, node: &obscura_dom::Node) -> bool {
    is_effectively_contenteditable(dom, node.id)
        && node
            .parent
            .is_none_or(|parent| !is_effectively_contenteditable(dom, parent))
}

/// Compute accessibility properties for a node.
fn compute_properties(dom: &DomTree, node: &obscura_dom::Node, context: &AccessibilityContext) -> Vec<Value> {
    if let NodeData::Element { name, attrs, .. } = &node.data {
        let tag = name.local.as_ref();
        let mut props = Vec::new();

        // focusable
        let focusable = matches!(
            tag,
            "a" | "button" | "input" | "select" | "textarea" | "details" | "summary"
        ) || attrs.iter().any(|a| {
            let an = a.name.local.as_ref();
            an == "tabindex" || an == "contenteditable"
        });
        if focusable {
            props.push(json!({"name": "focusable", "value": ax_value_boolean(true)}));
        }

        // editable
        if tag == "input" || tag == "textarea"
            || attrs
                .iter()
                .any(|a| a.name.local.as_ref() == "contenteditable" && a.value != "false")
        {
            props.push(json!({"name": "editable", "value": ax_value_boolean(true)}));
        }

        if tag == "input" && matches!(input_type(node).as_str(), "checkbox" | "radio") {
            let checked = if input_type(node) == "checkbox" && dom.form_control_indeterminate(node.id) {
                json!("mixed")
            } else {
                json!(dom.form_control_checked(node.id).unwrap_or_else(|| node.get_attribute("checked").is_some()))
            };
            props.push(json!({"name":"checked","value":{"type":"tristate","value":checked}}));
        } else if let Some(checked) = node.get_attribute("aria-checked") {
            let value = match checked {
                "true" => Some(json!(true)),
                "false" => Some(json!(false)),
                "mixed" if map_role(&node.data) == "checkbox" => Some(json!("mixed")),
                _ => None,
            };
            if let Some(value) = value {
                props.push(json!({"name":"checked","value":{"type":"tristate","value":value}}));
            }
        }

        // disabled
        let native_option = tag == "option" && node.get_attribute("role").is_none();
        if tag == "optgroup" {
            // A disabled group disables its options; Chrome states it on them.
        } else if node.get_attribute("disabled").is_some() || (native_option && option_disabled(dom, node)) {
            props.push(json!({"name": "disabled", "value": ax_value_boolean(true)}));
        } else if let Some(value) = node.get_attribute("aria-disabled").filter(|value| matches!(*value, "true" | "false")) {
            props.push(json!({"name":"disabled","value":ax_value_boolean(value == "true")}));
        }
        for (property, attribute) in [("expanded", "aria-expanded"), ("selected", "aria-selected"), ("pressed", "aria-pressed")] {
            if let Some(value) = node.get_attribute(attribute).filter(|value| matches!(*value, "true" | "false")) {
                props.push(json!({"name":property,"value":ax_value_boolean(value == "true")}));
            }
        }

        // What a native select and its options state about themselves.
        if tag == "select" && node.get_attribute("role").is_none() {
            if is_list_select(node) {
                let multiple = node.get_attribute("multiple").is_some();
                props.push(json!({"name": "multiselectable", "value": ax_value_boolean(multiple)}));
            } else {
                props.push(json!({"name": "hasPopup", "value": {"type": "token", "value": "menu"}}));
                if node.get_attribute("aria-expanded").is_none() {
                    props.push(json!({"name": "expanded", "value": ax_value_boolean(false)}));
                }
            }
        }
        if native_option && !option_disabled(dom, node) && node.get_attribute("aria-selected").is_none() {
            let selected = owning_select(dom, node.id).is_some_and(|select| context.option_is_selected(dom, select, node.id));
            props.push(json!({"name": "selected", "value": ax_value_boolean(selected)}));
        }

        // level for headings
        if let Some(level) = tag.strip_prefix('h').and_then(|s| s.parse::<u32>().ok()) {
            if level >= 1 && level <= 6 {
                props.push(json!({"name": "level", "value": ax_value_integer(level)}));
            }
        }

        // required
        if node.get_attribute("required").is_some() {
            props.push(json!({"name": "required", "value": ax_value_boolean(true)}));
        } else if let Some(value) = node.get_attribute("aria-required").filter(|value| matches!(*value, "true" | "false")) {
            props.push(json!({"name":"required","value":ax_value_boolean(value == "true")}));
        }

        // multiline for textarea
        if tag == "textarea" {
            props.push(json!({"name": "multiline", "value": ax_value_boolean(true)}));
        }

        props
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use obscura_dom::parse_html;

    #[test]
    fn live_control_state_overrides_initial_attributes() {
        let dom = parse_html("<input id=c type=checkbox checked><input id=f value=old><input id=p type=password value=secret>");
        let checkbox = dom.get_element_by_id("c").unwrap();
        dom.update_form_control_state(checkbox, |state| state.checked = Some(false));
        dom.update_form_control_state(dom.get_element_by_id("f").unwrap(), |state| state.value = Some("fresh".into()));
        let nodes = build_ax_nodes(&dom);
        let node = ax_node_for(&nodes, checkbox);
        let checked = node["properties"].as_array().unwrap().iter().find(|property| property["name"] == "checked").unwrap();
        assert_eq!(checked["value"]["value"], json!(false));
        assert_ax_value(&nodes, &dom, "f", Some("fresh"));
        assert_ax_value(&nodes, &dom, "p", None);
        dom.update_form_control_state(checkbox, |state| state.indeterminate = true);
        let nodes = build_ax_nodes(&dom);
        let mixed = ax_node_for(&nodes, checkbox)["properties"].as_array().unwrap().iter()
            .find(|property| property["name"] == "checked").unwrap();
        assert_eq!(mixed["value"]["value"], json!("mixed"));
    }

    #[test]
    fn aria_control_states_preserve_false_and_mixed_values() {
        let dom = parse_html("<div id=tab role=tab aria-selected=true></div><div id=field role=textbox aria-required=false></div><button id=exp aria-expanded=false aria-pressed=true aria-disabled=false></button><div id=mixed role=checkbox aria-checked=mixed></div>");
        let nodes = build_ax_nodes(&dom);
        for (id, name, expected) in [("tab", "selected", json!(true)), ("field", "required", json!(false)), ("exp", "expanded", json!(false)), ("exp", "pressed", json!(true)), ("exp", "disabled", json!(false)), ("mixed", "checked", json!("mixed"))] {
            let node = ax_node_for(&nodes, dom.get_element_by_id(id).unwrap());
            let property = node["properties"].as_array().unwrap().iter().find(|property| property["name"] == name)
                .unwrap_or_else(|| panic!("missing {name} for #{id}"));
            assert_eq!(property["value"]["value"], expected, "#{id}: {name}");
        }
    }

    fn ax_node_for<'a>(nodes: &'a [Value], backend_node_id: NodeId) -> &'a Value {
        nodes
            .iter()
            .find(|node| node["backendDOMNodeId"] == backend_node_id.raw())
            .expect("element is present in the AX tree")
    }

    fn assert_ax_value(nodes: &[Value], dom: &DomTree, id: &str, expected: Option<&str>) {
        let node = ax_node_for(nodes, dom.get_element_by_id(id).unwrap());
        assert_eq!(
            node.get("value").and_then(|value| value["value"].as_str()),
            expected,
            "unexpected AX value for #{id}"
        );
    }

    fn assert_name(dom: &DomTree, id: &str, expected: Option<&str>) {
        let nodes = build_ax_nodes(dom);
        let node = ax_node_for(&nodes, dom.get_element_by_id(id).unwrap());
        assert_eq!(
            node.get("name").and_then(|name| name["value"].as_str()),
            expected,
            "#{id}"
        );
    }

    #[test]
    fn names_from_content_preserve_inline_words_and_normalize_whitespace() {
        let dom = parse_html(
            r#"<button id="button" title="tooltip"> Save <b>changes</b> now </button>
            <a id="link" href="/">Read <span>the <em>docs</em></span></a>
            <h2 id="heading">Access<b>ibility</b>   test</h2>
            <div id="generic">Do not duplicate all descendant text</div>"#,
        );
        assert_name(&dom, "button", Some("Save changes now"));
        assert_name(&dom, "link", Some("Read the docs"));
        assert_name(&dom, "heading", Some("Accessibility test"));
        assert_name(&dom, "generic", None);
    }

    #[test]
    fn html_labels_follow_control_association_and_document_order() {
        let dom = parse_html(
            r#"<label for="email"> Work <b>email</b> </label>
            <input id="email" placeholder="fallback"><label for="email">address</label>
            <label>Accept <span>terms</span><input id="accept" type="checkbox"></label>
            <label for="email">Elsewhere<input id="wrong"></label>
            <label>First<input id="first"><input id="second"></label>
            <label for="missing">No association<input id="missing-for"></label>"#,
        );
        assert_name(&dom, "email", Some("Work email address Elsewhere"));
        assert_name(&dom, "accept", Some("Accept terms"));
        assert_name(&dom, "wrong", None);
        assert_name(&dom, "first", Some("First"));
        assert_name(&dom, "second", None);
        assert_name(&dom, "missing-for", None);
    }

    #[test]
    fn aria_labelledby_precedes_aria_label_and_native_names() {
        let dom = parse_html(
            r#"<span id="one">First</span><span id="two">Second</span>
            <label for="target">Native</label>
            <button id="target" aria-labelledby="two missing one two" aria-label="ARIA">Content</button>
            <button id="invalid" aria-labelledby="missing" aria-label=" ARIA   fallback ">Content</button>
            <button id="blank" aria-label="  ">Content</button>
            <span id="empty"></span><button id="empty-ref" aria-labelledby="empty" aria-label="fallback">Content</button>
            <button id="self" aria-labelledby="self one" aria-label="Self">Content</button>
            <span id="cycle-a" aria-labelledby="cycle-b">A</span><span id="cycle-b" aria-labelledby="cycle-a">B</span>
            <button id="cycle" aria-labelledby="cycle-a">Content</button>"#,
        );
        assert_name(&dom, "target", Some("Second First"));
        assert_name(&dom, "invalid", Some("ARIA fallback"));
        assert_name(&dom, "blank", Some("Content"));
        assert_name(&dom, "empty-ref", Some(""));
        assert_name(&dom, "self", Some("Self First"));
        assert_name(&dom, "cycle", Some("A"));
    }

    #[test]
    fn hidden_references_name_controls_without_exposing_hidden_nodes() {
        let dom = parse_html(
            r#"<span id="hidden" hidden>Hidden <span hidden>reference</span></span>
            <span id="visible">Visible <span hidden>noise</span></span>
            <button id="referenced" aria-labelledby="hidden visible">Content</button>
            <label hidden for="native">Hidden native</label><input id="native">
            <button id="content">Shown<span aria-hidden="true"> noise</span><script>noise</script></button>"#,
        );
        assert_name(&dom, "referenced", Some("Hidden reference Visible"));
        assert_name(&dom, "native", Some("Hidden native"));
        assert_name(&dom, "content", Some("Shown"));
        let nodes = build_ax_nodes(&dom);
        let hidden = dom.get_element_by_id("hidden").unwrap();
        assert!(!nodes
            .iter()
            .any(|node| node["backendDOMNodeId"] == hidden.raw()));
    }

    #[test]
    fn aria_references_preserve_link_text() {
        let dom = parse_html(
            r#"<span id="label">Read <a href="/terms">terms</a><a href="/secret" hidden> secret</a></span>
            <button id="native-link" aria-labelledby="label" aria-label="Fallback">Continue</button>
            <span id="role-label">Review <span role="link">privacy</span></span>
            <button id="role-link" aria-labelledby="role-label">Continue</button>
            <span id="hidden-label" hidden>Read <a href="/terms" hidden>hidden terms</a></span>
            <button id="hidden-link" aria-labelledby="hidden-label">Continue</button>"#,
        );
        assert_name(&dom, "native-link", Some("Read terms"));
        assert_name(&dom, "role-link", Some("Review privacy"));
        assert_name(&dom, "hidden-link", Some("Read hidden terms"));
    }

    #[test]
    fn native_labels_preserve_link_text() {
        let dom = parse_html(
            r#"<label for="explicit">Read <a href="/terms">terms</a> and <span role="link">privacy</span></label>
            <input id="explicit">
            <label>Accept <a href="/terms">terms</a> and <span role="link">privacy</span><input id="implicit" type="checkbox"></label>
            <label for="hidden" hidden>Read <a href="/terms" hidden>hidden terms</a></label><input id="hidden">"#,
        );
        assert_name(&dom, "explicit", Some("Read terms and privacy"));
        assert_name(&dom, "implicit", Some("Accept terms and privacy"));
        assert_name(&dom, "hidden", Some("Read hidden terms"));
    }

    #[test]
    fn nested_buttons_remain_excluded_from_content_names() {
        let dom = parse_html(
            r#"<button id="outer">Outer</button><button id="inner" role="link">Nested action</button>"#,
        );
        let outer = dom.get_element_by_id("outer").unwrap();
        let inner = dom.get_element_by_id("inner").unwrap();
        dom.append_child(outer, inner);
        assert_eq!(dom.get_node(inner).unwrap().parent, Some(outer));
        assert_name(&dom, "outer", Some("Outer"));
        assert_name(&dom, "inner", Some("Nested action"));
    }

    #[test]
    fn nested_controls_do_not_pollute_labels_or_content_names() {
        let dom = parse_html(
            r#"<label for="field">Account <a href="/">Help</a><select><option>Noise</option></select><textarea>Noise</textarea><span role="textbox">Noise</span><span contenteditable="true">Noise</span><a href="/" role="button">Noise</a><button role="link">Noise</button></label>
            <input id="field"><div role="button" id="button">Open <span role="button">Nested action</span><img alt="folder"></div>"#,
        );
        assert_name(&dom, "field", Some("Account Help"));
        assert_name(&dom, "button", Some("Open folder"));
    }

    /// `role "name" [properties]` for the nodes with one of `roles`, in tree
    /// order. Only the properties named here are listed, sorted by name.
    fn outline(nodes: &[Value], roles: &[&str]) -> Vec<String> {
        nodes
            .iter()
            .filter(|node| roles.contains(&node["role"]["value"].as_str().unwrap()))
            .map(|node| {
                let mut properties: Vec<String> = node["properties"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|property| {
                        ["selected", "expanded", "multiselectable", "disabled", "hasPopup"]
                            .contains(&property["name"].as_str().unwrap())
                    })
                    .map(|property| format!("{}={}", property["name"].as_str().unwrap(), property["value"]["value"]))
                    .collect();
                properties.sort();
                format!(
                    "{} {:?} [{}]",
                    node["role"]["value"].as_str().unwrap(),
                    node["name"]["value"].as_str().unwrap_or(""),
                    properties.join(",")
                )
            })
            .collect()
    }

    // Roles, names and states are what headless Chromium 159 reports for the
    // same markup. Chromium also wraps a combobox's options in a
    // MenuListPopup node, which is not reproduced.
    #[test]
    fn select_options_are_exposed_with_their_selection() {
        let dom = parse_html(
            r#"<select aria-label="Status"><option>Scheduled</option><option selected>Completed</option>
                <optgroup label="More"><option disabled>Canceled</option></optgroup></select>
            <select aria-label="Tags" multiple><option selected>a</option><option>b</option></select>
            <select aria-label="Sized" size="3"><option>x</option><option>y</option></select>
            <select aria-label="Unmarked"><option disabled>skip</option><option>first</option><option>second</option></select>"#,
        );
        assert_eq!(
            outline(&build_ax_nodes(&dom), &["combobox", "listbox", "option", "group"]),
            [
                r#"combobox "Status" [expanded=false,hasPopup="menu"]"#,
                r#"option "Scheduled" [selected=false]"#,
                r#"option "Completed" [selected=true]"#,
                r#"group "More" []"#,
                r#"option "Canceled" [disabled=true]"#,
                r#"listbox "Tags" [multiselectable=true]"#,
                r#"option "a" [selected=true]"#,
                r#"option "b" [selected=false]"#,
                r#"listbox "Sized" [multiselectable=false]"#,
                r#"option "x" [selected=false]"#,
                r#"option "y" [selected=false]"#,
                // With nothing marked, a collapsed select shows its first
                // option that is not disabled.
                r#"combobox "Unmarked" [expanded=false,hasPopup="menu"]"#,
                r#"option "skip" [disabled=true]"#,
                r#"option "first" [selected=true]"#,
                r#"option "second" [selected=false]"#,
            ]
        );
    }

    // The renderer reports a collapsed select's options as display:none.
    // They stay in the tree; anything else that is not rendered leaves it.
    #[test]
    fn unrendered_options_stay_in_the_tree() {
        let dom = parse_html(
            r#"<select id="s"><option id="a">one</option><optgroup id="g" label="G"><option id="b">two</option></optgroup></select>
            <p id="gone">gone</p>"#,
        );
        let mut styles = HashMap::new();
        for id in ["a", "g", "b", "gone"] {
            styles.insert(
                dom.get_element_by_id(id).unwrap(),
                AccessibilityStyle { display_none: true, visibility_hidden: None },
            );
        }
        let nodes = build_ax_nodes_with_styles(&dom, &styles);
        assert_eq!(
            outline(&nodes, &["option", "group"]),
            [r#"option "one" [selected=true]"#, r#"group "G" []"#, r#"option "two" [selected=false]"#]
        );
        let gone = dom.get_element_by_id("gone").unwrap();
        assert!(!nodes.iter().any(|node| node["backendDOMNodeId"] == gone.raw()));
    }

    // Header cell roles as headless Chromium 159 assigns them: `scope`
    // decides when present, otherwise a header that shares its row with a
    // data cell heads the row and any other heads a column.
    #[test]
    fn header_cells_are_column_or_row_headers() {
        let dom = parse_html(
            r#"<table><thead><tr><th>Patient</th><th>Date</th></tr></thead><tbody>
                <tr><th>Alice</th><td>2026-11-09</td></tr><tr><td>mid</td><th>Bob</th></tr>
                <tr><th scope="col">C1</th><th scope="row">R1</th></tr><tr><th>only</th></tr>
                <tr><th scope="rowgroup">RG</th><td>x</td></tr><tr><th scope="colgroup">CG</th><td>y</td></tr></tbody>
                <tfoot><tr><th>F1</th><td>f</td></tr></tfoot></table>
            <div role="columnheader">rch</div><div role="rowheader">rrh</div><table><tr><th role="cell">plain</th></tr></table>"#,
        );
        assert_eq!(
            outline(&build_ax_nodes(&dom), &["rowgroup", "columnheader", "rowheader", "cell"]),
            [
                r#"rowgroup "" []"#,
                r#"columnheader "Patient" []"#, r#"columnheader "Date" []"#,
                r#"rowheader "Alice" []"#, r#"cell "2026-11-09" []"#,
                r#"cell "mid" []"#, r#"rowheader "Bob" []"#,
                r#"columnheader "C1" []"#, r#"rowheader "R1" []"#,
                r#"columnheader "only" []"#,
                r#"rowheader "RG" []"#, r#"cell "x" []"#,
                r#"columnheader "CG" []"#, r#"cell "y" []"#,
                r#"rowgroup "" []"#,
                r#"rowheader "F1" []"#, r#"cell "f" []"#,
                r#"columnheader "rch" []"#, r#"rowheader "rrh" []"#,
                // An explicit role wins over the element.
                r#"cell "plain" []"#,
            ]
        );
    }

    // Rows and selects where the simple rules go wrong, with the roles,
    // names and states headless Chromium 159 gives the same markup.
    #[test]
    fn header_cells_and_options_follow_chromium_in_the_awkward_cases() {
        let cells = |html: &str| {
            let dom = parse_html(html);
            outline(&build_ax_nodes(&dom), &["columnheader", "rowheader", "cell"])
        };
        // An empty data cell, such as a corner cell, does not make the row a
        // row of data. A cell holding only a space does.
        assert_eq!(cells("<table><tr><td></td><th>Mon</th><th>Tue</th></tr></table>"),
            [r#"cell "" []"#, r#"columnheader "Mon" []"#, r#"columnheader "Tue" []"#]);
        assert_eq!(cells("<table><tr><th>X</th><td></td></tr></table>"), [r#"columnheader "X" []"#, r#"cell "" []"#]);
        assert_eq!(cells("<table><tr><th>X</th><td> </td></tr></table>"), [r#"rowheader "X" []"#, r#"cell "" []"#]);
        assert_eq!(cells("<table><tr><th>A</th><th>B</th><td>1</td></tr></table>"),
            [r#"rowheader "A" []"#, r#"rowheader "B" []"#, r#"cell "1" []"#]);
        assert_eq!(cells("<table><tr><td></td><th>X</th><td>1</td></tr></table>"),
            [r#"cell "" []"#, r#"rowheader "X" []"#, r#"cell "1" []"#]);
        assert_eq!(cells("<table><thead><tr><th>Q</th><td>Total</td></tr></thead></table>"),
            [r#"rowheader "Q" []"#, r#"cell "Total" []"#]);

        let controls = |html: &str| {
            let dom = parse_html(html);
            outline(&build_ax_nodes(&dom), &["combobox", "listbox", "option", "group"])
        };
        let collapsed = r#"combobox "" [expanded=false,hasPopup="menu"]"#;
        // A size that does not show a list leaves the control collapsed.
        for size in ["1", "0", "x"] {
            assert_eq!(controls(&format!("<select size='{size}'><option>a</option><option>b</option></select>")),
                [collapsed, r#"option "a" [selected=true]"#, r#"option "b" [selected=false]"#], "size {size}");
        }
        // A select that takes one value keeps the last option marked.
        assert_eq!(controls("<select><option selected>a</option><option selected>b</option><option>c</option></select>"),
            [collapsed, r#"option "a" [selected=false]"#, r#"option "b" [selected=true]"#, r#"option "c" [selected=false]"#]);
        // A collapsed select offers its hidden options too; a list box does not.
        assert_eq!(controls("<select><option>a</option><option style='display:none'>b</option><option hidden>c</option></select>"),
            [collapsed, r#"option "a" [selected=true]"#, r#"option "b" [selected=false]"#, r#"option "c" [selected=false]"#]);
        assert_eq!(controls("<select size='3'><option>a</option><option hidden>b</option></select>"),
            [r#"listbox "" [multiselectable=false]"#, r#"option "a" [selected=false]"#]);
        // A disabled group or select disables its options, which then state
        // no selection, and the first option that can be chosen is selected.
        assert_eq!(controls("<select><optgroup label='G' disabled><option>x</option></optgroup><option>y</option></select>"),
            [collapsed, r#"group "G" []"#, r#"option "x" [disabled=true]"#, r#"option "y" [selected=true]"#]);
        assert_eq!(controls("<select disabled><option>x</option><option>y</option></select>"),
            [r#"combobox "" [disabled=true,expanded=false,hasPopup="menu"]"#,
             r#"option "x" [disabled=true]"#, r#"option "y" [disabled=true]"#]);
        // An option's label replaces its text.
        assert_eq!(controls("<select><option label='X'>y</option><option>z</option></select>"),
            [collapsed, r#"option "X" [selected=true]"#, r#"option "z" [selected=false]"#]);
    }

    #[test]
    fn html_and_aria_hidden_subtrees_are_absent() {
        let dom = parse_html(
            r#"<div hidden="false"><button id="html">Hidden</button></div>
            <div aria-hidden="TrUe"><button id="aria" aria-hidden="false">Hidden</button></div>
            <input id="input" type="hidden"><button id="visible" aria-hidden="false">Visible</button>"#,
        );
        let nodes = build_ax_nodes(&dom);
        for id in ["html", "aria", "input"] {
            let id = dom.get_element_by_id(id).unwrap();
            assert!(!nodes
                .iter()
                .any(|node| node["backendDOMNodeId"] == id.raw()));
        }
        assert_name(&dom, "visible", Some("Visible"));
    }

    #[test]
    fn native_alternatives_and_aria_override_content() {
        let dom = parse_html(
            r#"<button id="aria" aria-label="Named">Content</button>
            <button id="image"><img alt="Download"></button>
            <img id="decorative" alt="" title="Not a name">
            <input id="submit" type="submit" value="Send">
            <input id="password" type="password" value="secret" placeholder="Password">
            <label for="select">Choice</label><select id="select"><option>Not the name</option></select>"#,
        );
        assert_name(&dom, "aria", Some("Named"));
        assert_name(&dom, "image", Some("Download"));
        assert_name(&dom, "decorative", Some(""));
        assert_name(&dom, "submit", Some("Send"));
        assert_name(&dom, "password", Some("Password"));
        assert_name(&dom, "select", Some("Choice"));
    }

    #[test]
    fn content_editing_hosts_expose_ax_values_without_duplicating_descendants() {
        let dom = parse_html(
            r#"<div id="true" contenteditable="TrUe">true</div>
               <div id="empty-keyword" contenteditable>empty keyword</div>
               <div id="plaintext" contenteditable="PlAiNtExT-OnLy">plaintext</div>
               <div id="empty-host" contenteditable></div>
               <div id="host" contenteditable="true">host<span id="inherited"> inherited</span><span id="invalid" contenteditable="bogus"> invalid</span><span id="nested-explicit" contenteditable="plaintext-only"> nested</span></div>
               <div id="disabled" contenteditable="FaLsE">disabled<span id="invalid-disabled" contenteditable="bogus"> inherited off</span><span id="reenabled" contenteditable="TRUE">reenabled<span id="reenabled-child"> child</span></span></div>"#,
        );
        let nodes = build_ax_nodes(&dom);

        assert_ax_value(&nodes, &dom, "true", Some("true"));
        assert_ax_value(&nodes, &dom, "empty-keyword", Some("empty keyword"));
        assert_ax_value(&nodes, &dom, "plaintext", Some("plaintext"));
        assert_ax_value(&nodes, &dom, "empty-host", Some(""));
        assert_ax_value(&nodes, &dom, "host", Some("host inherited invalid nested"));
        assert_ax_value(&nodes, &dom, "inherited", None);
        assert_ax_value(&nodes, &dom, "invalid", None);
        assert_ax_value(&nodes, &dom, "nested-explicit", None);
        assert_ax_value(&nodes, &dom, "disabled", None);
        assert_ax_value(&nodes, &dom, "invalid-disabled", None);
        assert_ax_value(&nodes, &dom, "reenabled", Some("reenabled child"));
        assert_ax_value(&nodes, &dom, "reenabled-child", None);
    }
}
