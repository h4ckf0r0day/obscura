mod simple_fragment;

use html5ever::{LocalName, Namespace, Prefix, QualName};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(pub(crate) u32);

impl NodeId {
    pub fn new(val: u32) -> Self {
        NodeId(val)
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }

    pub fn raw(self) -> u32 {
        self.0
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeId({})", self.0)
    }
}

/// The encapsulation mode recorded by a native shadow root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShadowRootMode {
    Open,
    Closed,
}

/// Slot assignment mode recorded by a native shadow root (`named` by default,
/// or `manual` for `HTMLSlotElement.prototype.assign()`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SlotAssignmentMode {
    #[default]
    Named,
    Manual,
}

/// Stable metadata for a shadow-root node in this tree.
///
/// A shadow root owns an ordinary child list, but is not an ordinary child of
/// its host. The separate host edge keeps `parentNode`-style walks scoped to
/// one tree while still allowing composed-tree operations to cross explicitly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShadowRoot {
    pub id: NodeId,
    pub host: NodeId,
    pub mode: ShadowRootMode,
    pub slot_assignment: SlotAssignmentMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachShadowError {
    HostIsNotElement,
    HostAlreadyHasShadowRoot,
    InvalidShadowRoot,
}

impl fmt::Display for AttachShadowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::HostIsNotElement => "shadow host is not an element",
            Self::HostAlreadyHasShadowRoot => "shadow host already has a shadow root",
            Self::InvalidShadowRoot => "shadow root is not a detached fragment node",
        };
        f.write_str(message)
    }
}

impl std::error::Error for AttachShadowError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    pub name: QualName,
    pub value: String,
}

impl Attribute {
    pub fn qualified_name(&self) -> String {
        match &self.name.prefix {
            Some(prefix) => format!("{}:{}", prefix, self.name.local),
            None => self.name.local.to_string(),
        }
    }

    pub fn qualified_name_eq(&self, name: &str) -> bool {
        match &self.name.prefix {
            Some(prefix) => {
                name.len() == prefix.len() + self.name.local.len() + 1
                    && name.starts_with(prefix.as_ref())
                    && name.as_bytes().get(prefix.len()) == Some(&b':')
                    && &name[prefix.len() + 1..] == self.name.local.as_ref()
            }
            None => self.name.local.as_ref() == name,
        }
    }
}

#[derive(Clone, Debug)]
pub enum NodeData {
    Document,
    Doctype {
        name: String,
        public_id: String,
        system_id: String,
    },
    Element {
        name: QualName,
        attrs: Vec<Attribute>,
        template_contents: Option<NodeId>,
        mathml_annotation_xml_integration_point: bool,
    },
    Text {
        contents: String,
    },
    Comment {
        contents: String,
    },
    ProcessingInstruction {
        target: String,
        data: String,
    },
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: NodeId,
    /// Shadow-including document connectivity, maintained incrementally on
    /// insertion/removal so hot DOM mutation paths do not walk every ancestor.
    pub connected: bool,
    pub parent: Option<NodeId>,
    pub first_child: Option<NodeId>,
    pub last_child: Option<NodeId>,
    pub prev_sibling: Option<NodeId>,
    pub next_sibling: Option<NodeId>,
    pub data: NodeData,
}

impl Node {
    pub fn is_document(&self) -> bool {
        matches!(self.data, NodeData::Document)
    }

    pub fn is_element(&self) -> bool {
        matches!(self.data, NodeData::Element { .. })
    }

    pub fn is_text(&self) -> bool {
        matches!(self.data, NodeData::Text { .. })
    }

    fn is_detached_root(&self) -> bool {
        !self.connected && self.parent.is_none()
            && self.prev_sibling.is_none() && self.next_sibling.is_none()
    }

    pub fn as_element(&self) -> Option<&QualName> {
        match &self.data {
            NodeData::Element { name, .. } => Some(name),
            _ => None,
        }
    }

    pub fn attrs(&self) -> Option<&[Attribute]> {
        match &self.data {
            NodeData::Element { attrs, .. } => Some(attrs),
            _ => None,
        }
    }

    pub fn attrs_mut(&mut self) -> Option<&mut Vec<Attribute>> {
        match &mut self.data {
            NodeData::Element { attrs, .. } => Some(attrs),
            _ => None,
        }
    }

    pub fn get_attribute(&self, name: &str) -> Option<&str> {
        self.attrs()?.iter().find_map(|a| {
            if a.qualified_name_eq(name) {
                Some(a.value.as_str())
            } else {
                None
            }
        })
    }

    pub fn set_attribute(&mut self, name: &str, value: String) {
        if let NodeData::Element { attrs, .. } = &mut self.data {
            // Match by qualified name, consistent with get_attribute and the
            // remove_attribute op. A parsed namespaced attribute is stored with
            // a separate prefix (e.g. xlink:href -> prefix="xlink", local="href");
            // matching on local name alone would miss it and push a duplicate.
            if let Some(attr) = attrs.iter_mut().find(|a| a.qualified_name_eq(name)) {
                attr.value = value;
            } else {
                attrs.push(Attribute {
                    name: QualName::new(None, Namespace::default(), LocalName::from(name)),
                    value,
                });
            }
        }
    }

    // Read a namespaced attribute by (namespace, localName).
    #[inline]
    pub fn get_attribute_ns(&self, ns: &str, local: &str) -> Option<&str> {
        self.attrs()?.iter().find_map(|a| {
            if a.name.ns.as_ref() == ns && a.name.local.as_ref() == local {
                Some(a.value.as_str())
            } else {
                None
            }
        })
    }

    // Set a namespaced attribute using a proper QualName: prefix and local name
    // remain separate while qualified-name APIs and serialization reconstruct
    // `prefix:local` when needed.
    pub fn set_attribute_ns(&mut self, ns: &str, qualified: &str, value: String) {
        if let NodeData::Element { attrs, .. } = &mut self.data {
            let (prefix, local) = match qualified.split_once(':') {
                Some((prefix, local)) => (Some(Prefix::from(prefix)), local),
                None => (None, qualified),
            };
            if let Some(attr) = attrs
                .iter_mut()
                .find(|a| a.name.ns.as_ref() == ns && a.name.local.as_ref() == local)
            {
                attr.name.prefix = prefix;
                attr.value = value;
            } else {
                attrs.push(Attribute {
                    name: QualName::new(prefix, Namespace::from(ns), LocalName::from(local)),
                    value,
                });
            }
        }
    }

    pub fn remove_attribute_ns(&mut self, ns: &str, local: &str) {
        if let NodeData::Element { attrs, .. } = &mut self.data {
            attrs.retain(|a| {
                !(a.name.ns.as_ref() == ns && a.name.local.as_ref() == local)
            });
        }
    }

    pub fn text_content_of_text_node(&self) -> Option<&str> {
        match &self.data {
            NodeData::Text { contents } => Some(contents),
            _ => None,
        }
    }
}

#[derive(PartialEq, Eq)]
struct FormOwnershipKey {
    tag: Option<QualName>,
    id: Option<String>,
    form: Option<String>,
    connected: bool,
    links: [Option<NodeId>; 5],
}

impl FormOwnershipKey {
    fn of(node: &Node) -> Self {
        Self {
            tag: node.as_element().cloned(),
            id: node.get_attribute("id").map(str::to_owned),
            form: node.get_attribute("form").map(str::to_owned),
            connected: node.connected,
            links: [node.parent, node.first_child, node.last_child, node.prev_sibling, node.next_sibling],
        }
    }
}

pub struct DomTree {
    // Private, immutable parser outputs. No target nodes, wrappers or fetched
    // responses are shared. The entire cache dies with the owning document.
    parsed_fragments: RefCell<Vec<(Option<QualName>, String, DomTree)>>,
    inner: RefCell<DomTreeInner>,
    mutation_generation: Cell<u64>,
    last_named_slot: Cell<Option<(u64, NodeId, NodeId)>>,
    form_id_cache: RefCell<HashMap<NodeId, HashMap<String, NodeId>>>,
    form_controls_cache: RefCell<HashMap<NodeId, Vec<NodeId>>>,
    form_cache_generation: Arc<AtomicU64>,
    form_cache_observers: RefCell<Vec<Weak<dyn Fn(u64) + Send + Sync>>>,
    // Only the last parser parent/child pair is cached; external tree changes
    // invalidate it rather than maintaining depths across DOM reparenting.
    pub(crate) parser_depth_cache: Cell<Option<(NodeId, usize, NodeId, usize)>>,
}

/// Host-fetched author CSS kept outside the page-visible DOM.
///
/// A linked stylesheet may participate in rendering even when the response is
/// not origin-clean. Keeping those bytes here prevents a synthetic `<style>`
/// node from exposing them through ordinary DOM APIs.
#[derive(Clone, Debug, Default)]
pub struct ExternalStylesheet {
    pub sources: Vec<Arc<str>>,
    pub origin_clean: bool,
    /// CSSOM edits are rule-owned, never mutations of the owner's DOM text.
    pub cssom_rules: Option<Vec<Arc<str>>>,
}

impl ExternalStylesheet {
    pub fn may_have_font_face(css: &str) -> bool {
        css.match_indices('@').any(|(at, _)| {
            css.as_bytes()[at + 1..].get(..9)
                .is_some_and(|name| name.eq_ignore_ascii_case(b"font-face"))
        })
    }
}

/// Live control state is separate from content attributes and serialization.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormControlState {
    pub value: Option<String>,
    pub checked: Option<bool>,
    pub indeterminate: bool,
}

#[derive(Default)]
struct NodeAllocationGenerations {
    reused: HashMap<NodeId, u64>,
    next: u64,
    // EOF state shares this rare allocation without enlarging ordinary DOM storage.
    parser_started_scripts: HashSet<NodeId>,
    incomplete_document: bool,
}

pub(crate) struct DomTreeInner {
    pub(crate) nodes: Vec<Option<Node>>,
    pub(crate) free_list: Vec<u32>,
    node_generations: Option<Box<NodeAllocationGenerations>>,
    pub(crate) document: NodeId,
    pub(crate) id_index: HashMap<String, NodeId>,
    /// Every element local name this arena has ever allocated. It only grows,
    /// so a name missing here cannot be in the tree: selector queries use it
    /// to skip scanning for a tag the document never contained.
    element_names: HashSet<LocalName>,
    form_controls: HashMap<NodeId, FormControlState>,
    // Only parser-associated controls outside their form subtree need records.
    parser_form_owners: HashMap<NodeId, NodeId>,
    external_stylesheets: HashMap<NodeId, ExternalStylesheet>,
    external_font_owners: HashSet<NodeId>,
    external_stylesheet_generation: u64,
    hovered: Option<NodeId>,
    focused: Option<NodeId>,
    /// Shadow roots are arena nodes with their own child list. They are kept
    /// outside the ordinary parent links so light-tree traversal never crosses
    /// into a shadow tree by accident.
    shadow_roots: HashMap<NodeId, ShadowRoot>,
    shadow_roots_by_host: HashMap<NodeId, NodeId>,
    /// Manual slot assignments set via `HTMLSlotElement.prototype.assign(...)`.
    /// Lazily empty on ordinary pages; adds zero bytes to `Node`.
    manual_slot_assignments: HashMap<NodeId, Vec<NodeId>>,
    /// Full-document HTML parsing enables declarative shadow roots. Fragment
    /// parsing (including innerHTML) deliberately leaves this false.
    pub(crate) allow_declarative_shadow_roots: bool,
    // Whether the document was parsed in (full) quirks mode. In quirks mode CSS
    // class and id selectors match ASCII-case-insensitively.
    pub(crate) quirks: bool,
}

impl DomTree {
    pub fn new() -> Self {
        let doc_node = Node {
            id: NodeId(0),
            connected: true,
            parent: None,
            first_child: None,
            last_child: None,
            prev_sibling: None,
            next_sibling: None,
            data: NodeData::Document,
        };
        DomTree {
            parsed_fragments: RefCell::new(Vec::new()),
            parser_depth_cache: Cell::new(None),
            mutation_generation: Cell::new(0),
            last_named_slot: Cell::new(None),
            form_id_cache: RefCell::new(HashMap::new()),
            form_controls_cache: RefCell::new(HashMap::new()),
            form_cache_generation: Arc::new(AtomicU64::new(0)),
            form_cache_observers: RefCell::new(Vec::new()),
            inner: RefCell::new(DomTreeInner {
                nodes: vec![Some(doc_node)],
                free_list: Vec::new(),
                node_generations: None,
                document: NodeId(0),
                id_index: HashMap::new(),
                element_names: HashSet::new(),
                form_controls: HashMap::new(),
                parser_form_owners: HashMap::new(),
                external_stylesheets: HashMap::new(),
                external_font_owners: HashSet::new(),
                external_stylesheet_generation: 0,
                hovered: None,
                focused: None,
                shadow_roots: HashMap::new(),
                shadow_roots_by_host: HashMap::new(),
                manual_slot_assignments: HashMap::new(),
                allow_declarative_shadow_roots: false,
                quirks: false,
            }),
        }
    }

    pub fn document(&self) -> NodeId {
        self.inner.borrow().document
    }

    /// Includes native edits that do not pass through JavaScript DOM ops.
    pub fn mutation_generation(&self) -> u64 {
        self.mutation_generation.get()
    }

    fn borrow_inner_mut(&self) -> std::cell::RefMut<'_, DomTreeInner> {
        let inner = self.inner.borrow_mut();
        self.note_mutation();
        inner
    }

    fn note_mutation(&self) {
        self.mutation_generation.set(self.mutation_generation.get().wrapping_add(1));
    }

    pub fn replace_external_stylesheet(
        &self,
        owner: NodeId,
        source: String,
        origin_clean: bool,
    ) -> bool {
        let mut inner = self.borrow_inner_mut();
        if inner
            .nodes
            .get(owner.index())
            .and_then(Option::as_ref)
            .is_none()
        {
            return false;
        }
        if ExternalStylesheet::may_have_font_face(&source) {
            inner.external_font_owners.insert(owner);
        } else {
            inner.external_font_owners.remove(&owner);
        }
        inner.external_stylesheets.insert(
            owner,
            ExternalStylesheet {
                sources: vec![Arc::from(source)],
                origin_clean,
                cssom_rules: None,
            },
        );
        inner.external_stylesheet_generation = inner.external_stylesheet_generation.wrapping_add(1);
        true
    }

    pub fn append_external_stylesheet(
        &self,
        owner: NodeId,
        source: String,
        origin_clean: bool,
    ) -> bool {
        let mut inner = self.borrow_inner_mut();
        if inner
            .nodes
            .get(owner.index())
            .and_then(Option::as_ref)
            .is_none()
        {
            return false;
        }
        if ExternalStylesheet::may_have_font_face(&source) {
            inner.external_font_owners.insert(owner);
        }
        let sheet = inner
            .external_stylesheets
            .entry(owner)
            .or_insert_with(|| ExternalStylesheet {
                sources: Vec::new(),
                origin_clean: true,
                cssom_rules: None,
            });
        sheet.sources.push(Arc::from(source));
        sheet.origin_clean &= origin_clean;
        inner.external_stylesheet_generation = inner.external_stylesheet_generation.wrapping_add(1);
        true
    }

    pub fn remove_external_stylesheet(&self, owner: NodeId) -> bool {
        let mut inner = self.borrow_inner_mut();
        let removed = inner.external_stylesheets.remove(&owner).is_some();
        if removed {
            inner.external_font_owners.remove(&owner);
            inner.external_stylesheet_generation = inner.external_stylesheet_generation.wrapping_add(1);
        }
        removed
    }

    pub fn external_stylesheet_generation(&self) -> u64 {
        self.inner.borrow().external_stylesheet_generation
    }

    pub fn has_cssom_stylesheet(&self, owner: NodeId) -> bool {
        self.inner.borrow().external_stylesheets.get(&owner)
            .is_some_and(|sheet| sheet.cssom_rules.is_some())
    }

    pub fn update_cssom_stylesheet(
        &self, owner: NodeId, index: usize, delete_count: usize,
        rules: Vec<String>, reset: bool,
    ) -> bool {
        let mut inner = self.borrow_inner_mut();
        let Some(element) = inner.nodes.get(owner.index()).and_then(Option::as_ref)
            .and_then(Node::as_element) else { return false };
        if element.local.as_ref() != "style" { return false; }
        let sheet = inner.external_stylesheets.entry(owner).or_insert_with(|| ExternalStylesheet {
            origin_clean: true, ..ExternalStylesheet::default()
        });
        // Only inline owners reach this path. A cross-origin @import is kept
        // in sources, but does not make the owner's own CSS rules opaque.
        if reset {
            sheet.cssom_rules = Some(rules.into_iter().map(Arc::from).collect());
        } else {
            let Some(existing) = sheet.cssom_rules.as_mut() else { return false };
            if index > existing.len() || delete_count > existing.len() - index { return false; }
            existing.splice(index..index + delete_count, rules.into_iter().map(Arc::from));
        }
        true
    }

    pub fn clear_cssom_stylesheet(&self, owner: NodeId) -> bool {
        Self::clear_cssom_stylesheet_inner(&mut self.borrow_inner_mut(), owner)
    }

    fn clear_cssom_stylesheet_inner(inner: &mut DomTreeInner, owner: NodeId) -> bool {
        let removed = inner.external_stylesheets.get_mut(&owner)
            .is_some_and(|sheet| sheet.cssom_rules.take().is_some());
        if removed {
            inner.external_stylesheet_generation = inner.external_stylesheet_generation.wrapping_add(1);
            if inner.external_stylesheets.get(&owner).is_some_and(|sheet| sheet.sources.is_empty()) {
                inner.external_stylesheets.remove(&owner);
            }
        }
        removed
    }

    fn invalidate_cssom_source(inner: &mut DomTreeInner, node: NodeId) {
        if inner.external_stylesheets.is_empty() { return; }
        let mut current = Some(node);
        for _ in 0..inner.nodes.len() {
            let Some(id) = current else { break };
            Self::clear_cssom_stylesheet_inner(inner, id);
            current = inner.nodes.get(id.index()).and_then(Option::as_ref).and_then(|node| node.parent);
        }
    }

    pub fn external_stylesheet(&self, owner: NodeId) -> Option<ExternalStylesheet> {
        self.inner
            .borrow()
            .external_stylesheets
            .get(&owner)
            .cloned()
    }

    /// Skip scanning and copying ordinary linked sheets on each layout. CSSOM
    /// edits replace the inline rules but may coexist with host-fetched imports.
    pub fn external_font_stylesheet(&self, owner: NodeId) -> Option<ExternalStylesheet> {
        let inner = self.inner.borrow();
        let sheet = inner.external_stylesheets.get(&owner)?;
        if inner.external_font_owners.contains(&owner) {
            return Some(sheet.clone());
        }
        Some(ExternalStylesheet {
            sources: Vec::new(),
            origin_clean: sheet.origin_clean,
            cssom_rules: Some(sheet.cssom_rules.as_ref()?.clone()),
        })
    }

    pub fn external_stylesheets(&self) -> HashMap<NodeId, ExternalStylesheet> {
        self.inner.borrow().external_stylesheets.clone()
    }

    pub fn form_control_state(&self, node: NodeId) -> Option<FormControlState> {
        self.inner.borrow().form_controls.get(&node).cloned()
    }

    pub fn form_control_value_matches(&self, node: NodeId, value: &str) -> bool {
        self.inner
            .borrow()
            .form_controls
            .get(&node)
            .and_then(|control| control.value.as_deref())
            == Some(value)
    }

    pub fn form_control_checked(&self, node: NodeId) -> Option<bool> {
        self.inner
            .borrow()
            .form_controls
            .get(&node)
            .and_then(|control| control.checked)
    }

    pub fn form_control_indeterminate(&self, node: NodeId) -> bool {
        self.inner
            .borrow()
            .form_controls
            .get(&node)
            .is_some_and(|control| control.indeterminate)
    }

    pub fn set_hovered(&self, node: Option<NodeId>) -> bool {
        let mut inner = self.borrow_inner_mut();
        if inner.hovered == node {
            return false;
        }
        inner.hovered = node;
        true
    }

    pub fn is_hovered(&self, node: NodeId) -> bool {
        let inner = self.inner.borrow();
        let mut current = inner.hovered;
        while let Some(id) = current {
            if id == node {
                return true;
            }
            current = inner.nodes.get(id.index())
                .and_then(|entry| entry.as_ref())
                .and_then(|entry| entry.parent);
        }
        false
    }

    pub fn set_focused(&self, node: Option<NodeId>) -> bool {
        let mut inner = self.borrow_inner_mut();
        let node = node.filter(|id| inner.nodes.get(id.index())
            .and_then(Option::as_ref).is_some_and(|node| node.connected));
        if inner.focused == node { return false; }
        inner.focused = node;
        true
    }

    pub fn is_focused(&self, node: NodeId) -> bool {
        let inner = self.inner.borrow();
        inner.focused == Some(node) && inner.nodes.get(node.index())
            .and_then(Option::as_ref).is_some_and(|node| node.connected)
    }

    pub fn focused_node(&self) -> Option<NodeId> {
        let inner = self.inner.borrow();
        inner.focused.filter(|id| inner.nodes.get(id.index())
            .and_then(Option::as_ref).is_some_and(|node| node.connected))
    }

    pub fn update_form_control_state(&self, node: NodeId, update: impl FnOnce(&mut FormControlState)) {
        let mut inner = self.borrow_inner_mut();
        if inner.nodes.get(node.index()).is_some_and(|entry| entry.as_ref().is_some_and(Node::is_element)) {
            update(inner.form_controls.entry(node).or_default());
        }
    }

    /// Record whether the document was parsed in (full) quirks mode.
    pub fn set_quirks(&self, quirks: bool) {
        self.borrow_inner_mut().quirks = quirks;
    }

    /// Whether the document is in (full) quirks mode, in which CSS class and id
    /// selectors match ASCII-case-insensitively.
    pub fn is_quirks(&self) -> bool {
        self.inner.borrow().quirks
    }

    /// EOF in script text makes the element already started, even before a
    /// JavaScript realm is installed. This state follows the node, not its markup.
    pub fn parser_script_already_started(&self, node: NodeId) -> bool {
        self.inner.borrow().node_generations.as_ref()
            .is_some_and(|metadata| metadata.parser_started_scripts.contains(&node))
    }

    pub fn has_parser_started_scripts(&self) -> bool {
        self.inner.borrow().node_generations.as_ref()
            .is_some_and(|metadata| !metadata.parser_started_scripts.is_empty())
    }

    pub fn is_document_incomplete(&self) -> bool {
        self.inner.borrow().node_generations.as_ref()
            .is_some_and(|metadata| metadata.incomplete_document)
    }

    pub fn mark_document_incomplete(&self, incomplete: bool) {
        let mut inner = self.borrow_inner_mut();
        if incomplete {
            inner.node_generations.get_or_insert_with(|| Box::new(NodeAllocationGenerations::default()))
                .incomplete_document = true;
        } else if let Some(metadata) = inner.node_generations.as_mut() {
            metadata.incomplete_document = false;
        }
    }

    pub(crate) fn mark_parser_script_started(&self, node: NodeId) {
        self.borrow_inner_mut().node_generations
            .get_or_insert_with(|| Box::new(NodeAllocationGenerations::default()))
            .parser_started_scripts.insert(node);
    }

    pub(crate) fn set_allow_declarative_shadow_roots(&self, allow: bool) {
        self.borrow_inner_mut().allow_declarative_shadow_roots = allow;
    }

    pub(crate) fn allows_declarative_shadow_roots(&self) -> bool {
        self.inner.borrow().allow_declarative_shadow_roots
    }

    pub(crate) fn borrow_inner(&self) -> std::cell::Ref<'_, DomTreeInner> {
        self.inner.borrow()
    }


    /// Create and attach a native shadow-root node to `host`.
    pub fn attach_shadow_root(
        &self,
        host: NodeId,
        mode: ShadowRootMode,
    ) -> Result<NodeId, AttachShadowError> {
        {
            let inner = self.inner.borrow();
            let host_is_element = inner
                .nodes
                .get(host.index())
                .and_then(|node| node.as_ref())
                .is_some_and(Node::is_element);
            if !host_is_element {
                return Err(AttachShadowError::HostIsNotElement);
            }
            if inner.shadow_roots_by_host.contains_key(&host) {
                return Err(AttachShadowError::HostAlreadyHasShadowRoot);
            }
        }

        let root = self.new_node(NodeData::Document);
        // A freshly allocated document-fragment backing node satisfies every
        // invariant below. If this ever fails, remove it so the arena does not
        // retain an unreachable allocation.
        if let Err(error) = self.attach_shadow_root_node(host, root, mode) {
            self.remove(root);
            return Err(error);
        }
        Ok(root)
    }

    /// Attach an existing detached fragment node as a shadow root. html5ever's
    /// declarative-shadow hook supplies the template-contents fragment through
    /// this path, but the hook remains disabled until style/layout integration
    /// is ready.
    pub(crate) fn attach_shadow_root_node(
        &self,
        host: NodeId,
        root: NodeId,
        mode: ShadowRootMode,
    ) -> Result<(), AttachShadowError> {
        let mut inner = self.borrow_inner_mut();
        let host_is_element = inner
            .nodes
            .get(host.index())
            .and_then(|node| node.as_ref())
            .is_some_and(Node::is_element);
        if !host_is_element {
            return Err(AttachShadowError::HostIsNotElement);
        }
        if inner.shadow_roots_by_host.contains_key(&host) {
            return Err(AttachShadowError::HostAlreadyHasShadowRoot);
        }

        let valid_root = root != inner.document
            && !inner.shadow_roots.contains_key(&root)
            && inner
                .nodes
                .get(root.index())
                .and_then(|node| node.as_ref())
                .is_some_and(|node| {
                    matches!(node.data, NodeData::Document)
                        && node.parent.is_none()
                        && node.prev_sibling.is_none()
                        && node.next_sibling.is_none()
                });
        if !valid_root {
            return Err(AttachShadowError::InvalidShadowRoot);
        }

        self.invalidate_form_caches();
        let info = ShadowRoot {
            id: root,
            host,
            mode,
            slot_assignment: SlotAssignmentMode::Named,
        };
        inner.shadow_roots.insert(root, info);
        inner.shadow_roots_by_host.insert(host, root);
        let connected = inner
            .nodes
            .get(host.index())
            .and_then(|node| node.as_ref())
            .is_some_and(|node| node.connected);
        Self::set_subtree_connected(&mut inner, root, connected);
        Ok(())
    }

    /// Return the native root hosted by `host`, including closed roots. Web API
    /// visibility is intentionally left to the caller.
    pub fn shadow_root(&self, host: NodeId) -> Option<NodeId> {
        self.inner.borrow().shadow_roots_by_host.get(&host).copied()
    }

    /// Whether any native shadow roots exist, including detached roots.
    pub fn has_shadow_roots(&self) -> bool {
        !self.inner.borrow().shadow_roots.is_empty()
    }

    pub fn shadow_root_info(&self, root: NodeId) -> Option<ShadowRoot> {
        self.inner.borrow().shadow_roots.get(&root).copied()
    }

    /// Update the slot assignment mode (`Named` or `Manual`) on an attached
    /// shadow root.
    pub fn set_shadow_root_slot_assignment(
        &self,
        root: NodeId,
        slot_assignment: SlotAssignmentMode,
    ) -> bool {
        let mut inner = self.borrow_inner_mut();
        let Some(info) = inner.shadow_roots.get_mut(&root) else {
            return false;
        };
        info.slot_assignment = slot_assignment;
        true
    }

    /// Implement WHATWG HTML `HTMLSlotElement.prototype.assign(...nodes)`.
    ///
    /// Deduplicates `nodes` preserving first occurrence, keeps only live
    /// Element or Text nodes, removes them from any prior manual slot in this
    /// tree, and replaces `slot`'s manual assignment list.
    pub fn assign_slot_nodes(&self, slot: NodeId, nodes: &[NodeId]) -> bool {
        if !self.is_html_slot_element(slot) {
            return false;
        }
        let mut deduped: Vec<NodeId> = Vec::with_capacity(nodes.len());
        {
            let inner = self.inner.borrow();
            for &nid in nodes {
                let is_slottable = inner
                    .nodes
                    .get(nid.index())
                    .and_then(|n| n.as_ref())
                    .is_some_and(|n| {
                        n.is_element() || matches!(n.data, NodeData::Text { .. })
                    });
                if is_slottable && !deduped.contains(&nid) {
                    deduped.push(nid);
                }
            }
        }
        let mut inner = self.borrow_inner_mut();
        if !deduped.is_empty() {
            for (&other_slot, list) in inner.manual_slot_assignments.iter_mut() {
                if other_slot != slot {
                    list.retain(|existing| !deduped.contains(existing));
                }
            }
            inner.manual_slot_assignments.retain(|_, list| !list.is_empty());
        }
        if deduped.is_empty() {
            inner.manual_slot_assignments.remove(&slot);
        } else {
            inner.manual_slot_assignments.insert(slot, deduped);
        }
        true
    }

    pub fn is_shadow_root(&self, node: NodeId) -> bool {
        self.inner.borrow().shadow_roots.contains_key(&node)
    }

    /// Return the root of `node`'s local tree scope. This follows ordinary
    /// parent links only, so a shadow descendant resolves to its ShadowRoot and
    /// a light descendant resolves to its document or detached subtree root.
    pub fn tree_scope_root(&self, node: NodeId) -> Option<NodeId> {
        let inner = self.inner.borrow();
        let mut current = node;
        for _ in 0..=inner.nodes.len() {
            let current_node = inner.nodes.get(current.index())?.as_ref()?;
            match current_node.parent {
                Some(parent) => current = parent,
                None => return Some(current),
            }
        }
        None
    }

    pub fn containing_shadow_root(&self, node: NodeId) -> Option<NodeId> {
        let root = self.tree_scope_root(node)?;
        self.is_shadow_root(root).then_some(root)
    }

    /// Return the topmost root after crossing ShadowRoot-to-host edges. This is
    /// the native counterpart of `getRootNode({ composed: true })`.
    pub fn shadow_including_root(&self, node: NodeId) -> Option<NodeId> {
        let inner = self.inner.borrow();
        let mut current = node;
        for _ in 0..=inner.nodes.len() {
            let current_node = inner.nodes.get(current.index())?.as_ref()?;
            if let Some(parent) = current_node.parent {
                current = parent;
            } else if let Some(root) = inner.shadow_roots.get(&current) {
                current = root.host;
            } else {
                return Some(current);
            }
        }
        None
    }

    /// Constant-time shadow-including connectivity. The bit is propagated over
    /// ordinary children and hosted shadow roots whenever a subtree moves.
    pub fn is_connected(&self, node: NodeId) -> bool {
        self.inner
            .borrow()
            .nodes
            .get(node.index())
            .and_then(|entry| entry.as_ref())
            .is_some_and(|node| node.connected)
    }

    fn set_subtree_connected(inner: &mut DomTreeInner, root: NodeId, connected: bool) {
        // Fresh parser/framework insertions are overwhelmingly leaves. Avoid
        // allocating traversal state for the one-node case.
        let is_leaf = inner
            .nodes
            .get(root.index())
            .and_then(|entry| entry.as_ref())
            .is_some_and(|node| node.first_child.is_none())
            && !inner.shadow_roots_by_host.contains_key(&root);
        if is_leaf {
            if !connected { Self::clear_cssom_stylesheet_inner(inner, root); }
            if let Some(Some(node)) = inner.nodes.get_mut(root.index()) {
                node.connected = connected;
            }
            return;
        }

        // Replacing a list can detach thousands of short subtrees. Validate
        // and record a bounded preorder before writing. Shadow-including
        // walks, overflows and invalid links retain the general cycle guard.
        if inner.shadow_roots_by_host.is_empty() {
            let mut ids = [root; 16];
            let mut count = 0;
            if Self::all_in_subtree_inner(inner, root, |node| {
                let Some(next) = ids.get_mut(count) else { return false };
                *next = node.id;
                count += 1;
                true
            }) {
                for &id in &ids[..count] {
                    if !connected { Self::clear_cssom_stylesheet_inner(inner, id); }
                    if let Some(Some(node)) = inner.nodes.get_mut(id.index()) {
                        node.connected = connected;
                    }
                }
                return;
            }
        }

        let mut stack = vec![root];
        let mut seen = HashSet::new();
        while let Some(node_id) = stack.pop() {
            if !seen.insert(node_id) {
                continue;
            }
            if !connected { Self::clear_cssom_stylesheet_inner(inner, node_id); }
            let (mut child, shadow_root) = match inner
                .nodes
                .get_mut(node_id.index())
                .and_then(|entry| entry.as_mut())
            {
                Some(node) => {
                    node.connected = connected;
                    (node.first_child, inner.shadow_roots_by_host.get(&node_id).copied())
                }
                None => continue,
            };
            if let Some(root) = shadow_root {
                stack.push(root);
            }
            // Valid trees terminate naturally. The bound is defense in depth
            // against a corrupt sibling cycle, which must not spin here.
            for _ in 0..=inner.nodes.len() {
                let Some(child_id) = child else { break };
                stack.push(child_id);
                child = inner
                    .nodes
                    .get(child_id.index())
                    .and_then(|entry| entry.as_ref())
                    .and_then(|node| node.next_sibling);
            }
        }
    }

    fn host_including_parent(inner: &DomTreeInner, node: NodeId) -> Option<NodeId> {
        inner
            .nodes
            .get(node.index())
            .and_then(|entry| entry.as_ref())
            .and_then(|entry| entry.parent)
            .or_else(|| inner.shadow_roots.get(&node).map(|root| root.host))
    }

    /// Whether `ancestor` is an inclusive ancestor of `node` through ordinary
    /// parent links only (a shadow root ends the walk), as MutationObserver
    /// subtree matching requires. Bounded like the other ancestor walks.
    /// Whether `node` is in `descendants(ancestor)`, answered by walking up
    /// from `node` instead of collecting the subtree.
    pub fn is_descendant(&self, ancestor: NodeId, node: NodeId) -> bool {
        let exists = self.inner.borrow().nodes.get(ancestor.index()).is_some_and(Option::is_some);
        exists && node != ancestor && self.is_inclusive_ancestor(ancestor, node)
    }

    pub fn is_inclusive_ancestor(&self, ancestor: NodeId, node: NodeId) -> bool {
        let inner = self.inner.borrow();
        let mut current = Some(node);
        for _ in 0..=inner.nodes.len() {
            let Some(id) = current else { return false };
            if id == ancestor {
                return true;
            }
            current = inner
                .nodes
                .get(id.index())
                .and_then(|entry| entry.as_ref())
                .and_then(|entry| entry.parent);
        }
        false
    }

    /// Whether `ancestor` is a host-including inclusive ancestor of `node`, the
    /// DOM pre-insertion check that stops a node from being inserted into its
    /// own subtree. Uses the same bounded walk as the reparenting guards.
    pub fn is_host_including_inclusive_ancestor(&self, ancestor: NodeId, node: NodeId) -> bool {
        if ancestor == node {
            return true;
        }
        let inner = self.inner.borrow();
        Self::would_create_host_including_cycle(&inner, node, ancestor)
    }

    /// DOM insertion rejects a node when it is a host-including inclusive
    /// ancestor of the destination parent. Ordinary parent links are not enough
    /// for this check because a ShadowRoot's parent is intentionally null.
    fn would_create_host_including_cycle(
        inner: &DomTreeInner,
        parent: NodeId,
        child: NodeId,
    ) -> bool {
        let child_can_be_ancestor = inner
            .nodes
            .get(child.index())
            .and_then(|entry| entry.as_ref())
            .is_some_and(|entry| entry.first_child.is_some())
            || inner.shadow_roots_by_host.contains_key(&child);
        if !child_can_be_ancestor {
            return false;
        }

        let mut current = Some(parent);
        for _ in 0..=inner.nodes.len() {
            let node = match current {
                Some(node) => node,
                None => return false,
            };
            if node == child {
                return true;
            }
            current = Self::host_including_parent(inner, node);
        }

        // A valid host-including chain cannot be longer than the arena. Refuse
        // mutation if pre-existing corruption ever violates that invariant.
        true
    }

    /// Whether an element with this local name was ever allocated in this
    /// tree. `false` is exact; `true` may refer to a detached or freed node.
    pub fn may_contain_element_named(&self, local: &LocalName) -> bool {
        self.inner.borrow().element_names.contains(local)
    }

    pub fn new_node(&self, data: NodeData) -> NodeId {
        self.new_node_inner(&mut self.inner.borrow_mut(), data)
    }

    #[inline]
    fn new_node_inner(&self, inner: &mut DomTreeInner, data: NodeData) -> NodeId {
        self.note_mutation();
        let id = if let Some(slot) = inner.free_list.pop() {
            let generations = inner.node_generations
                .get_or_insert_with(|| Box::new(NodeAllocationGenerations::default()));
            generations.next = generations.next.wrapping_add(1).max(1);
            let generation = generations.next;
            generations.reused.insert(NodeId(slot), generation);
            NodeId(slot)
        } else {
            let idx = inner.nodes.len() as u32;
            inner.nodes.push(None);
            NodeId(idx)
        };

        if let NodeData::Element { ref name, ref attrs, .. } = data {
            if !inner.element_names.contains(&name.local) {
                inner.element_names.insert(name.local.clone());
            }
            if let Some(id_attr) = attrs.iter().find(|a| a.name.local.as_ref() == "id") {
                // Keep the FIRST element created with a given id. Parse order is
                // document order, so getElementById / querySelector('#id') return
                // the first-in-tree-order element on duplicate ids, per spec.
                inner.id_index.entry(id_attr.value.clone()).or_insert(id);
            }
        }

        inner.nodes[id.index()] = Some(Node {
            id,
            connected: false,
            parent: None,
            first_child: None,
            last_child: None,
            prev_sibling: None,
            next_sibling: None,
            data,
        });
        id
    }

    /// Allocate independent detached HTML elements in creation order under
    /// one arena borrow. The caller supplies validated local names and only
    /// attributes without insertion hooks. Only the last element gets the
    /// optional text and attribute. IDs can be noncontiguous after removal.
    pub fn new_element_batch(
        &self,
        tags: &[&str],
        text: String,
        attr: Option<(&str, String)>,
        ids: &mut [u32],
    ) -> bool {
        let Some((&last, rest)) = tags.split_last() else { return false };
        if ids.len() < tags.len() { return false; }
        let mut inner = self.inner.borrow_mut();
        let additional = (tags.len() + usize::from(!text.is_empty())).saturating_sub(inner.free_list.len());
        inner.nodes.reserve(additional);
        let mut allocate = |tag: &str, attrs| self.new_node_inner(&mut inner, NodeData::Element {
            name: QualName::new(None, ns!(html), LocalName::from(tag)),
            attrs,
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        for (slot, &tag) in ids.iter_mut().zip(rest) {
            *slot = allocate(tag, Vec::new()).raw();
        }
        let attr_name = attr.as_ref().map(|(name, _)| *name);
        let attrs = match attr {
            Some((name, value)) => vec![Attribute {
                name: QualName::new(None, Namespace::default(), LocalName::from(name)),
                value,
            }],
            None => Vec::new(),
        };
        let element = allocate(last, attrs);
        ids[rest.len()] = element.raw();
        if !text.is_empty() { self.init_text_inner(&mut inner, element, text); }
        // Preserve the same invalidations as a separate attribute write.
        if let Some(name) = attr_name {
            self.parser_depth_cache.set(None);
            self.note_mutation();
            if matches!(name, "id" | "form") && self.form_cache_active() {
                self.invalidate_form_caches();
            }
        }
        true
    }

    /// Initialize an empty, disconnected element. A parented element in a
    /// detached subtree is eligible too. Replacement uses the normal DOM path.
    pub fn try_init_detached_text(&self, parent: NodeId, value: String) -> bool {
        if value.is_empty() { return false; }
        let mut inner = self.inner.borrow_mut();
        let Some(Some(node)) = inner.nodes.get(parent.index()) else { return false };
        if !node.is_element() || node.connected || node.first_child.is_some() || node.last_child.is_some() {
            return false;
        }
        self.init_text_inner(&mut inner, parent, value);
        true
    }

    fn init_text_inner(&self, inner: &mut DomTreeInner, parent: NodeId, contents: String) {
        let text = self.new_node_inner(inner, NodeData::Text { contents });
        self.append_fresh_child(inner, parent, text);
    }

    /// Identity of this allocation of an arena slot. Appended slots need no
    /// generation entry; reuse changes only the reused slot's identity.
    pub fn node_allocation_generation(&self, id: NodeId) -> Option<u64> {
        let inner = self.inner.borrow();
        inner.nodes.get(id.index())?.as_ref()?;
        Some(inner.node_generations.as_ref()
            .and_then(|generations| generations.reused.get(&id)).copied().unwrap_or(0))
    }

    pub fn get_node(&self, id: NodeId) -> Option<Node> {
        self.inner.borrow().nodes.get(id.index())?.clone()
    }

    /// Read a node without copying its text or attributes. Drop the guard
    /// before mutating this tree; use `get_node` when an owned snapshot is needed.
    pub fn borrow_node(&self, id: NodeId) -> Option<std::cell::Ref<'_, Node>> {
        std::cell::Ref::filter_map(self.inner.borrow(), |inner| {
            inner.nodes.get(id.index())?.as_ref()
        }).ok()
    }

    pub fn with_node<F, R>(&self, id: NodeId, f: F) -> Option<R>
    where
        F: FnOnce(&Node) -> R,
    {
        let inner = self.inner.borrow();
        inner.nodes.get(id.index())?.as_ref().map(f)
    }

    pub fn with_node_mut<F, R>(&self, id: NodeId, f: F) -> Option<R>
    where
        F: FnOnce(&mut Node) -> R,
    {
        self.parser_depth_cache.set(None);
        let form_cache_active = self.form_cache_active();
        let mut inner = self.borrow_inner_mut();
        if inner.nodes.get(id.index()).and_then(Option::as_ref)
            .is_some_and(|node| matches!(node.data, NodeData::Text { .. })) {
            Self::invalidate_cssom_source(&mut inner, id);
        }
        let old_key = if form_cache_active {
            inner.nodes.get(id.index()).and_then(Option::as_ref).map(FormOwnershipKey::of)
        } else { None };
        let old_form = if !inner.parser_form_owners.is_empty() && inner.parser_form_owners.contains_key(&id) {
            inner.nodes.get(id.index())?.as_ref()?.get_attribute("form").map(str::to_owned)
        } else {
            None
        };
        let result = inner.nodes.get_mut(id.index())?.as_mut().map(f);
        if !inner.parser_form_owners.is_empty() && inner.parser_form_owners.contains_key(&id)
            && inner.nodes.get(id.index())?.as_ref()?.get_attribute("form") != old_form.as_deref() {
            inner.parser_form_owners.remove(&id);
        }
        let ownership_changed = form_cache_active
            && inner.nodes.get(id.index()).and_then(Option::as_ref).map(FormOwnershipKey::of) != old_key;
        drop(inner);
        if ownership_changed { self.invalidate_form_caches(); }
        result
    }

    /// Connecting a freshly inserted chain of only children needs no stack
    /// or visited set. Fall back at the first branch or hosted shadow root.
    fn connect_inserted_subtree(inner: &mut DomTreeInner, mut root: NodeId) {
        while !inner.shadow_roots_by_host.contains_key(&root) {
            let Some(Some(node)) = inner.nodes.get_mut(root.index()) else { return };
            // A repeated node (corrupt cycle) also stops the fast walk.
            if node.connected || node.first_child != node.last_child { break; }
            node.connected = true;
            let Some(child) = node.first_child else { return };
            root = child;
        }
        Self::set_subtree_connected(inner, root, true);
    }

    /// Append an unparented element with no insertion hooks. The caller tests
    /// each light-tree node before connection and must not re-enter this tree.
    /// None leaves the DOM unchanged. Success returns the number of newly
    /// connected light nodes (zero for a detached parent), with as much of
    /// their preorder as fits in `ids`. Ignore scratch contents on failure.
    #[inline]
    pub fn try_append_detached_element(
        &self,
        parent_id: NodeId,
        child_id: NodeId,
        allow_connected: bool,
        ids: &mut [NodeId],
        mut allow: impl FnMut(&Node) -> bool,
    ) -> Option<usize> {
        // Defer the mutation stamp until preflight has succeeded.
        let mut inner = self.inner.borrow_mut();
        let parent = inner.nodes.get(parent_id.index())?.as_ref()?;
        let child = inner.nodes.get(child_id.index())?.as_ref()?;
        let connected = parent.connected;
        if parent_id == child_id || !parent.is_element() || !child.is_detached_root()
            || (connected && !allow_connected)
            // Links can start loading even under a detached parent.
            || child.as_element()?.local.as_ref().eq_ignore_ascii_case("link")
            || inner.shadow_roots.contains_key(&child_id)
            || (!connected && Self::would_create_host_including_cycle(&inner, parent_id, child_id))
        {
            return None;
        }

        let mut count = 0;
        if connected && !Self::all_in_subtree_inner(&inner, child_id, |node| {
            if !allow(node) { return false; }
            if let Some(slot) = ids.get_mut(count) { *slot = node.id; }
            count += 1;
            true
        }) {
            return None;
        }

        self.append_fresh_child(&mut inner, parent_id, child_id);
        if connected {
            // For small trees, preflight already located every slot. Hosts
            // need the shadow-including walk even when their light tree fits.
            if count <= ids.len() && inner.shadow_roots_by_host.is_empty() {
                for &id in &ids[..count] {
                    if let Some(Some(node)) = inner.nodes.get_mut(id.index()) {
                        node.connected = true;
                    }
                }
            } else {
                Self::connect_inserted_subtree(&mut inner, child_id);
            }
        }
        Some(count)
    }

    fn append_fresh_child(&self, inner: &mut DomTreeInner, parent: NodeId, child: NodeId) {
        self.parser_depth_cache.set(None);
        self.invalidate_form_caches();
        self.note_mutation();
        Self::invalidate_cssom_source(inner, child);
        Self::link_last_child(inner, parent, child);
    }

    pub fn append_child(&self, parent_id: NodeId, child_id: NodeId) {
        self.parser_depth_cache.set(None);
        // Per DOM spec, appending a node to itself is a HierarchyRequestError;
        // here we treat it as a no-op rather than panic. Without this the
        // sibling-pointer fixup below sets the node's prev_sibling to itself
        // and every later child-walk loops forever (same failure mode that
        // insert_before's self-cycle guard was added to prevent).
        if parent_id == child_id {
            return;
        }
        // A ShadowRoot is never itself an ordinary child, and moving a host
        // below its own root would create a cycle even though the root's parent
        // pointer is null. Follow both ordinary parents and root-to-host edges.
        let (parent_connected, child_connected, unparented) = {
            let inner = self.inner.borrow();
            let Some(Some(parent)) = inner.nodes.get(parent_id.index()) else { return };
            let Some(Some(child)) = inner.nodes.get(child_id.index()) else { return };
            // Shadow-including connectivity is uniform along every ancestor
            // chain. A disconnected child cannot contain a connected parent.
            if inner.shadow_roots.contains_key(&child_id)
                || ((!parent.connected || child.connected)
                    && Self::would_create_host_including_cycle(&inner, parent_id, child_id))
            {
                return;
            }
            (parent.connected, child.connected, child.is_detached_root())
        };
        if unparented {
            // Preserve form and stylesheet invalidation even for a subtree
            // that has no old sibling or parent links to remove.
            self.invalidate_form_caches();
        } else {
            self.detach_for_reparent(child_id, child_connected && !parent_connected);
        }

        let mut inner = self.borrow_inner_mut();
        if unparented { Self::invalidate_cssom_source(&mut inner, child_id); }
        Self::link_last_child(&mut inner, parent_id, child_id);
        if parent_connected && !child_connected {
            Self::connect_inserted_subtree(&mut inner, child_id);
        }
    }

    fn link_last_child(inner: &mut DomTreeInner, parent_id: NodeId, child_id: NodeId) {
        Self::invalidate_cssom_source(inner, parent_id);

        let old_last = inner.nodes.get(parent_id.index())
            .and_then(|n| n.as_ref())
            .and_then(|n| n.last_child);

        if let Some(Some(child)) = inner.nodes.get_mut(child_id.index()) {
            child.parent = Some(parent_id);
            child.prev_sibling = old_last;
            child.next_sibling = None;
        }

        if let Some(old_last_id) = old_last {
            if let Some(Some(old_last_node)) = inner.nodes.get_mut(old_last_id.index()) {
                old_last_node.next_sibling = Some(child_id);
            }
        }

        if let Some(Some(parent)) = inner.nodes.get_mut(parent_id.index()) {
            if parent.first_child.is_none() {
                parent.first_child = Some(child_id);
            }
            parent.last_child = Some(child_id);
        }
    }

    pub fn insert_before(&self, existing_id: NodeId, new_sibling_id: NodeId) {
        self.parser_depth_cache.set(None);
        // Per DOM spec: if the node being inserted IS the reference node,
        // the operation is a no-op (the node is already in its target
        // position). Without this, the linked-list fixup below sets the
        // node's prev_sibling and next_sibling to itself, creating a cycle
        // -- every later traversal (childNodes, querySelectorAll, etc) then
        // loops forever and the test page hangs while obscura burns RAM.
        if existing_id == new_sibling_id {
            return;
        }
        let (parent_id, parent_connected) = {
            let inner = self.inner.borrow();
            match inner.nodes.get(existing_id.index()).and_then(|n| n.as_ref()).and_then(|n| n.parent) {
                Some(parent) => {
                    let connected = inner
                        .nodes
                        .get(parent.index())
                        .and_then(|entry| entry.as_ref())
                        .is_some_and(|node| node.connected);
                    (parent, connected)
                }
                None => return,
            }
        };

        // Apply the same host-including cycle and root-node constraints as
        // append_child. A leaf host still needs this check because its hosted
        // root is not present in the ordinary child list.
        {
            let inner = self.inner.borrow();
            let new_exists = inner
                .nodes
                .get(new_sibling_id.index())
                .is_some_and(Option::is_some);
            if !new_exists
                || inner.shadow_roots.contains_key(&new_sibling_id)
                || Self::would_create_host_including_cycle(&inner, parent_id, new_sibling_id)
            {
                return;
            }
        }

        let child_connected = self.is_connected(new_sibling_id);
        self.detach_for_reparent(
            new_sibling_id,
            child_connected && !parent_connected,
        );

        // Read existing's prev AFTER detaching new. If new was existing's
        // immediate previous sibling, detach moved that pointer; using the
        // pre-detach value would splice new.next_sibling = new (a self-cycle)
        // and hang every later sibling walk. This is what hung ebay.com.
        let prev_id = {
            let inner = self.inner.borrow();
            inner.nodes.get(existing_id.index())
                .and_then(|n| n.as_ref())
                .and_then(|n| n.prev_sibling)
        };

        let mut inner = self.borrow_inner_mut();

        if let Some(Some(node)) = inner.nodes.get_mut(new_sibling_id.index()) {
            node.parent = Some(parent_id);
            node.prev_sibling = prev_id;
            node.next_sibling = Some(existing_id);
        }
        Self::invalidate_cssom_source(&mut inner, parent_id);

        if let Some(Some(node)) = inner.nodes.get_mut(existing_id.index()) {
            node.prev_sibling = Some(new_sibling_id);
        }

        if let Some(prev) = prev_id {
            if let Some(Some(node)) = inner.nodes.get_mut(prev.index()) {
                node.next_sibling = Some(new_sibling_id);
            }
        } else if let Some(Some(parent)) = inner.nodes.get_mut(parent_id.index()) {
            parent.first_child = Some(new_sibling_id);
        }
        if parent_connected && !child_connected {
            Self::connect_inserted_subtree(&mut inner, new_sibling_id);
        }
    }

    pub fn detach(&self, node_id: NodeId) {
        self.detach_for_reparent(node_id, true);
    }

    fn detach_for_reparent(&self, node_id: NodeId, disconnect: bool) {
        self.parser_depth_cache.set(None);
        self.invalidate_form_caches();
        let mut inner = self.borrow_inner_mut();

        // The document and registered ShadowRoots have no ordinary parent and
        // cannot be detached through light-tree mutation APIs.
        if node_id == inner.document || inner.shadow_roots.contains_key(&node_id) {
            return;
        }

        let (parent_id, prev_id, next_id) = match inner.nodes.get(node_id.index()).and_then(|n| n.as_ref()) {
            Some(node) => (node.parent, node.prev_sibling, node.next_sibling),
            None => return,
        };
        Self::invalidate_cssom_source(&mut inner, node_id);
        if parent_id.is_some() && !inner.parser_form_owners.is_empty() {
            let inner = &mut *inner;
            let nodes = &inner.nodes;
            inner.parser_form_owners.retain(|control, form| {
                !Self::ordinary_ancestor(nodes, node_id, *control)
                    && !Self::ordinary_ancestor(nodes, node_id, *form)
            });
        }
        if disconnect && inner
            .nodes
            .get(node_id.index())
            .and_then(|entry| entry.as_ref())
            .is_some_and(|node| node.connected)
        {
            if inner.focused.is_some_and(|focused|
                Self::ordinary_ancestor(&inner.nodes, node_id, focused)) {
                inner.focused = None;
            }
            Self::set_subtree_connected(&mut inner, node_id, false);
        }

        if let Some(prev) = prev_id {
            if let Some(Some(node)) = inner.nodes.get_mut(prev.index()) {
                node.next_sibling = next_id;
            }
        } else if let Some(parent_id) = parent_id {
            if let Some(Some(parent)) = inner.nodes.get_mut(parent_id.index()) {
                parent.first_child = next_id;
            }
        }

        if let Some(next) = next_id {
            if let Some(Some(node)) = inner.nodes.get_mut(next.index()) {
                node.prev_sibling = prev_id;
            }
        } else if let Some(parent_id) = parent_id {
            if let Some(Some(parent)) = inner.nodes.get_mut(parent_id.index()) {
                parent.last_child = prev_id;
            }
        }

        if let Some(Some(node)) = inner.nodes.get_mut(node_id.index()) {
            node.parent = None;
            node.prev_sibling = None;
            node.next_sibling = None;
        }
    }

    /// Detach a node from its parent AND remove it (and all descendants)
    /// from the id-index so that `getElementById` no longer returns them.
    /// Unlike `remove()`, this does NOT free the nodes — the JS side may
    /// still hold references to the wrappers.
    pub fn remove_child(&self, node_id: NodeId) {
        // Collect all id attribute values in the subtree. We snapshot them
        // before detaching so `get_attribute` can still see the tree.
        let ids_to_remove: Vec<String> = {
            let descendants = self.descendants(node_id);
            let inner = self.inner.borrow();
            let mut ids: Vec<String> = Vec::new();
            if let Some(Some(node)) = inner.nodes.get(node_id.index()) {
                if let Some(id_val) = node.get_attribute("id") {
                    ids.push(id_val.to_string());
                }
            }
            for desc_id in &descendants {
                if let Some(Some(node)) = inner.nodes.get(desc_id.index()) {
                    if let Some(id_val) = node.get_attribute("id") {
                        ids.push(id_val.to_string());
                    }
                }
            }
            ids
        };

        self.detach(node_id);

        let mut inner = self.borrow_inner_mut();
        for id_str in &ids_to_remove {
            inner.id_index.remove(id_str);
        }
    }

    pub fn remove(&self, node_id: NodeId) {
        let nodes_to_remove = self.inclusive_owned_subtrees(node_id);
        if nodes_to_remove.is_empty() {
            return;
        }
        self.detach(node_id);
        let mut inner = self.borrow_inner_mut();

        let mut ids_to_remove = Vec::new();
        for &id in &nodes_to_remove {
            if let Some(Some(node)) = inner.nodes.get(id.index()) {
                if let Some(id_val) = node.get_attribute("id") {
                    ids_to_remove.push(id_val.to_string());
                }
            }
        }

        for id_str in ids_to_remove {
            inner.id_index.remove(&id_str);
        }

        // Remove both directions before freeing any arena slot. Otherwise a
        // reused NodeId could inherit an old host/root relationship.
        for &id in &nodes_to_remove {
            if let Some(root) = inner.shadow_roots.remove(&id) {
                if inner.shadow_roots_by_host.get(&root.host) == Some(&id) {
                    inner.shadow_roots_by_host.remove(&root.host);
                }
            }
            if let Some(root_id) = inner.shadow_roots_by_host.remove(&id) {
                inner.shadow_roots.remove(&root_id);
            }
        }

        // Only free slots that are currently live. Freeing an out-of-range id
        // would panic on direct indexing, and freeing an already-freed slot
        // would push it onto the free list a second time — later handing the
        // same NodeId to two live nodes (aliasing).
        if !inner.parser_form_owners.is_empty() {
            let freed: HashSet<_> = nodes_to_remove.iter().copied().collect();
            inner.parser_form_owners.retain(|control, form| {
                !freed.contains(control) && !freed.contains(form)
            });
        }
        for id in nodes_to_remove {
            if matches!(inner.nodes.get(id.index()), Some(Some(_))) {
                inner.form_controls.remove(&id);
                if let Some(metadata) = inner.node_generations.as_mut() {
                    metadata.parser_started_scripts.remove(&id);
                }
                inner.nodes[id.index()] = None;
                inner.free_list.push(id.0);
            }
        }
    }

    /// Collect an ordinary subtree plus every shadow tree owned by a host in
    /// that subtree. This is used only by the arena-freeing path; normal DOM
    /// traversal must remain tree-scoped and therefore never follows host edges.
    fn inclusive_owned_subtrees(&self, node_id: NodeId) -> Vec<NodeId> {
        let inner = self.inner.borrow();
        if !inner
            .nodes
            .get(node_id.index())
            .is_some_and(Option::is_some)
        {
            return Vec::new();
        }

        let mut result = Vec::new();
        let mut seen = HashSet::new();
        let mut stack = vec![node_id];
        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }
            let Some(node) = inner
                .nodes
                .get(current.index())
                .and_then(|entry| entry.as_ref())
            else {
                continue;
            };
            result.push(current);

            if let Some(root) = inner.shadow_roots_by_host.get(&current) {
                stack.push(*root);
            }

            let mut children = Vec::new();
            let mut child = node.first_child;
            while let Some(child_id) = child {
                children.push(child_id);
                if children.len() > inner.nodes.len() {
                    break;
                }
                child = inner
                    .nodes
                    .get(child_id.index())
                    .and_then(|entry| entry.as_ref())
                    .and_then(|entry| entry.next_sibling);
            }
            stack.extend(children.into_iter().rev());
        }
        result
    }

    /// Find an immediate child without allocating a child-list snapshot.
    pub fn find_child(&self, parent: NodeId, matches: impl FnMut(&Node) -> bool) -> Option<NodeId> {
        self.find_child_from_edge(parent, false, matches)
    }

    pub fn element_child_from_edge(&self, parent: NodeId, last: bool) -> Option<NodeId> {
        self.find_child_from_edge(parent, last, Node::is_element)
    }

    fn find_child_from_edge(&self, parent: NodeId, last: bool, mut matches: impl FnMut(&Node) -> bool) -> Option<NodeId> {
        let inner = self.inner.borrow();
        let parent = inner.nodes.get(parent.index())?.as_ref()?;
        let mut child = if last { parent.last_child } else { parent.first_child };
        // Keep the same corrupt-sibling backstop as children().
        for _ in 0..inner.nodes.len() {
            let id = child?;
            let node = inner.nodes.get(id.index())?.as_ref()?;
            if matches(node) { return Some(id); }
            child = if last { node.prev_sibling } else { node.next_sibling };
        }
        None
    }

    pub fn children(&self, node_id: NodeId) -> Vec<NodeId> {
        let inner = self.inner.borrow();
        let mut result = Vec::new();
        let mut current = inner.nodes.get(node_id.index())
            .and_then(|n| n.as_ref())
            .and_then(|n| n.first_child);
        while let Some(child_id) = current {
            result.push(child_id);
            // Defense in depth: a valid sibling chain is at most nodes.len()
            // long. Exceeding that means next_sibling forms a cycle (which the
            // append_child / insert_before guards prevent); stop rather than
            // loop forever. On a valid tree this bound is never reached.
            if result.len() > inner.nodes.len() {
                break;
            }
            current = inner.nodes.get(child_id.index())
                .and_then(|n| n.as_ref())
                .and_then(|n| n.next_sibling);
        }
        result
    }

    /// HTML table rows: header sections first, body/direct rows in tree order,
    /// and footer sections last. Nested tables do not contribute rows.
    pub fn table_rows(&self, table: NodeId) -> Option<Vec<NodeId>> {
        let html_tag = |id| self.html_element_local_name(id);
        if html_tag(table).as_ref().map(|tag| tag.as_ref()) != Some("table") {
            return None;
        }
        let mut head = Vec::new();
        let mut body = Vec::new();
        let mut foot = Vec::new();
        for child in self.children(table) {
            let Some(tag) = html_tag(child) else { continue };
            let rows = match tag.as_ref() {
                "tr" => { body.push(child); continue; }
                "thead" => &mut head,
                "tbody" => &mut body,
                "tfoot" => &mut foot,
                _ => continue,
            };
            rows.extend(self.children(child).into_iter().filter(|row| {
                html_tag(*row).as_ref().map(|tag| tag.as_ref()) == Some("tr")
            }));
        }
        head.extend(body);
        head.extend(foot);
        Some(head)
    }

    fn html_named_children(&self, parent: NodeId, parents: &[&str], children: &[&str]) -> Option<Vec<NodeId>> {
        let tag = self.html_element_local_name(parent)?;
        if !parents.contains(&tag.as_ref()) { return None; }
        Some(self.children(parent).into_iter().filter(|child| {
            self.html_element_local_name(*child).is_some_and(|tag| children.contains(&tag.as_ref()))
        }).collect())
    }

    pub fn table_interface(&self, node: NodeId) -> Option<&'static str> {
        match self.html_element_local_name(node)?.as_ref() {
            "table" => Some("HTMLTableElement"),
            "thead" | "tbody" | "tfoot" => Some("HTMLTableSectionElement"),
            "tr" => Some("HTMLTableRowElement"),
            "td" | "th" => Some("HTMLTableCellElement"),
            _ => None,
        }
    }

    pub fn table_sections(&self, table: NodeId, section: &str) -> Option<Vec<NodeId>> {
        if !["thead", "tbody", "tfoot"].contains(&section) { return None; }
        self.html_named_children(table, &["table"], &[section])
    }

    pub fn table_section_rows(&self, section: NodeId) -> Option<Vec<NodeId>> {
        self.html_named_children(section, &["thead", "tbody", "tfoot"], &["tr"])
    }

    pub fn table_row_cells(&self, row: NodeId) -> Option<Vec<NodeId>> {
        self.html_named_children(row, &["tr"], &["td", "th"])
    }

    pub fn table_row_index(&self, row: NodeId, section_only: bool) -> Option<isize> {
        if self.html_element_local_name(row)?.as_ref() != "tr" { return None; }
        let Some(parent) = self.with_node(row, |node| node.parent).flatten() else { return Some(-1) };
        let rows = match self.html_element_local_name(parent).as_ref().map(|tag| tag.as_ref()) {
            Some("table") => self.table_rows(parent),
            Some("thead" | "tbody" | "tfoot") if section_only => self.table_section_rows(parent),
            Some("thead" | "tbody" | "tfoot") => {
                self.with_node(parent, |node| node.parent).flatten().and_then(|table| self.table_rows(table))
            }
            _ => None,
        };
        Some(rows.and_then(|rows| rows.iter().position(|candidate| *candidate == row))
            .map(|index| index as isize).unwrap_or(-1))
    }

    pub fn table_cell_index(&self, cell: NodeId) -> Option<isize> {
        let tag = self.html_element_local_name(cell)?;
        if !["td", "th"].contains(&tag.as_ref()) { return None; }
        let cells = self.with_node(cell, |node| node.parent).flatten()
            .and_then(|row| self.table_row_cells(row));
        Some(cells.and_then(|cells| cells.iter().position(|candidate| *candidate == cell))
            .map(|index| index as isize).unwrap_or(-1))
    }

    fn html_element_local_name(&self, id: NodeId) -> Option<LocalName> {
        self.with_node(id, |node| {
            node.as_element().filter(|name| {
                name.ns.as_ref() == "http://www.w3.org/1999/xhtml"
            }).map(|name| name.local.clone())
        }).flatten()
    }

    fn ordinary_ancestor(nodes: &[Option<Node>], ancestor: NodeId, node: NodeId) -> bool {
        let mut current = Some(node);
        for _ in 0..=nodes.len() {
            let Some(id) = current else { return false };
            if id == ancestor { return true; }
            current = nodes.get(id.index()).and_then(Option::as_ref).and_then(|node| node.parent);
        }
        eprintln!("obscura: form-owner ancestor cap hit - tree has a cycle");
        false
    }

    fn form_cache_active(&self) -> bool {
        Arc::strong_count(&self.form_cache_generation) > 1
            || !self.form_cache_observers.borrow().is_empty()
            || !self.form_id_cache.borrow().is_empty()
            || !self.form_controls_cache.borrow().is_empty()
    }

    fn invalidate_form_caches(&self) {
        let generation = self.form_cache_generation.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        self.form_cache_observers.borrow_mut().retain(|observer| {
            if let Some(observer) = observer.upgrade() {
                observer(generation);
                true
            } else { false }
        });
        self.form_id_cache.borrow_mut().clear();
        self.form_controls_cache.borrow_mut().clear();
    }

    pub fn form_cache_generation_handle(&self) -> Arc<AtomicU64> {
        self.form_cache_generation.clone()
    }

    pub fn watch_form_cache_generation(&self, observer: Weak<dyn Fn(u64) + Send + Sync>) {
        self.form_cache_observers.borrow_mut().push(observer);
    }

    fn ordinary_root(inner: &DomTreeInner, node: NodeId) -> Option<NodeId> {
        let mut current = node;
        for _ in 0..=inner.nodes.len() {
            let node = inner.nodes.get(current.index())?.as_ref()?;
            match node.parent {
                Some(parent) => current = parent,
                None => return Some(current),
            }
        }
        eprintln!("obscura: form-owner root cap hit - tree has a cycle");
        None
    }

    fn html_tag(node: &Node) -> Option<&str> {
        node.as_element().filter(|name| name.ns.as_ref() == "http://www.w3.org/1999/xhtml")
            .map(|name| name.local.as_ref())
    }

    fn is_listed_control(node: &Node) -> bool {
        matches!(Self::html_tag(node), Some("button" | "fieldset" | "input" | "object" | "output" | "select" | "textarea"))
    }

    // One borrowed preorder walk, carrying the nearest form rather than doing
    // a DOM op and ancestor walk for every control. Shadow trees stay separate.
    fn visit_form_tree(
        inner: &DomTreeInner, root: NodeId,
        mut visit: impl FnMut(NodeId, &Node, Option<NodeId>) -> bool,
    ) -> Option<()> {
        let mut next = Some((root, None));
        let mut siblings = Vec::new();
        let mut remaining = inner.nodes.len();
        while let Some((id, owner)) = next.take() {
            if remaining == 0 {
                eprintln!("obscura: form-controls traversal cap hit - tree has a cycle");
                return None;
            }
            remaining -= 1;
            let node = inner.nodes.get(id.index())?.as_ref()?;
            if !visit(id, node, owner) { return Some(()); }
            let sibling = if id == root { None } else { node.next_sibling.map(|id| (id, owner)) };
            if let Some(child) = node.first_child {
                if let Some(sibling) = sibling { siblings.push(sibling); }
                next = Some((child, if Self::html_tag(node) == Some("form") { Some(id) } else { owner }));
            } else {
                next = sibling.or_else(|| siblings.pop());
            }
        }
        Some(())
    }

    pub fn set_parser_form_owner(&self, control: NodeId, form: NodeId, parent: NodeId) {
        if self.is_inclusive_ancestor(form, parent) { return; }
        self.invalidate_form_caches();
        self.borrow_inner_mut().parser_form_owners.insert(control, form);
    }

    /// Resolve explicit, parser and ancestor ownership within one ordinary tree.
    pub fn form_owner(&self, control: NodeId) -> Option<NodeId> {
        let inner = self.inner.borrow();
        let node = inner.nodes.get(control.index())?.as_ref()?;
        if Self::is_listed_control(node) {
            if let Some(id) = node.get_attribute("form").filter(|_| node.connected) {
                if id.is_empty() { return None; }
                let root = Self::ordinary_root(&inner, control)?;
                if let Some(ids) = self.form_id_cache.borrow().get(&root) {
                    return ids.get(id).copied().filter(|nid| {
                        inner.nodes.get(nid.index()).and_then(Option::as_ref)
                            .is_some_and(|node| Self::html_tag(node) == Some("form"))
                    });
                }
                let mut ids = HashMap::new();
                Self::visit_form_tree(&inner, root, |nid, node, _| {
                    if node.is_element() {
                        if let Some(id) = node.get_attribute("id") { ids.entry(id.to_owned()).or_insert(nid); }
                    }
                    true
                })?;
                let found = ids.get(id).copied().filter(|nid| {
                    inner.nodes.get(nid.index()).and_then(Option::as_ref)
                        .is_some_and(|node| Self::html_tag(node) == Some("form"))
                });
                self.form_id_cache.borrow_mut().insert(root, ids);
                return found;
            }
            if let Some(owner) = inner.parser_form_owners.get(&control).copied() {
                if Self::ordinary_root(&inner, owner).is_some_and(|root| {
                    Some(root) == Self::ordinary_root(&inner, control)
                }) {
                    return Some(owner);
                }
            }
        }
        let mut parent = node.parent;
        for _ in 0..=inner.nodes.len() {
            let id = parent?;
            let node = inner.nodes.get(id.index())?.as_ref()?;
            if Self::html_tag(node) == Some("form") { return Some(id); }
            parent = node.parent;
        }
        eprintln!("obscura: form-owner ancestor cap hit - tree has a cycle");
        None
    }

    /// Listed controls owned by a form, in tree order, without selector parsing
    /// or per-control JavaScript ownership checks.
    pub fn form_controls(&self, form: NodeId) -> Option<Vec<NodeId>> {
        let inner = self.inner.borrow();
        let node = inner.nodes.get(form.index())?.as_ref()?;
        if Self::html_tag(node) != Some("form") { return None; }
        if let Some(controls) = self.form_controls_cache.borrow().get(&form) {
            return Some(controls.clone());
        }
        let id = node.get_attribute("id").filter(|id| !id.is_empty());
        let has_parser_controls = inner.parser_form_owners.values().any(|owner| *owner == form);
        let root = if (node.connected && id.is_some()) || has_parser_controls {
            Self::ordinary_root(&inner, form)?
        } else { form };
        let mut first_id = None;
        let mut candidates = Vec::new();
        Self::visit_form_tree(&inner, root, |nid, node, ancestor_form| {
            if first_id.is_none() && id.is_some() && node.is_element() && node.get_attribute("id") == id {
                first_id = Some(nid);
            }
            if Self::is_listed_control(node) {
                if let Some(attribute) = node.get_attribute("form").filter(|_| node.connected) {
                    if Some(attribute) == id { candidates.push((nid, true)); }
                } else {
                    let owner = inner.parser_form_owners.get(&nid).copied().or(ancestor_form);
                    if owner == Some(form) { candidates.push((nid, false)); }
                }
            }
            true
        })?;
        let controls: Vec<_> = candidates.into_iter().filter_map(|(nid, explicit)| {
            (!explicit || first_id == Some(form)).then_some(nid)
        }).collect();
        self.form_controls_cache.borrow_mut().insert(form, controls.clone());
        Some(controls)
    }

    /// Options owned by this select, excluding nested select, datalist and
    /// option subtrees rather than treating every descendant as an option.
    pub fn select_options(&self, select: NodeId) -> Option<Vec<NodeId>> {
        if self.html_element_local_name(select).as_ref().map(|name| name.as_ref()) != Some("select") {
            return None;
        }
        let mut options = Vec::new();
        let mut pending: Vec<_> = self.children(select).into_iter().rev().collect();
        let mut remaining = self.node_slot_count();
        while let Some(node) = pending.pop() {
            if remaining == 0 {
                eprintln!("obscura: select-options traversal cap hit - tree has a cycle");
                return None;
            }
            remaining -= 1;
            match self.html_element_local_name(node).as_ref().map(|name| name.as_ref()) {
                Some("option") => options.push(node),
                Some("select" | "datalist") => {},
                _ => pending.extend(self.children(node).into_iter().rev()),
            }
        }
        Some(options)
    }

    pub fn option_index(&self, option: NodeId) -> Option<usize> {
        if self.html_element_local_name(option).as_ref().map(|name| name.as_ref()) != Some("option") {
            return None;
        }
        let mut parent = self.with_node(option, |node| node.parent).flatten();
        let mut remaining = self.node_slot_count();
        while let Some(node) = parent {
            if remaining == 0 {
                eprintln!("obscura: option-index traversal cap hit - tree has a cycle");
                return None;
            }
            remaining -= 1;
            match self.html_element_local_name(node).as_ref().map(|name| name.as_ref()) {
                Some("select") => return self.select_options(node)
                    .map(|options| options.iter().position(|id| *id == option).unwrap_or(0)),
                Some("datalist" | "option") => return Some(0),
                _ => parent = self.with_node(node, |node| node.parent).flatten(),
            }
        }
        Some(0)
    }

    /// Snapshot the direct children of `host`'s shadow root. Ordinary
    /// `children(host)` continues to return only light children.
    pub fn shadow_children(&self, host: NodeId) -> Option<Vec<NodeId>> {
        let root = self.shadow_root(host)?;
        Some(self.children(root))
    }

    /// Test a light subtree in preorder, borrowing the arena once for the
    /// entire walk. The predicate must not mutate the tree.
    #[inline]
    pub fn all_in_subtree(&self, root: NodeId, test: impl FnMut(&Node) -> bool) -> bool {
        Self::all_in_subtree_inner(&self.inner.borrow(), root, test)
    }

    #[inline]
    fn all_in_subtree_inner(inner: &DomTreeInner, root: NodeId, mut test: impl FnMut(&Node) -> bool) -> bool {
        let mut current = root;
        // Rows of cells with text need only one deferred sibling at a time.
        let mut deferred = None;
        let mut stack = Vec::new();
        for _ in 0..inner.nodes.len() {
            let Some(Some(node)) = inner.nodes.get(current.index()) else { return false };
            if node.id != current || !test(node) { return false; }
            let sibling = if current == root { None } else { node.next_sibling };
            if let Some(child) = node.first_child {
                if let Some(next) = sibling {
                    if let Some(earlier) = deferred.replace(next) { stack.push(earlier); }
                }
                current = child;
            } else if let Some(next) = sibling {
                current = next;
            } else if let Some(next) = deferred {
                current = next;
                deferred = stack.pop();
            } else {
                return true;
            }
        }
        false // A broken cycle cannot qualify for a fast path.
    }

    /// Preorder traversal for synchronous reads such as selectors.
    /// Unlike `descendants`, this does not allocate a snapshot of the subtree
    /// before the first result. Only deferred siblings on the current ancestor
    /// path are retained, and no RefCell borrow survives an iterator step.
    /// Callers that can mutate the tree or run callbacks during traversal
    /// should use `descendants` to snapshot the original order instead.
    pub fn descendants_iter(&self, node_id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut next = self.with_node(node_id, |node| node.first_child).flatten();
        let mut siblings = Vec::new();
        let mut remaining = self.node_slot_count();
        std::iter::from_fn(move || {
            let current = next.take()?;
            if remaining == 0 {
                eprintln!("obscura: descendants iterator cap hit at node {} - tree has a cycle", node_id.index());
                siblings.clear();
                return None;
            }
            remaining -= 1;
            let (child, sibling) = self
                .with_node(current, |node| (node.first_child, node.next_sibling))
                .unwrap_or_default();
            if let Some(child) = child {
                if let Some(sibling) = sibling {
                    siblings.push(sibling);
                }
                next = Some(child);
            } else {
                next = sibling.or_else(|| siblings.pop());
            }
            Some(current)
        })
    }

    pub fn descendants(&self, node_id: NodeId) -> Vec<NodeId> {
        let inner = self.inner.borrow();
        let node = |id: NodeId| inner.nodes.get(id.index()).and_then(|n| n.as_ref());
        let mut result = Vec::new();
        // Preorder over the first_child / next_sibling links. Only the deferred
        // sibling of each ancestor on the current path is kept, so a leaf costs
        // no allocation.
        let mut siblings = Vec::new();
        let mut next = node(node_id).and_then(|n| n.first_child);
        while let Some(current) = next {
            result.push(current);
            // Defense in depth: a well-formed subtree has at most nodes.len()
            // descendants. Exceeding that means the parent/child or sibling
            // graph is cyclic (which the append_child / insert_before guards
            // prevent); stop rather than grow the result forever and wedge the
            // engine. On a valid tree this bound is never reached.
            if result.len() > inner.nodes.len() {
                eprintln!(
                    "obscura: descendants() cap hit at node {} ({} nodes) - tree has a cycle",
                    node_id.index(),
                    inner.nodes.len()
                );
                break;
            }
            let (child, sibling) = node(current)
                .map(|n| (n.first_child, n.next_sibling))
                .unwrap_or_default();
            next = match child {
                Some(child) => {
                    siblings.extend(sibling);
                    Some(child)
                }
                None => sibling.or_else(|| siblings.pop()),
            };
        }

        result
    }

    /// Snapshot the descendants of `host`'s shadow tree without including the
    /// ShadowRoot node itself.
    pub fn shadow_descendants(&self, host: NodeId) -> Option<Vec<NodeId>> {
        let root = self.shadow_root(host)?;
        Some(self.descendants(root))
    }

    /// Whether `node` is an HTML `<slot>` element. Slot assignment is defined
    /// only for HTML slots; same-local-name elements in other namespaces do
    /// not participate in the flattened tree.
    pub fn is_html_slot_element(&self, node: NodeId) -> bool {
        self.with_node(node, |node| {
            node.as_element().is_some_and(|name| {
                name.ns.as_ref() == "http://www.w3.org/1999/xhtml"
                    && name.local.as_ref() == "slot"
            })
        }).unwrap_or(false)
    }

    fn first_slot_named(&self, root: NodeId, name: &str) -> Option<NodeId> {
        let generation = self.mutation_generation();
        let matches = |id| self.with_node(id, |node| {
            node.as_element().is_some_and(|tag| tag.ns == ns!(html) && tag.local == local_name!("slot"))
                && node.get_attribute("name").unwrap_or("") == name
        }).unwrap_or(false);
        // The first child can settle a common default-slot lookup without an iterator.
        let first = self.with_node(root, |node| node.first_child).flatten()?;
        if matches(first) {
            return Some(first);
        }
        if let Some((at, scope, slot)) = self.last_named_slot.get() {
            if at == generation && scope == root && matches(slot) {
                return Some(slot);
            }
        }
        let slot = self.descendants_iter(root).skip(1).find(|id| matches(*id))?;
        self.last_named_slot.set(Some((generation, root, slot)));
        Some(slot)
    }

    /// Return the first slot to which `node` is assigned.
    ///
    /// The node must be a direct light child of a shadow host. Element slot
    /// names and slot `name` values compare as exact strings; text nodes use
    /// the empty/default name. The first same-name slot in shadow-tree order
    /// wins, matching the HTML slot assignment algorithm.
    pub fn assigned_slot(&self, node: NodeId) -> Option<NodeId> {
        let parent = self.with_node(node, |node| node.parent).flatten()?;
        let root = self.shadow_root(parent)?;
        let info = self.shadow_root_info(root)?;
        match info.slot_assignment {
            SlotAssignmentMode::Manual => {
                let is_slottable = self.with_node(node, |n| {
                    n.is_element() || matches!(n.data, NodeData::Text { .. })
                })?;
                if !is_slottable {
                    return None;
                }
                let candidates: Vec<NodeId> = {
                    let inner = self.inner.borrow();
                    inner
                        .manual_slot_assignments
                        .iter()
                        .filter_map(|(&slot, assigned)| {
                            assigned.contains(&node).then_some(slot)
                        })
                        .collect()
                };
                candidates.into_iter().find(|&slot| {
                    self.is_html_slot_element(slot)
                        && self.containing_shadow_root(slot) == Some(root)
                })
            }
            SlotAssignmentMode::Named => self
                .with_node(node, |node| {
                    let name = if node.is_element() {
                        node.get_attribute("slot").unwrap_or("")
                    } else if node.text_content_of_text_node().is_some() {
                        ""
                    } else {
                        return None;
                    };
                    self.first_slot_named(root, name)
                })
                .flatten(),
        }
    }

    /// Nodes directly assigned to an HTML slot. For named assignment, the first
    /// same-name slot wins; for manual assignment, returns nodes previously
    /// passed to `assign_slot_nodes` that are still direct light children of
    /// the shadow host. `None` means `slot` is not a slot in a shadow tree.
    pub fn assigned_nodes(&self, slot: NodeId) -> Option<Vec<NodeId>> {
        if !self.is_html_slot_element(slot) {
            return None;
        }
        let root = self.containing_shadow_root(slot)?;
        let info = self.shadow_root_info(root)?;
        let host = info.host;
        match info.slot_assignment {
            SlotAssignmentMode::Manual => {
                let assigned = self
                    .inner
                    .borrow()
                    .manual_slot_assignments
                    .get(&slot)
                    .cloned()
                    .unwrap_or_default();
                Some(
                    assigned
                        .into_iter()
                        .filter(|&candidate| {
                            self.with_node(candidate, |node| {
                                node.parent == Some(host)
                                    && (node.is_element()
                                        || matches!(node.data, NodeData::Text { .. }))
                            })
                            .unwrap_or(false)
                        })
                        .collect(),
                )
            }
            SlotAssignmentMode::Named => {
                let name = self.with_node(slot, |slot| {
                    slot.get_attribute("name").unwrap_or("").to_owned()
                })?;
                if self.first_slot_named(root, &name) != Some(slot) {
                    return Some(Vec::new());
                }
                Some(
                    self.children(host)
                        .into_iter()
                        .filter(|candidate| {
                            self.with_node(*candidate, |node| {
                                let candidate_name = if node.is_element() {
                                    node.get_attribute("slot").unwrap_or("")
                                } else if node.text_content_of_text_node().is_some() {
                                    ""
                                } else {
                                    return false;
                                };
                                candidate_name == name
                            })
                            .unwrap_or(false)
                        })
                        .collect(),
                )
            }
        }
    }

    /// Flattened children for an HTML slot. Assigned nodes replace fallback
    /// children; an unassigned slot exposes its ordinary child list.
    pub fn slot_rendered_children(&self, slot: NodeId) -> Option<Vec<NodeId>> {
        let assigned = self.assigned_nodes(slot)?;
        Some(if assigned.is_empty() {
            self.children(slot)
        } else {
            assigned
        })
    }

    /// Returns the node after `current` in document order, without leaving the
    /// subtree rooted at `root`.
    ///
    /// Keeping the ancestor climb inside the DOM avoids one JS/native crossing
    /// per ancestor when a TreeWalker reaches a deep leaf.
    pub fn next_in_subtree(&self, root: NodeId, current: NodeId) -> Option<NodeId> {
        let inner = self.inner.borrow();
        let current_node = inner.nodes.get(current.index())?.as_ref()?;
        if let Some(child) = current_node.first_child {
            return Some(child);
        }
        Self::climb_to_next_sibling(&inner, root, current)
    }

    /// Returns the node after the whole subtree rooted at `current`, in document
    /// order, without leaving the subtree rooted at `root`.
    ///
    /// This is `next_in_subtree` minus the descend-into-children step, which is
    /// what `NodeFilter.FILTER_REJECT` needs: it rejects a node *and* its
    /// descendants, unlike `FILTER_SKIP`, which only skips the node itself and
    /// is served by `next_in_subtree`.
    pub fn next_after_subtree(&self, root: NodeId, current: NodeId) -> Option<NodeId> {
        let inner = self.inner.borrow();
        Self::climb_to_next_sibling(&inner, root, current)
    }

    /// Returns the node before `current` in document order, without leaving the
    /// subtree rooted at `root`. `root` has no predecessor within its own
    /// subtree, but it is itself reachable as one — a NodeIterator can return
    /// its root, unlike a TreeWalker.
    ///
    /// A NodeIterator applies no subtree pruning (DOM 6.2: FILTER_REJECT
    /// behaves as FILTER_SKIP), so unlike the TreeWalker's backward walk the
    /// whole step fits here instead of being interleaved with filter calls.
    pub fn prev_in_subtree(&self, root: NodeId, current: NodeId) -> Option<NodeId> {
        let inner = self.inner.borrow();
        if current == root {
            return None;
        }
        let current_node = inner.nodes.get(current.index())?.as_ref()?;

        let Some(prev) = current_node.prev_sibling else {
            // No previous sibling: the parent immediately precedes `current`.
            return current_node.parent;
        };

        // Otherwise it is the previous sibling's deepest last descendant.
        let mut node_id = prev;
        for _ in 0..=inner.nodes.len() {
            let node = inner.nodes.get(node_id.index())?.as_ref()?;
            match node.last_child {
                Some(child) => node_id = child,
                None => return Some(node_id),
            }
        }

        // Same defense in depth as the forward walk: a malformed tree must not
        // spin here.
        None
    }

    /// Follow `current`'s next sibling, climbing ancestors until one has a next
    /// sibling — without stepping outside `root`.
    fn climb_to_next_sibling(
        inner: &DomTreeInner,
        root: NodeId,
        current: NodeId,
    ) -> Option<NodeId> {
        let mut node_id = current;
        for _ in 0..=inner.nodes.len() {
            if node_id == root {
                return None;
            }
            let node = inner.nodes.get(node_id.index())?.as_ref()?;
            if let Some(sibling) = node.next_sibling {
                return Some(sibling);
            }
            node_id = node.parent?;
        }

        // Parent cycles are prevented by the mutation APIs. Keep a hard bound
        // here as defense in depth for a malformed tree.
        None
    }

    /// The node holding a `<template>` element's contents.
    ///
    /// The parser puts template children in a separate contents document rather
    /// than under the element (HTML spec), so this is the only way to reach
    /// them. Templates built with `createElement` have no contents node yet, so
    /// one is allocated on demand — `.content` must be usable either way.
    ///
    /// Returns `None` for a non-element node.
    pub fn template_contents(&self, node_id: NodeId) -> Option<NodeId> {
        {
            let inner = self.inner.borrow();
            let node = inner.nodes.get(node_id.index())?.as_ref()?;
            match &node.data {
                NodeData::Element { template_contents, .. } => {
                    if let Some(existing) = *template_contents {
                        return Some(existing);
                    }
                }
                _ => return None,
            }
        }

        // Borrow released above: `new_node` takes its own mutable borrow.
        // Matches what the tree sink allocates for a parsed template.
        let contents = self.new_node(NodeData::Document);
        let mut inner = self.borrow_inner_mut();
        if let Some(Some(node)) = inner.nodes.get_mut(node_id.index()) {
            if let NodeData::Element { template_contents, .. } = &mut node.data {
                *template_contents = Some(contents);
                return Some(contents);
            }
        }
        None
    }

    pub fn ancestors(&self, node_id: NodeId) -> Vec<NodeId> {
        let inner = self.inner.borrow();
        let mut result = Vec::new();
        let mut current = inner.nodes.get(node_id.index())
            .and_then(|n| n.as_ref())
            .and_then(|n| n.parent);
        while let Some(parent_id) = current {
            result.push(parent_id);
            // Defense in depth: a valid parent chain is at most nodes.len()
            // long. Exceeding that means parent forms a cycle (which the
            // reparenting guards prevent); stop rather than loop forever.
            if result.len() > inner.nodes.len() {
                break;
            }
            current = inner.nodes.get(parent_id.index())
                .and_then(|n| n.as_ref())
                .and_then(|n| n.parent);
        }
        result
    }

    pub fn get_element_by_id(&self, id: &str) -> Option<NodeId> {
        let indexed = self.inner.borrow().id_index.get(id).copied();
        if indexed.is_some_and(|node| self.containing_shadow_root(node).is_none()) {
            return indexed;
        }

        // Creation happens before insertion, so the O(1) best-effort index can
        // point at a shadow descendant. Never expose that node through
        // document.getElementById; recover the first matching light-tree
        // element in document order instead. Detached and template-content
        // nodes retain the legacy best-effort lookup behavior used internally.
        self.find_document_id(id)
    }

    /// Document lookup must reject detached and shadow-tree index entries.
    pub fn document_element_by_id(&self, id: &str) -> Option<NodeId> {
        let doc = self.document();
        let indexed = self.inner.borrow().id_index.get(id).copied();
        if let Some(node) = indexed {
            if node != doc && self.is_inclusive_ancestor(doc, node)
                && self.with_node(node, |n| n.get_attribute("id") == Some(id)) == Some(true)
            {
                return Some(node);
            }
        }
        self.find_document_id(id)
    }

    fn find_document_id(&self, id: &str) -> Option<NodeId> {
        self.descendants_iter(self.document()).find(|node_id| {
            self.with_node(*node_id, |node| node.get_attribute("id") == Some(id))
                .unwrap_or(false)
        })
    }

    pub fn text_content(&self, node_id: NodeId) -> String {
        self.with_text_content(node_id, |text| text.into_owned())
    }

    /// Borrow leaf text for the duration of a read. The callback runs
    /// while the tree is borrowed and must not mutate it.
    pub fn with_text_content<R>(
        &self,
        node_id: NodeId,
        read: impl FnOnce(std::borrow::Cow<'_, str>) -> R,
    ) -> R {
        use std::borrow::Cow;
        let inner = self.inner.borrow();
        // Per DOM spec, calling textContent ON a CharacterData node
        // (Text, Comment, ProcessingInstruction) returns its .data.
        // Calling textContent on an Element walks descendants and
        // concatenates Text node content only (Comment + PI are
        // skipped). Handle the direct-CharacterData case here so the
        // descent helper can keep its element-centric behavior.
        if let Some(Some(node)) = inner.nodes.get(node_id.index()) {
            match &node.data {
                NodeData::Text { contents } => return read(Cow::Borrowed(contents)),
                NodeData::Comment { contents } => return read(Cow::Borrowed(contents)),
                NodeData::ProcessingInstruction { data, .. } => return read(Cow::Borrowed(data)),
                _ => {}
            }
            // Empty elements and a single text child need no traversal stack.
            let Some(first) = node.first_child else { return read(Cow::Borrowed("")) };
            if node.last_child == Some(first) {
                if let Some(Some(Node { data: NodeData::Text { contents }, .. })) =
                    inner.nodes.get(first.index())
                {
                    return read(Cow::Borrowed(contents));
                }
            }
        }
        let mut result = String::new();
        collect_text_inner(&inner, node_id, &mut result);
        read(Cow::Owned(result))
    }

    pub fn append_text(&self, parent_id: NodeId, text: &str) {
        let last_child_is_text = {
            let inner = self.inner.borrow();
            inner.nodes.get(parent_id.index())
                .and_then(|n| n.as_ref())
                .and_then(|n| n.last_child)
                .and_then(|lc| inner.nodes.get(lc.index()))
                .and_then(|n| n.as_ref())
                .map(|n| n.is_text())
                .unwrap_or(false)
        };

        if last_child_is_text {
            // Re-read last_child without unwrap: if it vanished between the two
            // borrows, fall through to appending a fresh text node rather than
            // panicking (a panic here aborts the whole engine via V8_Fatal).
            let last_child_id = {
                let inner = self.inner.borrow();
                inner.nodes.get(parent_id.index())
                    .and_then(|n| n.as_ref())
                    .and_then(|n| n.last_child)
            };
            if let Some(last_child_id) = last_child_id {
                let mut inner = self.borrow_inner_mut();
                if let Some(Some(node)) = inner.nodes.get_mut(last_child_id.index()) {
                    if let NodeData::Text { contents } = &mut node.data {
                        contents.push_str(text);
                        return;
                    }
                }
            }
        }

        let text_id = self.new_node(NodeData::Text {
            contents: text.to_string(),
        });
        self.append_child(parent_id, text_id);
    }

    /// The node whose children are a parsed fragment's top-level nodes: the
    /// synthetic root `<html>` element html5ever wraps a fragment in, or the
    /// document if there is none. Importing this node's children reproduces the
    /// fragment as written.
    ///
    /// This must NOT descend into a synthesized `<body>`. A `<body>` child of the
    /// root only appears when the fragment is parsed in the `<html>` context
    /// (documentElement.innerHTML), where html5ever's "before head" mode
    /// synthesizes both `<head>` and `<body>`; returning the body there dropped
    /// the head siblings. Every other element context leaves the parsed content
    /// directly under the root, so it is unaffected.
    pub fn fragment_root(&self) -> NodeId {
        let doc = self.document();
        for child in self.children(doc) {
            if let Some(n) = self.get_node(child) {
                if n.as_element().map(|name| name.local.as_ref() == "html").unwrap_or(false) {
                    return child;
                }
            }
        }
        doc
    }

    /// Import fresh nodes for an innerHTML setter. The return value is a
    /// conservative indication that script inerting may be needed.
    pub fn import_html_fragment(
        &self, parent: NodeId, html: &str, context: Option<QualName>,
    ) -> bool {
        // parse_fragment_with_context uses fixed options and scripting mode.
        // Key on the entire input and qualified name including the namespace.
        // Keep tiny, very large and unusually dense inputs out of the cache.
        const LIMIT: usize = 8;
        let eligible = (1024..=64 * 1024).contains(&html.len());
        let hit = if eligible {
            let mut entries = self.parsed_fragments.borrow_mut();
            let index = entries.iter().position(|(name, text, _)| {
                name == &context && text.as_str() == html
            });
            index.map(|i| entries.remove(i))
        } else {
            None
        };
        // Do not hold a RefCell borrow across import or form invalidation.
        let (key, fragment) = if let Some((_, text, tree)) = hit {
            (Some(text), tree)
        } else {
            let tree = match &context {
                Some(name) => crate::parse_fragment_with_context(html, name.clone()),
                None => crate::parse_fragment(html),
            };
            (None, tree)
        };
        let needs_inerting = fragment.inner.borrow().element_names.iter()
            .any(|local| local.as_ref().eq_ignore_ascii_case("script"));
        if eligible && (key.is_some() || fragment.fits_fragment_cache()) {
            self.import_children_from(parent, &fragment, fragment.fragment_root());
            let mut entries = self.parsed_fragments.borrow_mut();
            if entries.len() == LIMIT { entries.remove(0); }
            entries.push((context, key.unwrap_or_else(|| html.to_owned()), fragment));
        } else {
            self.import_owned_fragment(parent, fragment);
        }
        needs_inerting
    }

    fn fits_fragment_cache(&self) -> bool {
        // The parser may reconstruct formatting elements, duplicating long
        // attribute values. Bound retained payloads independently of input.
        let inner = self.inner.borrow();
        if inner.nodes.len() > 2048 { return false; }
        let mut remaining = 192 * 1024usize;
        for node in inner.nodes.iter().flatten() {
            let size = match &node.data {
                NodeData::Text { contents } | NodeData::Comment { contents } => contents.capacity(),
                NodeData::Element { attrs, .. } => {
                    attrs.capacity() * size_of::<Attribute>()
                        + attrs.iter().map(|attr| attr.value.capacity()).sum::<usize>()
                }
                NodeData::Document => 0,
                _ => return false,
            };
            let Some(left) = remaining.checked_sub(size) else { return false };
            remaining = left;
        }
        true
    }

    /// Move payloads out of a temporary tree when no cached copy is needed.
    fn import_owned_fragment(&self, target: NodeId, source: DomTree) {
        let root = source.fragment_root();
        // Template documents own a second set of links. Keep the existing
        // remapping code for them and for parser-started script metadata.
        if source.has_parser_started_scripts() || source.inner.borrow().nodes.iter().flatten()
            .any(|node| matches!(&node.data, NodeData::Element { template_contents: Some(_), .. }))
        {
            self.import_children_from(target, &source, root);
            return;
        }

        let mut source = source.inner.into_inner();
        let mut inner = self.inner.borrow_mut();
        let Some(first) = source.nodes.get(root.index()).and_then(Option::as_ref)
            .and_then(|node| node.first_child) else { return };
        let Some(Some(parent)) = inner.nodes.get(target.index()) else { return };
        let connected = parent.connected;
        let additional = source.nodes.len().saturating_sub(source.free_list.len())
            .saturating_sub(inner.free_list.len());
        inner.nodes.reserve(additional);

        // The source and destination are distinct arenas. A source slot
        // is taken once, bounding even a broken sibling cycle. Only the
        // data moves: IDs and links belong to the destination allocator.
        let mut pending = vec![(target, first)];
        while let Some((parent, current)) = pending.pop() {
            let Some(node) = source.nodes.get_mut(current.index()).and_then(Option::take)
                else { continue };
            let id = self.new_node_inner(&mut inner, node.data);
            self.append_fresh_child(&mut inner, parent, id);
            if let Some(Some(imported)) = inner.nodes.get_mut(id.index()) {
                imported.connected = connected;
            }
            if let Some(next) = node.next_sibling { pending.push((parent, next)); }
            if let Some(child) = node.first_child { pending.push((id, child)); }
        }
    }

    pub fn import_children_from(&self, parent_id: NodeId, source: &DomTree, source_node: NodeId) {
        let source_children = source.children(source_node);
        for source_child_id in source_children {
            let _ = self.import_node_from(parent_id, source, source_child_id);
        }
    }

    /// Clone one node within this tree without attaching the clone.
    ///
    /// This operates on node data directly instead of serializing and parsing
    /// HTML. Besides avoiding context-sensitive fragment parsing (`<html>`,
    /// table children, and foreign content), it preserves the cloned root's
    /// element type and namespace. Template contents are stored in a separate
    /// document node and therefore need their own remapped clone.
    pub fn clone_node(&self, source_node_id: NodeId, deep: bool) -> Option<NodeId> {
        // DOM cloneNode is not defined for ShadowRoot nodes. A host clone keeps
        // its light subtree only; the separate registry means the shadow root
        // is naturally omitted from that traversal.
        if self.is_shadow_root(source_node_id) {
            return None;
        }
        let source_data = self.get_node(source_node_id)?.data;
        let cloned_root = self.new_node(source_data);
        if let Some(mut state) = self.form_control_state(source_node_id) {
            state.indeterminate = false;
            self.update_form_control_state(cloned_root, |control| *control = state);
        }
        let mut stack = Vec::new();
        self.prepare_cloned_children(source_node_id, cloned_root, deep, &mut stack);

        while let Some((dest_parent, source_node)) = stack.pop() {
            let source_data = match self.get_node(source_node) {
                Some(node) => node.data,
                None => continue,
            };
            let cloned_node = self.new_node(source_data);
            if let Some(mut state) = self.form_control_state(source_node) {
                state.indeterminate = false;
                self.update_form_control_state(cloned_node, |control| *control = state);
            }
            self.append_child(dest_parent, cloned_node);
            self.prepare_cloned_children(source_node, cloned_node, true, &mut stack);
        }

        Some(cloned_root)
    }

    fn prepare_cloned_children(
        &self,
        source_node: NodeId,
        cloned_node: NodeId,
        deep: bool,
        stack: &mut Vec<(NodeId, NodeId)>,
    ) {
        let source_contents = self
            .with_node(source_node, |node| match &node.data {
                NodeData::Element { template_contents, .. } => *template_contents,
                _ => None,
            })
            .flatten();

        if let Some(source_contents) = source_contents {
            let cloned_contents = self.new_node(NodeData::Document);
            self.with_node_mut(cloned_node, |node| {
                if let NodeData::Element { template_contents, .. } = &mut node.data {
                    *template_contents = Some(cloned_contents);
                }
            });
            if deep {
                for child in self.children(source_contents).into_iter().rev() {
                    stack.push((cloned_contents, child));
                }
            }
        }

        if deep {
            for child in self.children(source_node).into_iter().rev() {
                stack.push((cloned_node, child));
            }
        }
    }

    /// Copies a node together with its subtree from `source` and attaches it to `parent_id`.
    /// Returns the copy of `source_node_id` itself, so that a caller that keeps parsing into
    /// `source` can map the source to its copy.
    pub fn import_node_from(
        &self,
        parent_id: NodeId,
        source: &DomTree,
        source_node_id: NodeId,
    ) -> Option<NodeId> {
        // Iterative DFS with an explicit (dest_parent, source_node) stack so a
        // deeply nested source tree cannot overflow the thread stack and abort
        // the process. Children are pushed in reverse so they are appended in
        // document order (append_child always appends to the end, so each level
        // keeps the source ordering).
        let mut imported_root = None;
        let mut stack = vec![(parent_id, source_node_id)];
        while let Some((dest_parent, src_id)) = stack.pop() {
            let (node_data, parser_started) = {
                let source_inner = source.inner.borrow();
                match source_inner.nodes.get(src_id.index()) {
                    Some(Some(node)) => (node.data.clone(), source_inner.node_generations.as_ref()
                        .is_some_and(|metadata| metadata.parser_started_scripts.contains(&src_id))),
                    _ => continue,
                }
            };

            let new_id = self.new_node(node_data);
            if parser_started {
                self.mark_parser_script_started(new_id);
            }
            self.append_child(dest_parent, new_id);
            // The first node off the stack is source_node_id itself.
            if imported_root.is_none() {
                imported_root = Some(new_id);
            }

            // A <template>'s children hang off a separate contents document, so
            // the child walk below never reaches them. Worse, the cloned data
            // carries the *source* tree's contents NodeId, which here indexes
            // whatever unrelated node occupies that slot. Allocate a real
            // contents node and queue the source contents' children into it, so
            // the reference is remapped rather than left dangling (issue #463).
            let src_contents = {
                let inner = self.inner.borrow();
                match inner.nodes.get(new_id.index()).and_then(|n| n.as_ref()) {
                    Some(node) => match &node.data {
                        NodeData::Element { template_contents, .. } => *template_contents,
                        _ => None,
                    },
                    None => None,
                }
            };
            if let Some(src_contents) = src_contents {
                let dest_contents = self.new_node(NodeData::Document);
                {
                    let mut inner = self.borrow_inner_mut();
                    if let Some(Some(node)) = inner.nodes.get_mut(new_id.index()) {
                        if let NodeData::Element { template_contents, .. } = &mut node.data {
                            *template_contents = Some(dest_contents);
                        }
                    }
                }
                // Onto the same stack, so nested templates stay iterative.
                for child_id in source.children(src_contents).into_iter().rev() {
                    stack.push((dest_contents, child_id));
                }
            }

            for child_id in source.children(src_id).into_iter().rev() {
                stack.push((new_id, child_id));
            }
        }
        imported_root
    }

    pub fn len(&self) -> usize {
        let inner = self.inner.borrow();
        inner.nodes.len() - inner.free_list.len()
    }

    // Number of node slots (live plus freed), i.e. the same upper bound
    // descendants() uses to cap a tree walk. A well-formed subtree has at most
    // this many nodes, so it is a safe ceiling for iterative walkers that need a
    // cycle backstop.
    pub(crate) fn node_slot_count(&self) -> usize {
        self.inner.borrow().nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() <= 1
    }

    pub fn update_id_index(&self, node_id: NodeId, old_id: Option<&str>, new_id: Option<&str>) {
        let mut inner = self.borrow_inner_mut();
        if let Some(old) = old_id {
            inner.id_index.remove(old);
        }
        if let Some(new) = new_id {
            inner.id_index.insert(new.to_string(), node_id);
        }
    }
}

fn collect_text_inner(inner: &DomTreeInner, node_id: NodeId, buf: &mut String) {
    // Iterative pre-order walk on an explicit heap stack. The recursive form
    // overflowed the thread stack and aborted the process on deeply nested
    // trees; descendants() is iterative + capped for the same reason. A valid
    // subtree visits at most nodes.len() nodes, so exceeding that means the
    // graph is cyclic (prevented by the append_child / insert_before guards);
    // stop rather than spin forever.
    let max_steps = inner.nodes.len().saturating_add(16);
    let mut steps = 0usize;
    let mut stack = vec![node_id];

    while let Some(id) = stack.pop() {
        steps += 1;
        if steps > max_steps {
            eprintln!("obscura: collect_text_inner cap hit - tree has a cycle");
            break;
        }

        let node = match inner.nodes.get(id.index()) {
            Some(Some(n)) => n,
            _ => continue,
        };

        match &node.data {
            NodeData::Text { contents } => buf.push_str(contents),
            // Comment and ProcessingInstruction are intentionally NOT
            // appended when traversing descendants: per spec, textContent
            // on an Element only includes Text descendants. Direct
            // textContent on a Comment/PI is handled by the caller.
            _ => {
                // Collect children, then push them in reverse so they pop in
                // document order.
                let mut kids = Vec::new();
                let mut child = node.first_child;
                while let Some(child_id) = child {
                    kids.push(child_id);
                    if kids.len() > inner.nodes.len() {
                        eprintln!("obscura: collect_text_inner sibling cap hit - cycle");
                        break;
                    }
                    child = inner.nodes.get(child_id.index())
                        .and_then(|n| n.as_ref())
                        .and_then(|n| n.next_sibling);
                }
                for child_id in kids.into_iter().rev() {
                    stack.push(child_id);
                }
            }
        }
    }
}

impl Default for DomTree {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_fragments_preserve_context_and_import_fresh_nodes() {
        let tree = DomTree::new();
        let parent = element(&tree, "div");
        let html = format!("<tr><td>{}</td></tr>", "x".repeat(1024));
        let table = QualName::new(None, ns!(html), local_name!("table"));
        let div = QualName::new(None, ns!(html), local_name!("div"));
        assert!(!tree.import_html_fragment(parent, &html, Some(table.clone())));
        let first = tree.children(parent)[0];
        let table_html = tree.inner_html(parent);
        assert!(table_html.starts_with("<tbody>"));
        tree.with_node_mut(first, |node| node.set_attribute("id", "changed".into()));
        tree.detach(first);
        assert!(!tree.import_html_fragment(parent, &html, Some(div)));
        assert_eq!(tree.inner_html(parent), "x".repeat(1024));
        for child in tree.children(parent) { tree.detach(child); }
        assert!(!tree.import_html_fragment(parent, &html, Some(table)));
        assert_ne!(tree.children(parent)[0], first);
        assert_eq!(tree.inner_html(parent), table_html);
        assert_eq!(tree.parsed_fragments.borrow().len(), 2);

        let script = format!("<template><script>{}</script></template>", "x".repeat(1024));
        for _ in 0..2 { assert!(tree.import_html_fragment(parent, &script, None)); }
        for i in 0..16 {
            tree.import_html_fragment(parent, &format!("<p>{i}{}</p>", "z".repeat(1024)), None);
        }
        assert_eq!(tree.parsed_fragments.borrow().len(), 8);
    }

    #[test]
    fn owned_fragment_matches_import_with_attached_and_detached_targets() {
        for connected in [true, false] {
            for markup in [
                r#"before<div class='x' data-a='é'><span id='key'>value&amp;more</span></div><!--after-->"#,
                "<table>foster<tr><td>1<td>2</table><p>trailing",
                "<svg viewBox='0 0 2 2'><g><title>Ω</title></g></svg><p id='key'>x</p>",
                "<b>one<i>two</b>three</i><div id='key'></div><div id='key'></div>",
                "<script>one()</script><section><script type=module>two()</script></section>",
            ] {
                let dest = crate::parse_html("<body><div id=target></div><aside></aside>");
                let target = dest.get_element_by_id("target").unwrap();
                if !connected { dest.detach(target); }
                let spare = dest.query_selector("aside").unwrap().unwrap();
                let old_generation = dest.node_allocation_generation(spare);
                dest.remove(spare);
                let fragment = crate::parse_fragment(markup);
                let expected = DomTree::new();
                expected.import_children_from(expected.document(), &fragment, fragment.fragment_root());
                let scripts = dest.import_html_fragment(target, markup, None);
                assert_ne!(old_generation, dest.node_allocation_generation(spare));
                assert_eq!(dest.inner_html(target), expected.inner_html(expected.document()), "{markup}");
                assert_eq!(dest.text_content(target), expected.text_content(expected.document()));
                let ids = dest.descendants(target);
                assert!(ids.iter().all(|&node| dest.is_connected(node) == connected));
                assert_eq!(dest.get_element_by_id("key"), ids.iter().copied().find(|&id|
                    dest.with_node(id, |n| n.get_attribute("id") == Some("key")) == Some(true)));
                let expected_scripts: Vec<_> = ids.into_iter().filter(|&id|
                    dest.with_node(id, |n| n.as_element()
                        .is_some_and(|name| name.local.as_ref() == "script")) == Some(true)).collect();
                assert_eq!(scripts, !expected_scripts.is_empty());
            }
        }
    }

    #[test]
    fn owned_fragment_remaps_templates_and_preserves_eof_scripts() {
        for markup in [
            "<template><template><p>nested</p></template><script>hidden()</script></template>",
            "<script id=eof>incomplete()",
        ] {
            let dest = crate::parse_html("<main><div><p>unrelated</p></div></main><aside></aside>");
            let target = dest.query_selector("aside").unwrap().unwrap();
            let fragment = crate::parse_fragment(markup);
            let expected = fragment.inner_html(fragment.fragment_root());
            assert!(dest.import_html_fragment(target, markup, None));
            assert_eq!(dest.inner_html(target), expected);
            if markup.starts_with("<script") {
                let eof = dest.get_element_by_id("eof").unwrap();
                assert!(dest.parser_script_already_started(eof));
            }
        }
    }

    #[test]
    fn subtree_preflight_stays_inside_the_light_tree_and_stops_early() {
        let tree = crate::parse_html(
            "<div id=scope><i>left</i><b id=mid><u>right</u><em>end</em></b><br></div><p>outside</p>",
        );
        let root = tree.get_element_by_id("scope").unwrap();
        let mid = tree.get_element_by_id("mid").unwrap();
        let shadow = tree.attach_shadow_root(root, ShadowRootMode::Closed).unwrap();
        tree.append_child(shadow, element(&tree, "span"));
        let mut ids = Vec::new();
        assert!(tree.all_in_subtree(root, |node| {
            ids.push(node.id);
            true
        }));
        assert_eq!(ids, std::iter::once(root).chain(tree.descendants_iter(root)).collect::<Vec<_>>());
        let mut count = 0;
        assert!(!tree.all_in_subtree(root, |node| {
            count += 1;
            node.id != mid
        }));
        assert_eq!(ids[count - 1], mid);
        assert!(!tree.all_in_subtree(NodeId::new(u32::MAX), |_| true));
    }

    #[test]
    fn is_descendant_agrees_with_the_collected_subtree() {
        let tree = crate::parse_html(
            "<!doctype html><html><head><title>t</title></head><body><div id=a><p>one<b>two</b></p>\
             <template><i>inert</i></template></div><section><div id=host><span>light</span></div></section></body></html>",
        );
        let host = tree.get_element_by_id("host").unwrap();
        let root = tree.attach_shadow_root(host, ShadowRootMode::Open).unwrap();
        let inside = tree.new_node(NodeData::Text { contents: "shadow".into() });
        tree.append_child(root, inside);
        let detached = tree.new_node(NodeData::Text { contents: "detached".into() });
        let removed = tree.new_node(NodeData::Text { contents: "removed".into() });
        tree.remove(removed);
        let mut all: Vec<NodeId> = (0..tree.len() as u32 + 2).map(NodeId::new).collect();
        all.extend([root, inside, detached, removed]);
        for &ancestor in &all {
            let subtree = tree.descendants(ancestor);
            for &node in &all {
                assert_eq!(
                    tree.is_descendant(ancestor, node),
                    subtree.contains(&node),
                    "ancestor {} node {}", ancestor.index(), node.index(),
                );
            }
        }
    }

    #[test]
    fn reused_node_slots_have_distinct_allocation_identities() {
        let tree = DomTree::new();
        let retained = tree.new_node(NodeData::Text { contents: "retained".into() });
        let removed = tree.new_node(NodeData::Text { contents: "removed".into() });
        let old = tree.node_allocation_generation(removed).unwrap();
        tree.remove(removed);
        assert_eq!(tree.node_allocation_generation(removed), None);
        let reused = tree.new_node(NodeData::Text { contents: "new".into() });
        assert_eq!(reused, removed);
        assert_ne!(tree.node_allocation_generation(reused), Some(old));
        assert_eq!(tree.node_allocation_generation(retained), Some(0));
        tree.remove(reused);
        let next = tree.new_node(NodeData::Text { contents: "next".into() });
        assert_eq!(next, reused);
        assert_ne!(tree.node_allocation_generation(next), Some(old));
        assert_eq!(tree.node_allocation_generation(retained), Some(0));
    }

    #[test]
    fn cssom_stylesheet_storage_is_released_when_owner_is_detached() {
        let tree = DomTree::new();
        for _ in 0..128 {
            let parent = element(&tree, "div");
            let owner = element(&tree, "style");
            tree.append_child(tree.document(), parent);
            tree.append_child(parent, owner);
            assert!(tree.update_cssom_stylesheet(owner, 0, 0, vec![".x { width: 3px }".into()], true));
            tree.detach(parent);
        }
        assert!(tree.external_stylesheets().is_empty(), "detached inline sheets retained native storage");
    }

    #[test]
    fn cssom_inline_rules_survive_cross_origin_import_loading() {
        let tree = DomTree::new();
        let owner = element(&tree, "style");
        tree.append_child(tree.document(), owner);
        assert!(tree.append_external_stylesheet(owner, ".import { color: red }".into(), false));
        assert!(tree.update_cssom_stylesheet(owner, 0, 0, vec![".own { width: 3px }".into()], true),
            "a foreign import does not taint its inline owner's own rules");
        assert!(tree.append_external_stylesheet(owner, ".late { color: blue }".into(), false));
        let sheet = tree.external_stylesheet(owner).unwrap();
        assert_eq!(sheet.cssom_rules.unwrap()[0].as_ref(), ".own { width: 3px }");
        assert_eq!(sheet.sources.len(), 2);
        assert!(!sheet.origin_clean);
    }

    #[test]
    fn find_child_stops_at_the_first_matching_immediate_child() {
        let tree = DomTree::new();
        let parent = element(&tree, "div");
        let text = tree.new_node(NodeData::Text { contents: "before".into() });
        let first = element(&tree, "span");
        let last = element(&tree, "b");
        let nested = element(&tree, "i");
        for child in [text, first, last] { tree.append_child(parent, child); }
        tree.append_child(first, nested);
        let mut visited = 0;
        assert_eq!(tree.find_child(parent, |node| { visited += 1; node.is_element() }), Some(first));
        assert_eq!(visited, 2, "matching reads must not walk later siblings or descendants");
        assert_eq!(tree.find_child(parent, |node| node.as_element().is_some_and(|name| name.local.as_ref() == "i")), None);
        tree.detach(first);
        assert_eq!(tree.find_child(parent, Node::is_element), Some(last));
        assert_eq!(tree.find_child(NodeId::new(u32::MAX), |_| true), None);
    }

    #[test]
    fn find_child_bounds_a_corrupted_sibling_cycle() {
        let tree = DomTree::new();
        let child = element(&tree, "div");
        tree.append_child(tree.document(), child);
        tree.with_node_mut(child, |node| node.next_sibling = Some(child));
        let mut visited = 0;
        assert_eq!(tree.find_child(tree.document(), |_| { visited += 1; false }), None);
        assert_eq!(visited, tree.node_slot_count());
        tree.with_node_mut(child, |node| node.prev_sibling = Some(child));
        visited = 0;
        assert_eq!(tree.find_child_from_edge(tree.document(), true, |_| { visited += 1; false }), None);
        assert_eq!(visited, tree.node_slot_count());
    }

    #[test]
    fn streaming_descendants_match_snapshots_and_keep_shadow_roots_separate() {
        let tree = crate::parse_html("<!doctype html><main id='root'>text<!--gap--><div><i></i><b></b></div><p></p></main><aside id='host'></aside>");
        let host = tree.get_element_by_id("host").unwrap();
        let shadow = tree.attach_shadow_root(host, ShadowRootMode::Open).unwrap();
        let child = element(&tree, "span");
        tree.append_child(shadow, child);
        let mut roots = tree.descendants(tree.document());
        roots.extend([tree.document(), shadow, child]);
        for root in roots {
            assert_eq!(tree.descendants_iter(root).collect::<Vec<_>>(), tree.descendants(root));
        }
        assert!(!tree.descendants_iter(tree.document()).any(|node| node == child));
        assert_eq!(tree.descendants_iter(shadow).collect::<Vec<_>>(), vec![child]);
        tree.detach(child);
        assert_eq!(tree.descendants_iter(shadow).count(), 0);
        assert_eq!(tree.descendants_iter(child).count(), 0);
    }

    #[test]
    fn streaming_descendants_bound_broken_child_and_sibling_cycles() {
        for sibling_cycle in [false, true] {
            let tree = DomTree::new();
            let child = element(&tree, "div");
            tree.append_child(tree.document(), child);
            tree.with_node_mut(child, |node| {
                if sibling_cycle { node.next_sibling = Some(child); }
                else { node.first_child = Some(child); }
            });
            let mut walk = tree.descendants_iter(tree.document());
            assert_eq!(walk.by_ref().count(), tree.node_slot_count());
            assert_eq!(walk.next(), None);
        }
    }

    fn element(tree: &DomTree, local: &str) -> NodeId {
        tree.new_node(NodeData::Element {
            name: QualName::new(None, ns!(html), LocalName::from(local)),
            attrs: vec![],
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        })
    }

    #[test]
    fn element_batch_matches_individual_creation_with_reused_slots() {
        fn build(batch: bool) -> DomTree {
            let tree = DomTree::new();
            let old = element(&tree, "div");
            let retained = element(&tree, "i");
            tree.remove(old);
            let (row, cell) = if batch {
                let mut ids = [u32::MAX; 3];
                assert!(tree.new_element_batch(&["tr", "td"], "row é".into(),
                    Some(("data-i", "5".into())), &mut ids));
                assert_eq!(ids[2], u32::MAX);
                (NodeId::new(ids[0]), NodeId::new(ids[1]))
            } else {
                let row = element(&tree, "tr");
                let cell = element(&tree, "td");
                let text = tree.new_node(NodeData::Text { contents: "row é".into() });
                tree.append_child(cell, text);
                tree.with_node_mut(cell, |node| node.set_attribute("data-i", "5".into()));
                (row, cell)
            };
            assert_eq!(row, old);
            assert_ne!(cell, retained);
            assert_ne!(tree.node_allocation_generation(row), Some(0));
            for (id, tag) in [(row, "tr"), (cell, "td")] {
                let node = tree.get_node(id).unwrap();
                assert!(node.is_detached_root());
                assert_eq!(node.as_element().unwrap().local.as_ref(), tag);
                assert!(tree.may_contain_element_named(&LocalName::from(tag)));
                assert_eq!(node.get_attribute("data-i"), (id == cell).then_some("5"));
            }
            assert!(tree.children(row).is_empty());
            assert_eq!(tree.text_content(cell), "row é");
            assert_eq!(tree.children(cell).len(), 1);
            tree.append_child(row, cell);
            tree.append_child(tree.document(), row);
            assert!(tree.is_connected(tree.children(cell)[0]));
            tree
        }
        let checked = build(true);
        let baseline = build(false);
        assert_eq!(checked.descendants(checked.document()), baseline.descendants(baseline.document()));
        assert_eq!(checked.mutation_generation(), baseline.mutation_generation());
        assert_eq!(checked.form_cache_generation.load(Ordering::Relaxed),
            baseline.form_cache_generation.load(Ordering::Relaxed));
    }

    #[test]
    fn first_text_and_batch_validate_before_allocating() {
        let tree = DomTree::new();
        let mut ids = [0; 2];
        assert!(tree.new_element_batch(&["div", "span"], String::new(), None, &mut ids));
        let [parent, child] = ids.map(NodeId::new);
        tree.append_child(parent, child);
        assert!(tree.try_init_detached_text(child, "first".into()));
        let connected = element(&tree, "p");
        tree.append_child(tree.document(), connected);
        let before = tree.mutation_generation();
        let size = tree.len();
        assert!(!tree.new_element_batch(&[], String::new(), None, &mut ids));
        assert!(!tree.new_element_batch(&["b", "i", "u"], "x".into(), None, &mut ids));
        assert!(!tree.try_init_detached_text(child, "second".into()));
        assert!(!tree.try_init_detached_text(connected, "x".into()));
        assert!(!tree.try_init_detached_text(tree.document(), "x".into()));
        assert!(!tree.try_init_detached_text(NodeId::new(u32::MAX), "x".into()));
        assert_eq!(tree.mutation_generation(), before);
        assert_eq!(tree.len(), size);
        assert_eq!(tree.text_content(parent), "first");
        assert!(tree.children(connected).is_empty());
    }

    #[test]
    fn checked_append_matches_native_links_connectivity_and_invalidations() {
        fn build(capacity: Option<usize>, shadow: bool) -> DomTree {
            let tree = DomTree::new();
            let parent = element(&tree, "form");
            tree.append_child(tree.document(), parent);
            tree.append_child(parent, element(&tree, "div"));
            let row = element(&tree, "div");
            let cell = element(&tree, "span");
            let style = element(&tree, "style");
            let input = element(&tree, "input");
            let text = tree.new_node(NodeData::Text { contents: "hello".into() });
            tree.append_child(cell, text);
            tree.append_child(row, cell);
            tree.append_child(row, input);
            if shadow {
                let root = tree.attach_shadow_root(cell, ShadowRootMode::Closed).unwrap();
                tree.append_child(root, element(&tree, "b"));
            }
            assert!(tree.update_cssom_stylesheet(style, 0, 0, vec!["b {}".into()], true));
            if let Some(size) = capacity {
                let mut ids = vec![row; size];
                assert_eq!(tree.try_append_detached_element(cell, style, false, &mut ids,
                    |_| panic!("detached append ran connection checks")), Some(0));
                assert!(!tree.has_cssom_stylesheet(style));
                assert_eq!(tree.form_controls(parent), Some(vec![]));
                let order = [row, cell, text, style, input];
                assert_eq!(tree.try_append_detached_element(parent, row, true, &mut ids, |_| true),
                    Some(order.len()));
                let prefix = size.min(order.len());
                assert_eq!(ids[..prefix], order[..prefix]);
            } else {
                tree.append_child(cell, style);
                tree.append_child(parent, row);
            }
            assert_eq!(tree.form_controls(parent), Some(vec![input]));
            tree
        }
        let links = |tree: &DomTree| {
            tree.inner.borrow().nodes.iter().flatten().map(|n| (
                n.id, n.parent, n.first_child, n.last_child, n.prev_sibling, n.next_sibling, n.connected,
            )).collect::<Vec<_>>()
        };
        for shadow in [false, true] {
            let baseline = build(None, shadow);
            for capacity in [0, 2, 5, 8] {
                let checked = build(Some(capacity), shadow);
                assert_eq!(links(&checked), links(&baseline));
                assert_eq!(checked.mutation_generation(), baseline.mutation_generation());
                assert_eq!(checked.external_stylesheet_generation(), baseline.external_stylesheet_generation());
                assert_eq!(checked.form_cache_generation.load(Ordering::Relaxed),
                    baseline.form_cache_generation.load(Ordering::Relaxed));
            }
        }
    }

    #[test]
    fn checked_append_rejection_does_not_touch_the_tree() {
        let tree = DomTree::new();
        let parent = element(&tree, "div");
        tree.append_child(tree.document(), parent);
        let child = element(&tree, "span");
        let script = element(&tree, "script");
        tree.append_child(child, script);
        let link = element(&tree, "LINK");
        let root = tree.attach_shadow_root(child, ShadowRootMode::Open).unwrap();
        let inside = element(&tree, "i");
        tree.append_child(root, inside);
        let before = tree.mutation_generation();
        let generation = tree.form_cache_generation.load(Ordering::Relaxed);
        let mut ids = [parent; 8];
        assert_eq!(tree.try_append_detached_element(parent, child, true, &mut ids, |n| n.id != script), None);
        assert_eq!(tree.try_append_detached_element(parent, child, false, &mut ids, |_| true), None);
        for (p, c) in [(child, child), (script, child), (inside, child), (parent, root),
            (child, link), (parent, script), (tree.document(), child), (parent, NodeId::new(u32::MAX))] {
            assert_eq!(tree.try_append_detached_element(p, c, true, &mut ids, |_| true), None);
        }
        assert_eq!(tree.mutation_generation(), before);
        assert_eq!(tree.form_cache_generation.load(Ordering::Relaxed), generation);
        assert!(tree.children(parent).is_empty());
        assert_eq!(tree.children(child), vec![script]);
        assert!(!tree.is_connected(script));
    }

    #[test]
    fn form_caches_ignore_unrelated_attributes_and_track_owner_identity() {
        let tree = crate::parse_html("<form id=f><input id=inside></form><input id=outside form=f>");
        let form = tree.get_element_by_id("f").unwrap();
        let outside = tree.get_element_by_id("outside").unwrap();
        let generation = tree.form_cache_generation_handle();
        assert_eq!(tree.form_owner(outside), Some(form));
        assert_eq!(tree.form_controls(form).unwrap().len(), 2);
        let initial = generation.load(Ordering::Relaxed);
        for (name, value) in [("class", "changed"), ("style", "color:red"), ("value", "new"), ("name", "field")] {
            tree.with_node_mut(outside, |node| node.set_attribute(name, value.into()));
            assert_eq!(generation.load(Ordering::Relaxed), initial);
            assert_eq!(tree.form_owner(outside), Some(form));
            assert_eq!(tree.form_controls(form).unwrap().len(), 2);
        }
        tree.with_node_mut(form, |node| node.set_attribute("id", "changed".into()));
        assert_ne!(generation.load(Ordering::Relaxed), initial);
        assert_eq!(tree.form_owner(outside), None);
        tree.with_node_mut(form, |node| {
            if let NodeData::Element { name, .. } = &mut node.data {
                name.ns = Namespace::from("urn:foreign");
            }
        });
        assert_eq!(tree.form_controls(form), None);
    }

    #[test]
    fn form_cache_observers_do_not_keep_retired_subscribers_alive() {
        let tree = crate::parse_html("<form id=f><input></form>");
        fn require_send<T: Send>() {}
        require_send::<DomTree>();
        let generation = Arc::new(AtomicU64::new(0));
        let received = generation.clone();
        let observer: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |value| received.store(value, Ordering::Relaxed));
        tree.watch_form_cache_generation(Arc::downgrade(&observer));
        let form = tree.get_element_by_id("f").unwrap();
        tree.with_node_mut(form, |node| node.set_attribute("id", "changed".into()));
        assert_eq!(generation.load(Ordering::Relaxed), tree.form_cache_generation_handle().load(Ordering::Relaxed));
        drop(observer);
        let last = generation.load(Ordering::Relaxed);
        tree.with_node_mut(form, |node| node.set_attribute("id", "again".into()));
        assert_eq!(generation.load(Ordering::Relaxed), last);
        assert!(tree.form_cache_observers.borrow().is_empty());
    }

    #[test]
    fn form_owner_parser_form_moves_do_not_restore_association() {
        let tree = crate::parse_html("<table><form id=f><tr><td><input id=a></td></tr></form></table>");
        let form = tree.get_element_by_id("f").unwrap();
        let input = tree.get_element_by_id("a").unwrap();
        assert_eq!(tree.form_owner(input), Some(form));
        assert_eq!(tree.form_controls(form), Some(vec![input]));
        tree.append_child(tree.document(), form);
        assert_eq!(tree.form_owner(input), None);
        assert_eq!(tree.form_controls(form), Some(vec![]));
        tree.detach(form);
        tree.append_child(tree.document(), form);
        assert_eq!(tree.form_owner(input), None);
    }

    #[test]
    fn form_controls_reject_foreign_forms_and_bound_cycles() {
        let tree = DomTree::new();
        let form = element(&tree, "form");
        let input = element(&tree, "input");
        tree.append_child(form, input);
        assert_eq!(tree.form_controls(form), Some(vec![input]));
        assert_eq!(tree.form_owner(input), Some(form));
        tree.with_node_mut(input, |node| node.next_sibling = Some(input));
        assert_eq!(tree.form_controls(form), None);
        tree.with_node_mut(form, |node| {
            if let NodeData::Element { name, .. } = &mut node.data { name.ns = Namespace::from("urn:foreign"); }
        });
        assert_eq!(tree.form_controls(form), None);
        assert_eq!(tree.form_controls(NodeId::new(u32::MAX)), None);
        assert_eq!(tree.form_owner(NodeId::new(u32::MAX)), None);
    }

    fn element_with_id(tree: &DomTree, local: &str, id: &str) -> NodeId {
        tree.new_node(NodeData::Element {
            name: QualName::new(None, ns!(html), LocalName::from(local)),
            attrs: vec![Attribute {
                name: QualName::new(None, Namespace::default(), LocalName::from("id")),
                value: id.into(),
            }],
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        })
    }

    #[test]
    fn table_rows_order_sections_and_exclude_nested_or_foreign_rows() {
        let tree = DomTree::new();
        let table = element(&tree, "table");
        let mut expected = Vec::new();
        for tag in ["tfoot", "tbody", "thead"] {
            let section = element(&tree, tag);
            tree.append_child(table, section);
            let row = element(&tree, "tr");
            tree.append_child(section, row);
            expected.push(row);
        }
        let direct = element(&tree, "tr");
        tree.append_child(table, direct);
        let nested = element(&tree, "table");
        tree.append_child(expected[1], nested);
        let nested_row = element(&tree, "tr");
        tree.append_child(nested, nested_row);
        let foreign = tree.new_node(NodeData::Element {
            name: QualName::new(None, Namespace::from("urn:foreign"), LocalName::from("tr")),
            attrs: vec![], template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        tree.append_child(table, foreign);
        assert_eq!(tree.table_rows(table), Some(vec![expected[2], expected[1], direct, expected[0]]));
        assert_eq!(tree.table_rows(nested), Some(vec![nested_row]));
        tree.append_child(table, expected[2]);
        assert_eq!(tree.table_rows(table), Some(vec![expected[1], direct, expected[2], expected[0]]));
        assert_eq!(tree.table_rows(foreign), None);
        assert_eq!(tree.table_rows(NodeId::new(u32::MAX)), None);
    }

    #[test]
    fn table_child_collections_and_indices_follow_native_ownership() {
        let tree = DomTree::new();
        let table = element(&tree, "table");
        let mut sections = Vec::new();
        let mut rows = Vec::new();
        for tag in ["tfoot", "tbody", "thead"] {
            let section = element(&tree, tag);
            let row = element(&tree, "tr");
            tree.append_child(table, section);
            tree.append_child(section, row);
            sections.push(section);
            rows.push(row);
        }
        let first = element(&tree, "th");
        let second = element(&tree, "td");
        tree.append_child(rows[1], first);
        tree.append_child(rows[1], second);
        let foreign = tree.new_node(NodeData::Element {
            name: QualName::new(None, Namespace::from("urn:foreign"), LocalName::from("td")),
            attrs: vec![], template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        tree.append_child(rows[1], foreign);
        assert_eq!(tree.table_sections(table, "tbody"), Some(vec![sections[1]]));
        assert_eq!(tree.table_section_rows(sections[1]), Some(vec![rows[1]]));
        assert_eq!(tree.table_row_cells(rows[1]), Some(vec![first, second]));
        assert_eq!(tree.table_interface(first), Some("HTMLTableCellElement"));
        assert_eq!(tree.table_interface(foreign), None);
        assert_eq!(tree.table_row_index(rows[0], false), Some(2));
        assert_eq!(tree.table_row_index(rows[1], false), Some(1));
        assert_eq!(tree.table_row_index(rows[1], true), Some(0));
        assert_eq!(tree.table_cell_index(second), Some(1));
        assert_eq!(tree.table_cell_index(foreign), None);
        assert_eq!(tree.table_row_cells(table), None);
        assert_eq!(tree.table_section_rows(NodeId::new(u32::MAX)), None);
        tree.append_child(sections[2], rows[1]);
        assert_eq!(tree.table_row_index(rows[1], false), Some(1));
        assert_eq!(tree.table_row_index(rows[1], true), Some(1));
        tree.remove_child(rows[1]);
        assert_eq!(tree.table_row_index(rows[1], false), Some(-1));
        assert_eq!(tree.table_row_index(rows[1], true), Some(-1));
        assert_eq!(tree.table_cell_index(second), Some(1));
    }

    #[test]
    fn select_options_follow_native_ownership_boundaries() {
        let tree = DomTree::new();
        let select = element(&tree, "select");
        let first = element(&tree, "option");
        tree.append_child(select, first);
        let mut included = vec![first];
        for tag in ["div", "optgroup", "select", "datalist", "option"] {
            let parent = element(&tree, tag);
            let option = element(&tree, "option");
            tree.append_child(select, parent);
            tree.append_child(parent, option);
            match tag {
                "div" | "optgroup" => included.push(option),
                "option" => included.push(parent),
                _ => {},
            }
            let expected = if tag == "div" { 1 } else if tag == "optgroup" { 2 } else { 0 };
            assert_eq!(tree.option_index(option), Some(expected));
            if tag == "select" { assert_eq!(tree.select_options(parent), Some(vec![option])); }
        }
        let foreign = tree.new_node(NodeData::Element {
            name: QualName::new(None, Namespace::from("urn:foreign"), LocalName::from("select")),
            attrs: vec![], template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        let foreign_child = element(&tree, "option");
        tree.append_child(select, foreign);
        tree.append_child(foreign, foreign_child);
        included.push(foreign_child);
        assert_eq!(tree.select_options(select), Some(included.clone()));
        assert_eq!(tree.option_index(foreign_child), Some(4));
        tree.detach(first);
        included.remove(0);
        assert_eq!(tree.select_options(select), Some(included));
        assert_eq!(tree.option_index(first), Some(0));
        assert_eq!(tree.option_index(foreign_child), Some(3));
        assert_eq!(tree.select_options(foreign), None);
        assert_eq!(tree.option_index(select), None);
        assert_eq!(tree.select_options(NodeId::new(u32::MAX)), None);
        assert_eq!(tree.option_index(NodeId::new(u32::MAX)), None);
    }

    #[test]
    fn select_options_and_indexes_bound_broken_cycles() {
        let tree = DomTree::new();
        let select = element(&tree, "select");
        let container = element(&tree, "div");
        let option = element(&tree, "option");
        tree.append_child(select, container);
        tree.append_child(container, option);
        tree.with_node_mut(container, |node| node.first_child = Some(container));
        assert_eq!(tree.select_options(select), None);
        tree.with_node_mut(container, |node| node.parent = Some(container));
        assert_eq!(tree.option_index(option), None);
    }

    #[test]
    fn test_new_tree_has_document() {
        let tree = DomTree::new();
        assert_eq!(tree.len(), 1);
        let node = tree.get_node(tree.document()).unwrap();
        assert!(node.is_document());
    }

    #[test]
    fn live_node_count_does_not_scan_the_arena() {
        let tree = DomTree::new();
        let nodes: Vec<_> = (0..100_000)
            .map(|_| tree.new_node(NodeData::Text { contents: String::new() }))
            .collect();
        assert_eq!(tree.len(), 100_001, "detached nodes are still live");
        for &node in nodes.iter().step_by(2) {
            tree.remove(node);
            tree.remove(node);
        }
        assert_eq!(tree.len(), 50_001, "a repeated removal cannot free another slot");
        for _ in 0..100 {
            tree.new_node(NodeData::Text { contents: String::new() });
        }
        let started = std::time::Instant::now();
        for _ in 0..10_000 {
            assert_eq!(std::hint::black_box(&tree).len(), 50_101);
        }
        assert!(started.elapsed() < std::time::Duration::from_millis(500),
            "repeated live-node counts scanned the arena: {:?}", started.elapsed());
    }

    #[test]
    fn remove_out_of_range_id_is_a_noop() {
        let tree = DomTree::new();
        // Direct indexing into `nodes` panicked out-of-bounds for an id past the
        // end of the slot vector; it must be a no-op instead.
        tree.remove(NodeId::new(9999));
        assert_eq!(tree.len(), 1);
    }

    #[test]
    fn remove_twice_does_not_alias_slots() {
        let tree = DomTree::new();
        let doc = tree.document();
        let a = tree.new_node(NodeData::Text { contents: "a".into() });
        tree.append_child(doc, a);
        tree.remove(a);
        // Removing the already-freed node again must not push its slot onto the
        // free list a second time, or two later allocations alias one slot.
        tree.remove(a);
        let x = tree.new_node(NodeData::Text { contents: "x".into() });
        let y = tree.new_node(NodeData::Text { contents: "y".into() });
        assert_ne!(x, y, "double-free aliased two live nodes onto the same slot");
    }

    #[test]
    fn native_shadow_root_keeps_light_and_shadow_tree_scopes_separate() {
        let tree = DomTree::new();
        let document = tree.document();
        let host = element(&tree, "x-card");
        let light = element(&tree, "span");
        tree.append_child(document, host);
        tree.append_child(host, light);

        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Closed)
            .expect("element can host one shadow root");
        let shadow = element(&tree, "button");
        tree.append_child(root, shadow);

        assert_eq!(
            tree.shadow_root_info(root),
            Some(ShadowRoot {
                id: root,
                host,
                mode: ShadowRootMode::Closed,
                slot_assignment: SlotAssignmentMode::Named,
            })
        );
        assert!(tree.is_shadow_root(root));
        assert_eq!(tree.shadow_root(host), Some(root));
        assert_eq!(tree.get_node(root).unwrap().parent, None);
        assert_eq!(tree.children(host), vec![light]);
        assert_eq!(tree.shadow_children(host), Some(vec![shadow]));
        assert_eq!(tree.shadow_descendants(host), Some(vec![shadow]));

        let document_nodes = tree.descendants(document);
        assert!(!document_nodes.contains(&root));
        assert!(!document_nodes.contains(&shadow));
        assert_eq!(tree.tree_scope_root(light), Some(document));
        assert_eq!(tree.tree_scope_root(root), Some(root));
        assert_eq!(tree.tree_scope_root(shadow), Some(root));
        assert_eq!(tree.containing_shadow_root(light), None);
        assert_eq!(tree.containing_shadow_root(shadow), Some(root));
        assert_eq!(tree.shadow_including_root(shadow), Some(document));
        assert_eq!(
            tree.attach_shadow_root(host, ShadowRootMode::Open),
            Err(AttachShadowError::HostAlreadyHasShadowRoot)
        );
    }

    #[test]
    fn slot_assignment_uses_exact_names_first_slot_and_fallback_children() {
        let tree = DomTree::new();
        let host = element(&tree, "x-card");
        tree.append_child(tree.document(), host);
        let named = element(&tree, "span");
        tree.with_node_mut(named, |node| node.set_attribute("slot", "title".into()));
        let default_text = tree.new_node(NodeData::Text {
            contents: "default".into(),
        });
        tree.append_child(host, named);
        tree.append_child(host, default_text);

        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let first_named = element(&tree, "slot");
        tree.with_node_mut(first_named, |node| node.set_attribute("name", "title".into()));
        let duplicate_named = element(&tree, "slot");
        tree.with_node_mut(duplicate_named, |node| node.set_attribute("name", "title".into()));
        let fallback = element(&tree, "b");
        tree.append_child(duplicate_named, fallback);
        let default_slot = element(&tree, "slot");
        tree.append_child(root, first_named);
        tree.append_child(root, duplicate_named);
        tree.append_child(root, default_slot);

        assert_eq!(tree.assigned_slot(named), Some(first_named));
        assert_eq!(tree.assigned_slot(default_text), Some(default_slot));
        assert_eq!(tree.slot_rendered_children(first_named), Some(vec![named]));
        assert_eq!(
            tree.slot_rendered_children(duplicate_named),
            Some(vec![fallback])
        );
        assert_eq!(
            tree.slot_rendered_children(default_slot),
            Some(vec![default_text])
        );
    }

    #[test]
    fn identical_slot_names_stay_scoped_to_each_shadow_root() {
        let tree = crate::parse_html(
            "<x-a id=a><template shadowrootmode=open><i></i><slot></slot></template>one</x-a>\
             <x-b id=b><template shadowrootmode=open><i></i><slot></slot></template>two</x-b>"
        );
        let parts = |id| {
            let host = tree.get_element_by_id(id).unwrap();
            let slot = tree.children(tree.shadow_root(host).unwrap())[1];
            (tree.children(host)[0], slot)
        };
        let (one, first) = parts("a");
        let (two, second) = parts("b");
        for (light, slot) in [(one, first), (two, second), (one, first)] {
            assert_eq!(tree.assigned_slot(light), Some(slot));
            assert_eq!(tree.assigned_nodes(slot), Some(vec![light]));
        }
    }

    #[test]
    fn slot_assignment_tracks_renames_reordering_and_non_slottable_nodes() {
        let tree = DomTree::new();
        let host = element(&tree, "x-card");
        tree.append_child(tree.document(), host);
        let light = element(&tree, "span");
        let text = tree.new_node(NodeData::Text { contents: "text ".repeat(32_768) });
        let comment = tree.new_node(NodeData::Comment { contents: "comment".into() });
        for child in [light, text, comment] {
            tree.append_child(host, child);
            assert_eq!(tree.assigned_slot(child), None);
        }
        let root = tree.attach_shadow_root(host, ShadowRootMode::Open).unwrap();
        let first = element(&tree, "slot");
        let second = element(&tree, "slot");
        let foreign = tree.new_node(NodeData::Element {
            name: QualName::new(None, ns!(svg), LocalName::from("slot")),
            attrs: vec![], template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        for child in [foreign, first, second] { tree.append_child(root, child); }
        assert!(!tree.is_html_slot_element(foreign));
        assert_eq!(tree.assigned_nodes(foreign), None);
        assert_eq!(tree.assigned_nodes(first), Some(vec![light, text]));
        assert_eq!(tree.assigned_slot(comment), None);
        assert_eq!(tree.assigned_slot(text), Some(first));

        tree.with_node_mut(first, |node| node.set_attribute("name", "Title".into()));
        tree.with_node_mut(light, |node| node.set_attribute("slot", "title".into()));
        assert_eq!(tree.assigned_slot(light), None);
        assert_eq!(tree.assigned_slot(text), Some(second));
        tree.with_node_mut(first, |node| node.set_attribute("name", "title".into()));
        assert_eq!(tree.assigned_nodes(first), Some(vec![light]));
        tree.with_node_mut(second, |node| node.set_attribute("name", "title".into()));
        tree.insert_before(first, second);
        assert_eq!(tree.assigned_slot(light), Some(second));
        assert_eq!(tree.assigned_nodes(first), Some(vec![]));
        assert_eq!(tree.assigned_slot(text), None);
        tree.remove(second);
        assert_eq!(tree.assigned_slot(light), Some(first));
        tree.append_child(tree.document(), light);
        assert_eq!(tree.assigned_slot(light), None);
        assert_eq!(tree.assigned_nodes(first), Some(vec![]));
    }

    #[test]
    fn manual_slot_assignment_assign_reassign_and_clear() {
        let tree = DomTree::new();
        let host = element(&tree, "x-manual");
        tree.append_child(tree.document(), host);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        assert!(tree.set_shadow_root_slot_assignment(root, SlotAssignmentMode::Manual));
        let slot_a = element(&tree, "slot");
        let slot_b = element(&tree, "slot");
        tree.append_child(root, slot_a);
        tree.append_child(root, slot_b);
        let child1 = element(&tree, "span");
        let child2 = element(&tree, "em");
        let outside = element(&tree, "div");
        tree.append_child(host, child1);
        tree.append_child(host, child2);
        tree.append_child(tree.document(), outside);

        // Before assign(), manual slots have no assigned nodes.
        assert_eq!(tree.assigned_slot(child1), None);
        assert_eq!(tree.assigned_nodes(slot_a), Some(vec![]));

        // Deduplicates and ignores non-direct-child outside host in assigned_nodes.
        assert!(tree.assign_slot_nodes(slot_a, &[child1, child2, child1, outside]));
        assert_eq!(tree.assigned_slot(child1), Some(slot_a));
        assert_eq!(tree.assigned_slot(child2), Some(slot_a));
        assert_eq!(tree.assigned_slot(outside), None);
        assert_eq!(tree.assigned_nodes(slot_a), Some(vec![child1, child2]));

        // Reassigning child2 to slot_b removes it from slot_a.
        assert!(tree.assign_slot_nodes(slot_b, &[child2]));
        assert_eq!(tree.assigned_slot(child1), Some(slot_a));
        assert_eq!(tree.assigned_slot(child2), Some(slot_b));
        assert_eq!(tree.assigned_nodes(slot_a), Some(vec![child1]));
        assert_eq!(tree.assigned_nodes(slot_b), Some(vec![child2]));

        // Clearing slot_a unassigns child1.
        assert!(tree.assign_slot_nodes(slot_a, &[]));
        assert_eq!(tree.assigned_slot(child1), None);
        assert_eq!(tree.assigned_nodes(slot_a), Some(vec![]));
    }

    #[test]
    fn document_id_lookup_never_exposes_a_shadow_descendant() {
        let tree = DomTree::new();
        let document = tree.document();
        let host = element(&tree, "x-card");
        tree.append_child(document, host);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();

        // The shadow element is created first, so it owns the best-effort
        // global id-index entry. Public document lookup still has to recover
        // the light-tree match rather than leak across the tree scope.
        let shadow_match = element_with_id(&tree, "span", "shared");
        tree.append_child(root, shadow_match);
        let light_match = element_with_id(&tree, "span", "shared");
        tree.append_child(host, light_match);

        assert_eq!(tree.get_element_by_id("shared"), Some(light_match));
        assert_eq!(
            tree.query_selector_from(document, "#shared").unwrap(),
            Some(light_match)
        );
        assert_eq!(
            tree.query_selector_from(root, "#shared").unwrap(),
            Some(shadow_match)
        );
    }

    #[test]
    fn shadow_host_edges_participate_in_cycle_rejection() {
        let tree = DomTree::new();
        let document = tree.document();
        let host = element(&tree, "x-card");
        tree.append_child(document, host);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let shadow_child = element(&tree, "span");
        tree.append_child(root, shadow_child);

        // Root nodes cannot become ordinary children.
        tree.append_child(host, root);
        assert_eq!(tree.get_node(root).unwrap().parent, None);
        assert!(tree.children(host).is_empty());

        // A host is a host-including ancestor of every node in its shadow
        // tree, even when it has no light children.
        tree.append_child(root, host);
        tree.insert_before(shadow_child, host);
        assert_eq!(tree.get_node(host).unwrap().parent, Some(document));
        assert_eq!(tree.children(root), vec![shadow_child]);
    }

    #[test]
    fn host_including_ancestor_query_follows_parents_and_hosts() {
        let tree = DomTree::new();
        let document = tree.document();
        let outer = element(&tree, "div");
        let host = element(&tree, "x-card");
        let leaf = element(&tree, "i");
        tree.append_child(document, outer);
        tree.append_child(outer, host);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let shadow_child = element(&tree, "span");
        tree.append_child(root, shadow_child);

        assert!(tree.is_host_including_inclusive_ancestor(shadow_child, shadow_child));
        assert!(tree.is_host_including_inclusive_ancestor(outer, host));
        assert!(tree.is_host_including_inclusive_ancestor(host, shadow_child));
        assert!(tree.is_host_including_inclusive_ancestor(outer, shadow_child));
        assert!(tree.is_host_including_inclusive_ancestor(document, shadow_child));
        assert!(!tree.is_host_including_inclusive_ancestor(shadow_child, outer));
        assert!(!tree.is_host_including_inclusive_ancestor(leaf, outer));
        assert!(!tree.is_host_including_inclusive_ancestor(host, outer));
    }

    #[test]
    fn inclusive_ancestor_query_stops_at_shadow_roots() {
        let tree = DomTree::new();
        let document = tree.document();
        let outer = element(&tree, "div");
        let host = element(&tree, "x-card");
        tree.append_child(document, outer);
        tree.append_child(outer, host);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let shadow_child = element(&tree, "span");
        tree.append_child(root, shadow_child);

        assert!(tree.is_inclusive_ancestor(outer, outer));
        assert!(tree.is_inclusive_ancestor(document, host));
        assert!(tree.is_inclusive_ancestor(root, shadow_child));
        assert!(!tree.is_inclusive_ancestor(host, shadow_child));
        assert!(!tree.is_inclusive_ancestor(host, outer));
    }

    #[test]
    fn connectivity_detach_respects_siblings_and_small_tree_boundary() {
        for size in [2, 5, 15, 16, 17, 32] {
            let tree = DomTree::new();
            let root = element(&tree, "ul");
            let outside = element(&tree, "section");
            let mut nodes = vec![root];
            for i in 1..size {
                let id = element(&tree, "li");
                tree.append_child(nodes[(i - 1) / 2], id);
                nodes.push(id);
            }
            tree.append_child(tree.document(), root);
            tree.append_child(tree.document(), outside);
            assert!(nodes.iter().all(|&id| tree.is_connected(id)));
            tree.detach(root);
            assert!(tree.is_connected(outside));
            assert!(nodes.iter().all(|&id| !tree.is_connected(id)));
            tree.append_child(outside, root);
            assert!(nodes.iter().all(|&id| tree.is_connected(id)));
        }
    }

    #[test]
    fn connectivity_propagates_across_light_and_shadow_subtrees() {
        let tree = DomTree::new();
        let host = element(&tree, "x-card");
        let light = element(&tree, "span");
        tree.append_child(host, light);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let shadow = element(&tree, "button");
        tree.append_child(root, shadow);
        for node in [host, light, root, shadow] {
            assert!(!tree.is_connected(node));
        }

        tree.append_child(tree.document(), host);
        for node in [host, light, root, shadow] {
            assert!(tree.is_connected(node));
        }

        tree.detach(host);
        for node in [host, light, root, shadow] {
            assert!(!tree.is_connected(node));
        }
    }

    #[test]
    fn connectivity_survives_connected_moves_and_root_detach_attempts() {
        let tree = DomTree::new();
        let document = tree.document();
        let left = element(&tree, "section");
        let right = element(&tree, "section");
        let host = element(&tree, "x-card");
        let light = element(&tree, "span");
        tree.append_child(document, left);
        tree.append_child(document, right);
        tree.append_child(host, light);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let shadow = element(&tree, "button");
        tree.append_child(root, shadow);
        tree.append_child(left, host);

        tree.append_child(right, host);
        assert!(tree.children(left).is_empty());
        assert_eq!(tree.children(right), vec![host]);
        for node in [document, left, right, host, light, root, shadow] {
            assert!(tree.is_connected(node));
        }

        // Neither root participates in the ordinary child list, so a generic
        // detach must not corrupt the cached connectivity invariant.
        tree.detach(document);
        tree.detach(root);
        for node in [document, left, right, host, light, root, shadow] {
            assert!(tree.is_connected(node));
        }
    }

    #[test]
    fn freeing_a_host_reclaims_shadow_nodes_and_registry_entries() {
        let tree = DomTree::new();
        let host = element(&tree, "x-card");
        tree.append_child(tree.document(), host);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let shadow_host = element(&tree, "nested-card");
        tree.append_child(root, shadow_host);
        let nested_root = tree
            .attach_shadow_root(shadow_host, ShadowRootMode::Closed)
            .unwrap();
        let nested_child = element(&tree, "span");
        tree.append_child(nested_root, nested_child);

        assert_eq!(tree.len(), 6);
        tree.remove(host);
        assert_eq!(tree.len(), 1);
        for removed in [host, root, shadow_host, nested_root, nested_child] {
            assert!(tree.get_node(removed).is_none());
            assert!(!tree.is_shadow_root(removed));
        }

        // Reusing freed slots must not resurrect either registry direction.
        let replacement = element(&tree, "div");
        assert_eq!(tree.shadow_root(replacement), None);
        assert_eq!(tree.shadow_root_info(replacement), None);
    }

    #[test]
    fn cloning_a_host_omits_its_shadow_tree_and_a_root_is_not_clonable() {
        let tree = DomTree::new();
        let host = element(&tree, "x-card");
        let light = element(&tree, "span");
        tree.append_child(host, light);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        tree.append_child(root, element(&tree, "button"));

        assert_eq!(tree.clone_node(root, true), None);
        let clone = tree.clone_node(host, true).expect("host itself is clonable");
        assert_eq!(tree.shadow_root(clone), None);
        assert_eq!(tree.children(clone).len(), 1);
    }

    #[test]
    fn test_append_child() {
        let tree = DomTree::new();
        let child = tree.new_node(NodeData::Text {
            contents: "hello".into(),
        });
        let doc = tree.document();
        assert!(!tree.is_connected(child));
        tree.append_child(doc, child);

        assert_eq!(tree.len(), 2);
        let doc_node = tree.get_node(doc).unwrap();
        assert_eq!(doc_node.first_child, Some(child));
        assert_eq!(doc_node.last_child, Some(child));

        let child_node = tree.get_node(child).unwrap();
        assert_eq!(child_node.parent, Some(doc));
        assert!(tree.is_connected(child));
    }

    #[test]
    fn test_multiple_children() {
        let tree = DomTree::new();
        let doc = tree.document();
        let c1 = tree.new_node(NodeData::Text { contents: "a".into() });
        let c2 = tree.new_node(NodeData::Text { contents: "b".into() });
        let c3 = tree.new_node(NodeData::Text { contents: "c".into() });
        tree.append_child(doc, c1);
        tree.append_child(doc, c2);
        tree.append_child(doc, c3);

        assert_eq!(tree.children(doc), vec![c1, c2, c3]);
    }

    #[test]
    fn test_detach() {
        let tree = DomTree::new();
        let doc = tree.document();
        let c1 = tree.new_node(NodeData::Text { contents: "a".into() });
        let c2 = tree.new_node(NodeData::Text { contents: "b".into() });
        tree.append_child(doc, c1);
        tree.append_child(doc, c2);

        tree.detach(c1);
        assert_eq!(tree.children(doc), vec![c2]);
        assert!(!tree.is_connected(c1));
        assert!(tree.is_connected(c2));
    }

    #[test]
    fn test_insert_before() {
        let tree = DomTree::new();
        let doc = tree.document();
        let c1 = tree.new_node(NodeData::Text { contents: "a".into() });
        let c2 = tree.new_node(NodeData::Text { contents: "b".into() });
        let c3 = tree.new_node(NodeData::Text { contents: "c".into() });
        tree.append_child(doc, c1);
        tree.append_child(doc, c3);
        tree.insert_before(c3, c2);

        assert_eq!(tree.children(doc), vec![c1, c2, c3]);
    }

    #[test]
    fn test_text_content() {
        let tree = DomTree::new();
        let doc = tree.document();
        let div = tree.new_node(NodeData::Element {
            name: QualName::new(None, ns!(html), local_name!("div")),
            attrs: vec![],
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        tree.append_child(doc, div);

        let t1 = tree.new_node(NodeData::Text { contents: "Hello ".into() });
        let t2 = tree.new_node(NodeData::Text { contents: "World".into() });
        tree.append_child(div, t1);
        tree.with_text_content(div, |text| {
            assert!(matches!(text, std::borrow::Cow::Borrowed("Hello ")));
        });
        tree.append_child(div, t2);
        assert_eq!(tree.text_content(div), "Hello World");
    }

    #[test]
    fn test_get_element_by_id() {
        let tree = DomTree::new();
        let doc = tree.document();
        let div = tree.new_node(NodeData::Element {
            name: QualName::new(None, ns!(html), local_name!("div")),
            attrs: vec![Attribute {
                name: QualName::new(None, Namespace::default(), LocalName::from("id")),
                value: "main".into(),
            }],
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        tree.append_child(doc, div);

        assert_eq!(tree.get_element_by_id("main"), Some(div));
        assert_eq!(tree.get_element_by_id("nonexistent"), None);
    }

    #[test]
    fn test_reparent_cycle_is_rejected() {
        // document -> html -> body -> div. Moving an ancestor under one of its
        // own descendants would make the parent/child graph cyclic and hang
        // every later descendants() walk. Both append_child and insert_before
        // must reject it as a no-op (DOM HierarchyRequestError).
        let tree = DomTree::new();
        let doc = tree.document();
        let mk = |n: &str| {
            tree.new_node(NodeData::Element {
                name: QualName::new(None, ns!(html), LocalName::from(n)),
                attrs: vec![],
                template_contents: None,
                mathml_annotation_xml_integration_point: false,
            })
        };
        let html = mk("html");
        let body = mk("body");
        let div = mk("div");
        tree.append_child(doc, html);
        tree.append_child(html, body);
        tree.append_child(body, div);

        let before = tree.descendants(doc).len();
        assert_eq!(before, 3);

        // append_child: html is an ancestor of div -> must be a no-op, no cycle.
        tree.append_child(div, html);
        assert_eq!(tree.descendants(doc).len(), before, "cyclic append must be a no-op");
        assert_eq!(tree.descendants(div).len(), 0, "div must stay a leaf");

        // insert_before: html is an ancestor of body (div's parent) -> no-op.
        tree.insert_before(div, html);
        assert_eq!(tree.descendants(doc).len(), before, "cyclic insert_before must be a no-op");

        // self-append / self-insert remain no-ops (existing guards).
        tree.append_child(div, div);
        tree.insert_before(div, div);
        assert_eq!(tree.descendants(doc).len(), before);
    }

    #[test]
    fn test_insert_before_previous_sibling_no_cycle() {
        // Inserting a node before its own immediate previous sibling is a no-op
        // reorder that frameworks do constantly. It used to splice
        // next_sibling = self via a prev_id captured before detach, hanging every
        // later sibling walk (this hung ebay.com). The result must stay a
        // well-formed [a, b] with no cycle.
        let tree = DomTree::new();
        let doc = tree.document();
        let mk = |n: &str| {
            tree.new_node(NodeData::Element {
                name: QualName::new(None, ns!(html), LocalName::from(n)),
                attrs: vec![],
                template_contents: None,
                mathml_annotation_xml_integration_point: false,
            })
        };
        let parent = mk("div");
        let a = mk("a");
        let b = mk("b");
        tree.append_child(doc, parent);
        tree.append_child(parent, a);
        tree.append_child(parent, b); // parent -> [a, b]

        // a is already b's previous sibling; this reorder must not create a cycle.
        tree.insert_before(b, a);

        let kids = tree.descendants(parent);
        assert_eq!(kids, vec![a, b], "order preserved, no cycle");
    }

    #[test]
    fn test_append_text_merges() {
        let tree = DomTree::new();
        let doc = tree.document();
        tree.append_text(doc, "Hello ");
        tree.append_text(doc, "World");

        assert_eq!(tree.children(doc).len(), 1);
        assert_eq!(tree.text_content(doc), "Hello World");
    }

    #[test]
    fn test_remove_subtree() {
        let tree = DomTree::new();
        let doc = tree.document();
        let div = tree.new_node(NodeData::Element {
            name: QualName::new(None, ns!(html), local_name!("div")),
            attrs: vec![],
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        tree.append_child(doc, div);
        let text = tree.new_node(NodeData::Text { contents: "hi".into() });
        tree.append_child(div, text);

        assert_eq!(tree.len(), 3);
        tree.remove(div);
        assert_eq!(tree.len(), 1);
    }

    #[test]
    fn test_next_in_subtree_follows_document_order_and_stays_within_root() {
        let tree = DomTree::new();
        let root = tree.new_node(NodeData::Text { contents: "root".into() });
        let first = tree.new_node(NodeData::Text { contents: "first".into() });
        let nested = tree.new_node(NodeData::Text { contents: "nested".into() });
        let second = tree.new_node(NodeData::Text { contents: "second".into() });
        tree.append_child(tree.document(), root);
        tree.append_child(root, first);
        tree.append_child(first, nested);
        tree.append_child(root, second);

        assert_eq!(tree.next_in_subtree(root, root), Some(first));
        assert_eq!(tree.next_in_subtree(root, first), Some(nested));
        assert_eq!(tree.next_in_subtree(root, nested), Some(second));
        assert_eq!(tree.next_in_subtree(root, second), None);
    }

    #[test]
    fn test_next_after_subtree_skips_descendants() {
        // Same shape as above: root > [first > nested, second]. Stepping past
        // `first` must land on `second`, not descend into `nested` — that is
        // what NodeFilter.FILTER_REJECT needs.
        let tree = DomTree::new();
        let root = tree.new_node(NodeData::Text { contents: "root".into() });
        let first = tree.new_node(NodeData::Text { contents: "first".into() });
        let nested = tree.new_node(NodeData::Text { contents: "nested".into() });
        let second = tree.new_node(NodeData::Text { contents: "second".into() });
        tree.append_child(tree.document(), root);
        tree.append_child(root, first);
        tree.append_child(first, nested);
        tree.append_child(root, second);

        assert_eq!(tree.next_after_subtree(root, first), Some(second));
        // A leaf behaves identically to next_in_subtree: there is no subtree.
        assert_eq!(tree.next_after_subtree(root, nested), Some(second));
        assert_eq!(tree.next_after_subtree(root, second), None);
        // Rejecting the root itself exhausts the walk rather than escaping it.
        assert_eq!(tree.next_after_subtree(root, root), None);
    }

    #[test]
    fn test_prev_in_subtree_reverses_document_order() {
        // root > [first > nested, second]; document order is root, first,
        // nested, second, so the reverse walk must retrace it exactly.
        let tree = DomTree::new();
        let root = tree.new_node(NodeData::Text { contents: "root".into() });
        let first = tree.new_node(NodeData::Text { contents: "first".into() });
        let nested = tree.new_node(NodeData::Text { contents: "nested".into() });
        let second = tree.new_node(NodeData::Text { contents: "second".into() });
        tree.append_child(tree.document(), root);
        tree.append_child(root, first);
        tree.append_child(first, nested);
        tree.append_child(root, second);

        // Previous sibling's deepest last descendant, not the sibling itself.
        assert_eq!(tree.prev_in_subtree(root, second), Some(nested));
        assert_eq!(tree.prev_in_subtree(root, nested), Some(first));
        // No previous sibling: the parent precedes it, and root is returnable.
        assert_eq!(tree.prev_in_subtree(root, first), Some(root));
        // Root has no predecessor inside its own subtree.
        assert_eq!(tree.prev_in_subtree(root, root), None);
    }

    // Builds a chain of `depth` nested <div> elements under the document and
    // returns (outermost_div, innermost_div). Depth this large overflows a
    // recursive tree walk and aborts the process, so it guards the iterative
    // serialize / text_content / import paths against regressing to recursion.
    fn build_deep_chain(tree: &DomTree, depth: usize) -> (NodeId, NodeId) {
        let mk_div = || {
            tree.new_node(NodeData::Element {
                name: QualName::new(None, ns!(html), local_name!("div")),
                attrs: vec![],
                template_contents: None,
                mathml_annotation_xml_integration_point: false,
            })
        };
        let root = mk_div();
        tree.append_child(tree.document(), root);
        let mut cur = root;
        for _ in 1..depth {
            let next = mk_div();
            tree.append_child(cur, next);
            cur = next;
        }
        (root, cur)
    }

    #[test]
    fn test_outer_html_deeply_nested_does_not_overflow() {
        let tree = DomTree::new();
        let (root, leaf) = build_deep_chain(&tree, 100_000);
        let marker = tree.new_node(NodeData::Text {
            contents: "leaf".into(),
        });
        tree.append_child(leaf, marker);

        let html = tree.outer_html(root);
        assert!(html.starts_with("<div>"));
        assert!(html.contains("leaf"));
        assert!(html.ends_with("</div>"));
    }

    #[test]
    fn test_text_content_deeply_nested_does_not_overflow() {
        let tree = DomTree::new();
        let (root, leaf) = build_deep_chain(&tree, 100_000);
        let marker = tree.new_node(NodeData::Text {
            contents: "deep".into(),
        });
        tree.append_child(leaf, marker);

        assert_eq!(tree.text_content(root), "deep");
    }

    #[test]
    fn test_import_deeply_nested_does_not_overflow() {
        let source = DomTree::new();
        build_deep_chain(&source, 100_000);

        let dest = DomTree::new();
        let dest_doc = dest.document();
        dest.import_children_from(dest_doc, &source, source.document());

        assert!(dest.len() >= 100_000);
    }

    /// SEC-008 / #582 — children() must terminate on a corrupted cyclic sibling
    /// chain, the same way descendants() already does. The public mutation API
    /// cannot create such a cycle, so we forge one by writing the node arena
    /// directly, then assert the walk stays bounded instead of hanging forever.
    #[test]
    fn children_walk_is_bounded_on_corrupted_sibling_cycle() {
        let tree = DomTree::new();
        let doc = tree.document();
        let mk = |n: &str| {
            tree.new_node(NodeData::Element {
                name: QualName::new(None, ns!(html), LocalName::from(n)),
                attrs: vec![],
                template_contents: None,
                mathml_annotation_xml_integration_point: false,
            })
        };
        let root = mk("root");
        let a = mk("a");
        let b = mk("b");
        tree.append_child(doc, root);
        tree.append_child(root, a);
        tree.append_child(root, b);

        // Forge a sibling cycle a -> a that append_child never produces.
        {
            let mut inner = tree.inner.borrow_mut();
            inner.nodes[a.index()].as_mut().unwrap().next_sibling = Some(a);
        }

        let node_count = tree.inner.borrow().nodes.len();
        let kids = tree.children(root);
        assert!(
            kids.len() <= node_count + 1,
            "children() must stay bounded on a cyclic sibling chain, got {}",
            kids.len()
        );
    }

    /// SEC-008 / #582 — ancestors() companion to the children() cycle test.
    #[test]
    fn ancestors_walk_is_bounded_on_corrupted_parent_cycle() {
        let tree = DomTree::new();
        let doc = tree.document();
        let mk = |n: &str| {
            tree.new_node(NodeData::Element {
                name: QualName::new(None, ns!(html), LocalName::from(n)),
                attrs: vec![],
                template_contents: None,
                mathml_annotation_xml_integration_point: false,
            })
        };
        let root = mk("root");
        let child = mk("child");
        tree.append_child(doc, root);
        tree.append_child(root, child);

        // Forge a parent cycle child -> child.
        {
            let mut inner = tree.inner.borrow_mut();
            inner.nodes[child.index()].as_mut().unwrap().parent = Some(child);
        }

        let node_count = tree.inner.borrow().nodes.len();
        let ancestors = tree.ancestors(child);
        assert!(
            ancestors.len() <= node_count + 1,
            "ancestors() must stay bounded on a cyclic parent chain, got {}",
            ancestors.len()
        );
    }
}
